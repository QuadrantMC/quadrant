//! Adding files that are on this computer to a modpack or a game: first
//! [`look_at`] says what each is and whether it fits, then [`add`] copies those
//! the user wants. The files themselves stay where they are.

mod adding;
mod already;

pub use adding::add;

use std::path::PathBuf;

use futures::StreamExt as _;

use crate::{
    Result,
    fs::hash_file,
    game_dir::GameDir,
    identify::{FileKind, identify, jar_info::JarInfo},
    models::{ContentKind, InstalledMod, InstalledModpack, ModLoader, ModType, stated_version},
    modpacks::enrich::enrich_installed_mod,
    pack_dir::PackDir,
    providers::{Provider, UnknownJar, identify_jars},
};
use already::{in_games, in_pack};

/// Where files are added to.
#[derive(Debug, Clone, Default)]
pub struct AddTarget {
    pub pack: Option<PackDir>,
    /// The folders of the games that resource packs and shaders go into, if not
    /// into the modpack. Without either these can't be added.
    pub games: Vec<GameDir>,
    /// The one whose modpacks the games can have.
    pub mc_folder: PathBuf,
}

impl AddTarget {
    /// The kind of the games' folders that a file of `mod_type` goes into,
    /// rather than into the modpack.
    fn game_folder_for(&self, mod_type: ModType) -> Option<ContentKind> {
        ContentKind::of(mod_type).filter(|_| self.pack.is_none() || !self.games.is_empty())
    }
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
    /// What it is called where it is now. In a modpack that is a
    /// [`FileInPack`] as text.
    pub file_name: String,
    /// Whether the pack lists it, so that it is updated and shared.
    pub is_listed: bool,
}

impl FoundFile {
    /// Whether [`add`] can add it to some target. Modpacks are imported
    /// instead, and worlds and data packs go into a game or a world.
    pub fn can_be_added(&self) -> bool {
        self.kind.mod_type().is_some()
    }

    /// Whether [`add`] takes a file of the modpack away for it.
    pub fn replaces(&self) -> bool {
        let is_there = matches!(self.already, Some(Already::Same | Already::OtherVersion(_)));
        is_there && self.known.is_some()
    }
}

impl FileKind {
    /// What it is in a modpack.
    fn mod_type(self) -> Option<ModType> {
        match self {
            Self::Mod => Some(ModType::Mod),
            Self::ResourcePack => Some(ModType::ResourcePack),
            Self::ShaderPack => Some(ModType::ShaderPack),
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
            let file = &mut files[index];
            file.known = Some(InstalledMod {
                mod_type: file.kind.mod_type().unwrap_or_default().into(),
                ..found.installed_mod
            });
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
    let mod_type = file.kind.mod_type()?;
    if let Some(kind) = target.game_folder_for(mod_type) {
        return in_games(file, kind, &target.games);
    }
    let (pack, manifest) = target.pack.as_ref().zip(manifest)?;
    in_pack(file, mod_type, &pack.path(), &manifest.mods)
}

#[cfg(test)]
mod tests;
