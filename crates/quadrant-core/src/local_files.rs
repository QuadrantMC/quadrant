//! Adding files that are on this computer to a modpack or a game: first
//! [`look_at`] says what each is and whether it fits, then [`add`] copies those
//! the user wants. The files themselves stay where they are.

mod already;

use std::path::{Path, PathBuf};

use futures::StreamExt as _;

use crate::{
    Result,
    content::copy_dir_into,
    download::{download_file_name, safe_download_file_name},
    error::ErrorCode,
    fs::{
        folders::{partial_beside, remove_abandoned},
        hash_file, is_portable_file_name, is_refused_in_names,
    },
    game_dir::{ContentKind, GameDir},
    identify::{FileKind, identify, jar_info::JarInfo},
    install::put_in_pack,
    jar::has_jar_extension,
    models::{InstalledMod, InstalledModpack, ModLoader, stated_version},
    modpacks::enrich::enrich_installed_mod,
    on_off::{find_file, read_name},
    pack_dir::PackDir,
    placing::put_copy,
    providers::{Provider, UnknownJar, identify_jars},
};
use already::{in_games, in_pack, same_jar};

/// Where files are added to.
#[derive(Debug, Clone, Default)]
pub struct AddTarget {
    /// The modpack that mods go into.
    pub pack: Option<PackDir>,
    /// The folders of the games that resource packs and shaders go into. Without
    /// one these can't be added.
    pub games: Vec<GameDir>,
}

/// What a file is, and what would become of it.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundFile {
    pub path: PathBuf,
    pub kind: FileKind,
    /// What the mod is called, or else the file.
    pub name: String,
    pub version: Option<String>,
    /// 0 for a folder.
    pub size: u64,
    /// The entry of the same file at a provider, as the pack will have it. A
    /// file without one is only on this computer.
    pub known: Option<InstalledMod>,
    /// Whether CurseForge has the file but its author lets no other app
    /// download it, so that it stays one that is only on this computer.
    pub is_barred: bool,
    /// Why the pack most likely can't run it.
    pub misfit: Option<Misfit>,
    pub already: Option<Already>,
    /// `None` for a folder.
    sha512: Option<String>,
    /// What a mod calls itself, whatever a provider calls it.
    own_title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Misfit {
    /// It is for these loaders.
    Loader(Vec<ModLoader>),
    /// It is for these versions of Minecraft, as it writes them.
    Minecraft(String),
}

/// What is there of a file that is to be added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Already {
    /// The very same one.
    Same,
    /// Another version of the same mod, which has this name. One that a
    /// provider has takes its place, and otherwise both are there.
    OtherVersion(String),
    /// Something else with its name. The new one gets a number.
    SameName,
}

/// What came of adding one file.
#[derive(Debug)]
pub struct AddedFile {
    pub path: PathBuf,
    pub result: Result<Added>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    /// What it is called where it is now.
    pub file_name: String,
    /// Whether the pack lists it, so that it is updated and shared.
    pub is_listed: bool,
}

impl FoundFile {
    /// Whether [`add`] can add it to some target. Modpacks are imported
    /// instead, and worlds and data packs go into a game or a world.
    pub fn can_be_added(&self) -> bool {
        matches!(
            self.kind,
            FileKind::Mod | FileKind::ResourcePack | FileKind::ShaderPack
        )
    }

    /// Whether [`add`] takes a file of the modpack away for it.
    pub fn replaces(&self) -> bool {
        let is_there = matches!(self.already, Some(Already::Same | Already::OtherVersion(_)));
        is_there && self.known.is_some()
    }
}

impl FileKind {
    fn content(self) -> Option<ContentKind> {
        match self {
            Self::ResourcePack => Some(ContentKind::ResourcePack),
            Self::ShaderPack => Some(ContentKind::ShaderPack),
            _ => None,
        }
    }
}

/// What the files at `paths` are, in their order. `enabled` are the providers
/// to ask whether they have them, the preferred one first. Without a network
/// every file is one that is only on this computer.
pub async fn look_at(
    paths: Vec<PathBuf>,
    target: &AddTarget,
    enabled: &[Provider],
) -> Result<Vec<FoundFile>> {
    let manifest = target.pack.as_ref().map(PackDir::manifest_or_empty);
    let manifest = manifest.transpose()?;
    let game = manifest.as_ref().map(|manifest| {
        let version = stated_version(&manifest.version).unwrap_or_default();
        (version.to_string(), manifest.mod_loader)
    });
    let looked = tokio::task::spawn_blocking(move || {
        let looked = paths.into_iter().enumerate();
        let looked = looked.map(|(index, path)| look(index, path, game.as_ref()));
        looked.collect::<Vec<_>>()
    })
    .await?;
    let (mut files, jars): (Vec<_>, Vec<_>) = looked.into_iter().unzip();

    let jars: Vec<_> = jars.into_iter().flatten().collect();
    let asked = |provider| enabled.contains(&provider);
    let found = identify_jars(
        &jars,
        asked(Provider::CurseForge),
        asked(Provider::Modrinth),
    )
    .await;
    if let Some(error) = &found.modrinth_error {
        log::warn!("Modrinth can't say whether it has the files: {error:#}");
    }
    for barred in &found.barred_on_curseforge {
        if let Some(file) = barred
            .parse()
            .ok()
            .and_then(|index: usize| files.get_mut(index))
        {
            file.is_barred = true;
        }
    }
    let place = |entry: &InstalledMod| {
        let site = entry.source.site();
        enabled.iter().position(|provider| Some(*provider) == site)
    };
    let mut known: Vec<_> = found.mods;
    known.sort_by_key(|found| std::cmp::Reverse(place(&found.installed_mod)));
    for found in known {
        // The preferred one comes last.
        if let Ok(index) = found.file_name.parse::<usize>() {
            files[index].known = Some(found.installed_mod);
        }
    }
    name_known(&mut files).await;

    let target = target.clone();
    let files = tokio::task::spawn_blocking(move || {
        for file in &mut files {
            file.already = is_there(file, &target, manifest.as_ref());
        }
        files
    });
    Ok(files.await?)
}

