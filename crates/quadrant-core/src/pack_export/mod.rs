//! A modpack as one file for other launchers: a `.mrpack` or a CurseForge zip.
//! [`plan`] says what can be a link and what can't before anything is written,
//! and [`write`] makes the file of it. The same pack makes the same bytes.
//!
//! Quadrant's own export, with every file in it, is
//! [`modpacks::export`](crate::modpacks::export).

mod write;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use serde::Serialize;

pub use write::write;

use crate::{
    Result,
    error::ErrorCode,
    game_dir::{ContentKind, GameDir},
    give_up::GiveUp,
    identify::jar_info::JarInfo,
    jar::has_jar_extension,
    models::{InstalledMod, ModLoader, ModSource, stated_version},
    on_off::read_name,
    pack_dir::PackDir,
    pack_file::allowed_link,
    prism::components::resolve_loader_version,
    providers::{FileRef, Provider, Published, UnknownJar, on_curseforge, on_modrinth},
};

/// The folders of a game with what the player and the modpack set.
const SETTINGS: [&str; 4] = ["config", "defaultconfigs", "kubejs", "scripts"];

/// Whose launchers and website the file is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    /// A `.mrpack`.
    Modrinth,
    /// A zip for CurseForge's app and website.
    CurseForge,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Modrinth => "mrpack",
            Self::CurseForge => "zip",
        }
    }

    fn provider(self) -> Provider {
        match self {
            Self::Modrinth => Provider::Modrinth,
            Self::CurseForge => Provider::CurseForge,
        }
    }
}

/// How a file gets into the export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Way {
    /// By its address. The file isn't copied.
    Link,
    /// As a copy, since nobody publishes it.
    Inside,
    /// Only as a copy, though somebody publishes it elsewhere. Whoever
    /// publishes the export needs its author's permission, so it is left out
    /// unless [`ExportOptions::with_blocked`].
    Blocked,
}

/// A mod, a resource pack or a shader of the export.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedFile {
    pub name: String,
    pub file_name: String,
    pub size: u64,
    /// One that is off goes in as optional, and only with
    /// [`ExportOptions::with_off`].
    pub is_on: bool,
    pub is_mod: bool,
    pub way: Way,
    #[serde(skip)]
    link: Option<Link>,
    /// Where it is in the game's folder, by the name it has turned on.
    #[serde(skip)]
    target: String,
    #[serde(skip)]
    from: PathBuf,
    #[serde(skip)]
    sha1: String,
    #[serde(skip)]
    sha512: String,
}

#[derive(Debug, Clone, PartialEq)]
enum Link {
    Url(String),
    CurseForge(FileRef),
}

/// What an export would be made of.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPlan {
    pub format: ExportFormat,
    pub modpack: String,
    pub minecraft_version: String,
    pub mod_loader: ModLoader,
    /// `None` when the format has no word for the loader, or there is none.
    pub loader_version: Option<String>,
    pub files: Vec<PlannedFile>,
    /// How many files the folders with settings have.
    pub settings: usize,
    #[serde(skip)]
    game: Option<PathBuf>,
}

/// What of a plan goes in.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportOptions {
    pub name: String,
    pub version: String,
    /// The settings of the mods, from the game's folder.
    pub with_settings: bool,
    /// Resource packs and shaders.
    pub with_content: bool,
    /// Mods that are turned off, as optional ones.
    pub with_off: bool,
    /// The files that are [`Way::Blocked`].
    pub with_blocked: bool,
}

impl ExportOptions {
    /// Whether the file goes in.
    pub fn takes(&self, file: &PlannedFile) -> bool {
        self.wants(file) && (file.way != Way::Blocked || self.with_blocked)
    }

    /// Whether the file is only left out because it is [`Way::Blocked`].
    pub fn keeps_back(&self, file: &PlannedFile) -> bool {
        self.wants(file) && !self.takes(file)
    }

    fn wants(&self, file: &PlannedFile) -> bool {
        (file.is_on || self.with_off) && (file.is_mod || self.with_content)
    }
}

/// Whether an export can ask for the loader. Both formats have a word for the
/// same ones.
fn can_ask_for(loader: ModLoader) -> bool {
    matches!(
        loader,
        ModLoader::Fabric | ModLoader::Quilt | ModLoader::Forge | ModLoader::NeoForge
    )
}