/// What the disk says of the file, and what a provider can recognize it by,
/// which is then called `index`.
fn look(
    index: usize,
    path: PathBuf,
    game: Option<&(String, ModLoader)>,
) -> (FoundFile, Option<UnknownJar>) {
    let kind = identify(&path).unwrap_or_else(|error| {
        log::warn!("Can't look at {}: {error:#}", path.display());
        FileKind::Unknown
    });
    let mut file = FoundFile {
        name: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path,
        kind,
        version: None,
        size: 0,
        known: None,
        is_barred: false,
        misfit: None,
        already: None,
        sha512: None,
        own_title: None,
    };
    if kind == FileKind::Mod {
        let info = JarInfo::read(&file.path);
        if let Some((version, loader)) = game {
            file.misfit = if !info.suits_loader(*loader, version) {
                Some(Misfit::Loader(info.loaders.clone()))
            } else if !version.is_empty() && info.refuses_minecraft(version) {
                info.minecraft().map(Misfit::Minecraft)
            } else {
                None
            };
        }
        if let Some(name) = &info.name {
            file.name.clone_from(name);
        }
        file.own_title = info.name;
        file.version = info.version;
    }
    if !file.can_be_added() || file.path.is_dir() {
        return (file, None);
    }
    let jar = UnknownJar::read(&file.path, index.to_string());
    match jar {
        Ok(jar) => {
            file.size = jar.size;
            file.sha512 = Some(jar.sha512.clone());
            (file, Some(jar))
        }
        Err(error) => {
            log::warn!("Can't read {}: {error}", file.path.display());
            // One that is too large to be looked up can still be copied.
            file.size = std::fs::metadata(&file.path).map_or(0, |file| file.len());
            file.sha512 = hash_file(&file.path).ok().map(|hashes| hashes.sha512);
            (file, None)
        }
    }
}

async fn name_known(files: &mut [FoundFile]) {
    const AT_ONCE: usize = 8;
    let known = files.iter().map(|file| file.known.clone());
    let named: Vec<_> = futures::stream::iter(known.collect::<Vec<_>>())
        .map(|entry| async {
            let entry = entry?;
            let named = enrich_installed_mod(entry.clone()).await;
            Some(named.unwrap_or_else(|error| {
                log::warn!("Can't look up what {} is called: {error:#}", entry.id);
                entry
            }))
        })
        .buffered(AT_ONCE)
        .collect()
        .await;
    for (file, known) in files.iter_mut().zip(named) {
        if let Some(entry) = known.as_ref().filter(|entry| !entry.name.is_empty()) {
            file.name.clone_from(&entry.name);
        }
        file.known = known;
    }
}

fn is_there(
    file: &FoundFile,
    target: &AddTarget,
    manifest: Option<&InstalledModpack>,
) -> Option<Already> {
    if let Some(kind) = file.kind.content() {
        return in_games(file, kind, &target.games);
    }
    let (pack, manifest) = target.pack.as_ref().zip(manifest)?;
    (file.kind == FileKind::Mod)
        .then(|| in_pack(file, &pack.path(), &manifest.mods))
        .flatten()
}

/// Adds `files`, each by itself, so that one that can't be added keeps none of
/// the others out. A file that changed since it was looked at isn't added.
pub fn add(files: Vec<FoundFile>, target: &AddTarget) -> Vec<AddedFile> {
    let files = files.into_iter().map(|file| AddedFile {
        result: add_one(&file, target).inspect_err(|error| {
            log::warn!("Can't add {}: {error:#}", file.path.display());
        }),
        path: file.path,
    });
    files.collect()
}