/// Finds out how each file of `pack` can go into an export. `game` is the
/// folder of the game that plays it, for its settings, resource packs and
/// shaders. `loader_version` is the one that game has; without it the export
/// asks for the newest.
///
/// A file is looked up by its hash, whatever the pack lists it as: the same one
/// can be on both sites. Fails when a site doesn't answer, since the export
/// would then have copies of what could be links.
pub async fn plan(
    pack: &PackDir,
    format: ExportFormat,
    game: Option<&GameDir>,
    loader_version: Option<String>,
) -> Result<ExportPlan> {
    let manifest = pack.manifest_or_empty()?;
    let minecraft_version = stated_version(&manifest.version)
        .ok_or(ErrorCode::GameVersionMissing)?
        .to_string();
    let loader_version = match loader_version {
        _ if !can_ask_for(manifest.mod_loader) => None,
        Some(version) => Some(version),
        None => Some(resolve_loader_version(manifest.mod_loader, &minecraft_version).await?),
    };

    let give_up = GiveUp::default();
    let _gives_up = give_up.when_dropped();
    let (folder, own_game) = (pack.path(), game.cloned());
    let (found, settings) = tokio::task::spawn_blocking(move || {
        let found = collect(&folder, own_game.as_ref(), &give_up)?;
        let settings = own_game.as_ref().map_or(Ok(0), |game| {
            settings_files(game.root()).map(|files| files.len())
        })?;
        Ok::<_, crate::Error>((found, settings))
    })
    .await??;

    let (found, jars): (Vec<_>, Vec<_>) = found.into_iter().unzip();
    let sha1s: Vec<_> = jars.iter().map(|jar| jar.sha1.as_str()).collect();
    let sites = Sites {
        format,
        modrinth: on_modrinth(&sha1s).await?,
        curseforge: if Provider::CurseForge.is_available() {
            on_curseforge(&jars).await?
        } else if format == ExportFormat::CurseForge {
            return Err(ErrorCode::CurseforgeDisabled.into());
        } else {
            HashMap::new()
        },
    };
    let mut files: Vec<_> = found
        .into_iter()
        .zip(jars)
        .map(|(found, jar)| sites.place(found, jar, &manifest.mods))
        .collect();
    files.sort_by(|a, b| a.target.cmp(&b.target));
    Ok(ExportPlan {
        format,
        modpack: pack.name().to_string(),
        minecraft_version,
        mod_loader: manifest.mod_loader,
        loader_version,
        files,
        settings,
        game: game.map(|game| game.root().to_path_buf()),
    })
}

/// A file on the disk that the export is to have.
struct Found {
    path: PathBuf,
    /// The folder of the game it belongs to.
    folder: &'static str,
    file_name: String,
    is_on: bool,
    title: Option<String>,
}

fn collect(
    pack: &Path,
    game: Option<&GameDir>,
    give_up: &GiveUp,
) -> Result<Vec<(Found, UnknownJar)>> {
    let mut found = Vec::new();
    let mut look_in = |folder: &Path, name: &'static str| -> Result<()> {
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            give_up.check()?;
            let path = entry?.path();
            // The name goes into the archive, where it has to be readable.
            let Some(own_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let (file_name, is_on) = read_name(own_name);
            let is_wanted = if name == "mods" {
                has_jar_extension(file_name)
            } else {
                file_name.to_lowercase().ends_with(".zip")
            };
            if !is_wanted || own_name.starts_with('.') || !path.is_file() {
                continue;
            }
            let title = (name == "mods")
                .then(|| JarInfo::read(&path).name)
                .flatten();
            let jar = UnknownJar::read(&path, file_name.to_string())?;
            let file = Found {
                file_name: file_name.to_string(),
                folder: name,
                is_on,
                title,
                path: path.clone(),
            };
            found.push((file, jar));
        }
        Ok(())
    };
    look_in(pack, "mods")?;
    if let Some(game) = game {
        look_in(
            &game.content_folder(ContentKind::ResourcePack),
            "resourcepacks",
        )?;
        look_in(&game.content_folder(ContentKind::ShaderPack), "shaderpacks")?;
    }
    Ok(found)
}

/// Which files each site has.
struct Sites {
    format: ExportFormat,
    modrinth: HashMap<String, Published>,
    curseforge: HashMap<String, FileRef>,
}

impl Sites {
    fn place(&self, found: Found, jar: UnknownJar, mods: &[InstalledMod]) -> PlannedFile {
        let entry = mods.iter().find(|entry| {
            let same_file = entry.sha512.as_deref() == Some(&jar.sha512);
            let name = crate::download::download_file_name(&entry.download_url);
            same_file || name.as_deref() == Some(&found.file_name)
        });
        let sha1 = &jar.sha1;
        let link = match self.format.provider() {
            Provider::Modrinth => self
                .modrinth
                .get(sha1)
                .map(|published| published.file.download_url.clone())
                .or_else(|| own_link(entry?, &jar.sha512))
                .map(Link::Url),
            Provider::CurseForge => self.curseforge.get(sha1).copied().map(Link::CurseForge),
        };
        let is_published = self.modrinth.contains_key(sha1) || self.curseforge.contains_key(sha1);
        PlannedFile {
            name: entry
                .map(|entry| entry.name.clone())
                .filter(|name| !name.is_empty())
                .or(found.title)
                .unwrap_or_else(|| found.file_name.clone()),
            size: jar.size,
            is_on: found.is_on,
            is_mod: found.folder == "mods",
            way: match link {
                Some(_) => Way::Link,
                None if is_published => Way::Blocked,
                None => Way::Inside,
            },
            link,
            target: format!("{}/{}", found.folder, found.file_name),
            file_name: found.file_name,
            from: found.path,
            sha1: jar.sha1,
            sha512: jar.sha512,
        }
    }
}

/// The address the user gave for a mod, if a `.mrpack` may have it and the file
/// is still the one from there.
fn own_link(entry: &InstalledMod, sha512: &str) -> Option<String> {
    let is_own = entry.source == ModSource::Online && entry.sha512.as_deref() == Some(sha512);
    let link = is_own.then(|| allowed_link(&entry.download_url))??;
    Some(link.url)
}

/// The files with settings in the folder `game`, by their paths in it.
fn settings_files(game: &Path) -> Result<Vec<String>> {
    let mut files = Vec::new();
    let mut folders: Vec<_> = SETTINGS.iter().map(ToString::to_string).collect();
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(game.join(&folder)) else {
            continue;
        };
        for entry in entries {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let path = format!("{folder}/{name}");
            // A link can lead to anything on this computer.
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(all(test, feature = "curseforge"))]
mod tests;