fn add_one(file: &FoundFile, target: &AddTarget) -> Result<Added> {
    if let Some(kind) = file.kind.content() {
        return add_content(file, kind, &target.games);
    }
    if file.kind != FileKind::Mod {
        return Err(ErrorCode::UnsupportedDownload.into());
    }
    let pack = target.pack.as_ref().ok_or(ErrorCode::ModpackRequired)?;
    let sha512 = file.sha512.as_deref().ok_or(ErrorCode::FileAccess)?;
    let same = same_jar(file, &pack.path());
    let same_name = same.as_ref().map(|same| {
        let name = same.file_name().unwrap_or_default().to_string_lossy();
        read_name(&name).0.to_string()
    });
    if let Some(name) = same_name.clone().filter(|name| lists(pack, name)) {
        return Ok(Added {
            file_name: name,
            is_listed: true,
        });
    }
    if let Some((entry, file_name)) = file.listed_as(pack, sha512)? {
        let put = put_in_pack(pack, &file.path, &file_name, entry)?;
        // The game doesn't start with a mod that is there twice. The two can be
        // one file under names that only look different.
        if let Some(same) = same
            && same.canonicalize().is_ok_and(|same| same != put)
        {
            std::fs::remove_file(same)?;
        }
        return Ok(Added {
            file_name,
            is_listed: true,
        });
    }
    let _lock = pack.lock()?;
    let file_name = match same_name {
        Some(name) => name,
        None => put_copy(&file.path, &pack.path(), &file.own_name(), sha512)?,
    };
    Ok(Added {
        file_name,
        is_listed: false,
    })
}

/// Whether an entry of the pack installed the file of this name.
fn lists(pack: &PackDir, name: &str) -> bool {
    let manifest = pack.manifest_or_empty();
    manifest.is_ok_and(|manifest| {
        let mut names = manifest
            .mods
            .iter()
            .filter_map(|entry| download_file_name(&entry.download_url));
        names.any(|listed| listed.eq_ignore_ascii_case(name))
    })
}

impl FoundFile {
    /// The entry to list the file as in `pack`, and the name the file gets
    /// then. `None` when no provider has it, or when a file that the pack
    /// doesn't list has that name and would be lost.
    fn listed_as(&self, pack: &PackDir, sha512: &str) -> Result<Option<(InstalledMod, String)>> {
        let Some(entry) = &self.known else {
            return Ok(None);
        };
        let Ok(name) = safe_download_file_name(&entry.download_url, &entry.source) else {
            return Ok(None);
        };
        if hash_file(&self.path)?.sha512 != sha512 {
            return Err(ErrorCode::LocalFileChanged.into());
        }
        let is_foreign = find_file(&pack.path(), &name).is_some_and(|there| {
            !lists(pack, &name)
                && hash_file(&there.path).map_or(true, |there| there.sha512 != sha512)
        });
        Ok((!is_foreign).then(|| (entry.clone(), name)))
    }

    /// The name of a file that no provider has: its own, if every system can
    /// have it, and one that the game loads.
    fn own_name(&self) -> String {
        let own = self.path.file_name().unwrap_or_default().to_string_lossy();
        let mut name = own.replace(is_refused_in_names, "_");
        if self.kind == FileKind::Mod && !has_jar_extension(&name) {
            let stem = name
                .rsplit_once('.')
                .map_or(name.as_str(), |(stem, _)| stem);
            name = format!("{stem}.jar");
        }
        if is_portable_file_name(&name) && !name.starts_with('.') {
            return name;
        }
        match self.kind {
            FileKind::Mod => "mod.jar".to_string(),
            _ => "pack.zip".to_string(),
        }
    }
}

fn add_content(file: &FoundFile, kind: ContentKind, games: &[GameDir]) -> Result<Added> {
    if games.is_empty() {
        return Err(ErrorCode::NoGameYet.into());
    }
    let name = file.own_name();
    let mut file_name = name.clone();
    for game in games {
        let folder = game.content_folder(kind);
        file_name = match &file.sha512 {
            Some(sha512) => put_copy(&file.path, &folder, &name, sha512)?,
            None if file.path.is_dir() => put_folder(&file.path, &folder)?,
            None => return Err(ErrorCode::FileAccess.into()),
        };
    }
    Ok(Added {
        file_name,
        is_listed: false,
    })
}

/// Copies an unzipped pack into `to`, under its name or one with a number.
fn put_folder(from: &Path, to: &Path) -> Result<String> {
    let own = from.file_name().unwrap_or_default().to_string_lossy();
    let base = own.replace(is_refused_in_names, "_");
    if !is_portable_file_name(&base) || base.starts_with('.') {
        return Err(ErrorCode::InvalidRequest.into());
    }
    std::fs::create_dir_all(to)?;
    let numbered = (2..).map(|number| format!("{base}-{number}"));
    let mut names = std::iter::once(base.clone()).chain(numbered);
    let name = names
        .find(|name| find_file(to, name).is_none())
        .ok_or(ErrorCode::InvalidRequest)?;
    remove_abandoned(to);
    let partial = partial_beside(&to.join(&name))?;
    let copied =
        copy_dir_into(from, &partial).and_then(|()| Ok(std::fs::rename(&partial, to.join(&name))?));
    if copied.is_err() {
        let _ = std::fs::remove_dir_all(&partial);
    }
    copied.map(|()| name)
}

#[cfg(test)]
mod tests;
