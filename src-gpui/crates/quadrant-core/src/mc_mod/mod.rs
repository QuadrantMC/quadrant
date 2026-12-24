//! Mod provider integration, install flows, and mod identification APIs.

use std::path::{Component, Path, PathBuf};

use anyhow::anyhow;
use serde::{Deserialize, Serialize};

use crate::{
    Result,
    error::ErrorCode,
    events::{HostEvent, ModProgress, ModStage, Progress},
    game_dir::{ContentKind, GameDir},
    models::{InstalledMod, ModLoader, ModSource},
    pack_dir::PackDir,
    ports::{EventSink, SettingsStore},
};

#[cfg(test)]
use cache::file_hash;
use cache::get_cache_index;
use download::{Hashes, copy_hashing, fetch, hash_file};
pub(crate) use provider::count_installed;

pub mod cache;
mod curseforge;
mod curseforge_fingerprint;
pub(crate) mod download;
pub(crate) mod http;
mod jar;
mod modrinth;
mod provider;

pub(crate) use jar::is_jar;
pub use provider::{Provider, SearchQuery, SortBy};

/// Broad category of downloadable Minecraft content.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, Copy, Default)]
pub enum ModType {
    Mod,
    ResourcePack,
    /// Older frontends send `Shader`, so both labels have
    /// to arrive as a shader pack.
    #[serde(alias = "Shader")]
    ShaderPack,
    Modpack,
    DataPack,
    #[default]
    Unknown,
}

impl From<String> for ModType {
    fn from(value: String) -> Self {
        match value.to_lowercase().as_str() {
            "shader" | "shaderpack" => Self::ShaderPack,
            "mod" => Self::Mod,
            "resourcepack" => Self::ResourcePack,
            "modpack" => Self::Modpack,
            "datapack" => Self::DataPack,
            _ => Self::Unknown,
        }
    }
}

impl ModType {
    /// Returns the CurseForge class identifier for this content type.
    pub fn curseforge_id(&self) -> i32 {
        match *self {
            Self::Mod => 6,
            Self::ResourcePack => 12,
            Self::ShaderPack => 6552,
            Self::Modpack => 4471,
            Self::DataPack => 6945,
            Self::Unknown => 999,
        }
    }

    /// Modrinth's word for this content type, in its searches and page links.
    pub fn modrinth_name(self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::ResourcePack => "resourcepack",
            Self::ShaderPack => "shader",
            Self::Modpack => "modpack",
            Self::DataPack => "datapack",
            Self::Unknown => "unknown",
        }
    }

    /// Maps a CurseForge class identifier into a `ModType`.
    pub fn from_curseforge_class(class_id: i64) -> Self {
        match class_id {
            6 => Self::Mod,
            12 => Self::ResourcePack,
            6552 => Self::ShaderPack,
            4471 => Self::Modpack,
            6945 => Self::DataPack,
            _ => Self::Unknown,
        }
    }
}

/// What is known of a mod, a resource pack or a shader pack: its provider's
/// record, or what the manifest says of an installed one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    /// Display name.
    pub name: String,
    /// Provider-specific identifier.
    pub id: String,
    /// Aggregate download count from the upstream provider.
    pub download_count: i64,
    /// Selected or primary version label.
    pub version: String,
    /// Provider "last updated" timestamp (RFC 3339), empty when unknown.
    pub date_modified: String,
    /// Broad content type.
    pub mod_type: ModType,
    /// Upstream source provider.
    pub source: ModSource,
    /// Provider slug used to build URLs.
    pub slug: String,
    /// Preview images exposed by the provider.
    pub thumbnail_urls: Vec<String>,
    /// The project's page, empty when it has none.
    pub url: String,
    /// Human-readable description.
    pub description: String,
    /// License label, if known.
    pub license: String,
    /// Primary icon URL.
    pub mod_icon_url: String,
    /// False when the author bars other apps from downloading its files.
    #[serde(rename = "downloadable")]
    pub distributable: bool,
}

impl Project {
    /// The entry of a modpack's `mods` that installs this mod, from whichever
    /// provider. Resource and shader packs aren't in modpacks.
    pub fn installed_in<'a>(&self, mods: &'a [InstalledMod]) -> Option<&'a InstalledMod> {
        mods.iter()
            .filter(|_| self.mod_type == ModType::Mod)
            .find(|entry| entry.is_mod(&self.id, &self.source, &self.slug))
    }
}

impl From<&InstalledMod> for Project {
    fn from(entry: &InstalledMod) -> Self {
        let mod_type = entry.content_type();
        let site = entry.source.site().filter(|_| !entry.slug.is_empty());
        Self {
            name: entry.display_name().to_string(),
            id: entry.id.clone(),
            download_count: entry.download_count,
            version: entry.version.clone(),
            date_modified: String::new(),
            mod_type,
            source: entry.source.clone(),
            slug: entry.slug.clone(),
            thumbnail_urls: entry.thumbnail_urls.clone(),
            url: site.map_or_else(String::new, |site| site.mod_url(&entry.slug, mod_type)),
            description: entry.description.clone(),
            license: entry.license.clone(),
            mod_icon_url: entry.mod_icon_url.clone(),
            distributable: true,
        }
    }
}

/// Minecraft version entry returned by the provider.
#[derive(Clone, Serialize, Deserialize)]
pub struct MinecraftVersion {
    /// Version label, such as `1.20.1`.
    pub version: String,
    /// Version type, such as `release`.
    pub version_type: String,
}

/// Provider-agnostic downloadable file representation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UniversalModFile {
    /// Optional provider-specific file identifier.
    pub id: Option<String>,
    /// File name to store locally.
    pub file_name: String,
    /// Direct download URL, empty when the author bars other apps from
    /// downloading the file.
    pub download_url: String,
    /// Expected SHA-1 file hash.
    pub sha1: String,
    /// Expected SHA-512 file hash, which only Modrinth publishes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
    /// Expected file size in bytes.
    pub size: u64,
}

impl UniversalModFile {
    /// Whether its author bars other apps from downloading it.
    pub fn is_barred(&self) -> bool {
        self.download_url.trim().is_empty()
    }

    /// Whether `bytes` are this file. Every provider file names at least one
    /// hash, so a file without any is refused rather than trusted.
    #[cfg(test)]
    fn matches(&self, bytes: &[u8]) -> bool {
        self.matches_hashes(&Hashes::of(bytes))
    }

    /// [`Self::matches`] for a file whose hashes are known.
    fn matches_hashes(&self, hashes: &Hashes) -> bool {
        let sha1_matches = self.sha1.is_empty() || hashes.sha1.eq_ignore_ascii_case(&self.sha1);
        let sha512_matches = self
            .sha512
            .as_ref()
            .is_none_or(|expected| hashes.sha512.eq_ignore_ascii_case(expected));
        (!self.sha1.is_empty() || self.sha512.is_some()) && sha1_matches && sha512_matches
    }
}

/// A selectable search facet exposed by a provider (category, resolution,
/// feature, or performance tag).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchCategory {
    /// Provider-specific identifier passed back in [`SearchQuery::categories`]
    /// (CurseForge numeric id as a string, or Modrinth tag slug).
    pub id: String,
    /// Human-readable display label.
    pub name: String,
    /// Grouping header: `categories` | `resolutions` | `features` |
    /// `performance impact`.
    pub header: String,
    /// Provider this facet belongs to.
    pub source: ModSource,
}

/// Result of identifying a local file as a known upstream mod.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct IdentifiedMod {
    /// Installed mod metadata to persist if selected.
    pub installed_mod: InstalledMod,
    /// File name of the local mod file.
    pub file_name: String,
}

/// Checks a provider project or file id before it goes into a request path.
/// Ids arrive from deep links and shared manifests, and `..` or a `/` in one
/// would send the provider's API key to some other endpoint of its host.
/// CurseForge ids are numbers; Modrinth ids and slugs use the characters of
/// Modrinth's slug pattern, none of which ends a path segment. No provider has
/// anything under another id, so one is [`ErrorCode::NotFound`].
pub(crate) fn check_provider_id(id: &str, numeric: bool) -> Result<&str> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && (numeric || !matches!(id, "." | ".."))
        && id.bytes().all(|byte| {
            byte.is_ascii_digit()
                || (!numeric && (byte.is_ascii_alphabetic() || b"_-!@$()`.+,\"'".contains(&byte)))
        });
    if valid {
        Ok(id)
    } else {
        Err(anyhow!("{id:?} is not a valid mod or file id").context(ErrorCode::NotFound))
    }
}

/// Returns the default Quadrant user agent used for upstream requests.
pub fn get_user_agent() -> String {
    format!(
        "QuadrantMC/quadrant/v{} (usequadrant.dev) (QUADRANT NEXT/TAURI)",
        env!("CARGO_PKG_VERSION")
    )
}

/// Fetches release Minecraft versions from Modrinth.
pub async fn get_versions() -> Result<Vec<MinecraftVersion>> {
    let versions: http::List<MinecraftVersion> =
        modrinth::API.get("/v2/tag/game_version", &[]).await?;
    Ok(versions
        .into_iter()
        .filter(|version| version.version_type == "release" && !version.version.is_empty())
        .collect())
}

/// What an update check found.
#[derive(Debug, Clone)]
pub enum UpdateCheck {
    UpToDate,
    Available(UniversalModFile),
    /// The newest file is one the author bars other apps from downloading.
    Barred,
}

/// Whether the provider of `installed`, a modpack's entry, has another file
/// for this version and loader than the one installed.
pub async fn check_update(
    installed: &InstalledMod,
    minecraft_version: String,
    mod_loader: ModLoader,
) -> Result<UpdateCheck> {
    let newest = installed
        .source
        .provider()?
        .latest_file(
            &installed.id,
            minecraft_version,
            mod_loader,
            installed.content_type(),
        )
        .await?
        .ok_or(ErrorCode::NoVersion)?;
    Ok(if newest.is_barred() {
        UpdateCheck::Barred
    } else if newest.download_url == installed.download_url {
        UpdateCheck::UpToDate
    } else {
        UpdateCheck::Available(newest)
    })
}

/// Fills in an entry that has only its basic fields from its provider's record,
/// whose id also replaces a slug the entry was asked for by.
pub async fn enrich_installed_mod(mod_: InstalledMod) -> Result<InstalledMod> {
    if !mod_.name.is_empty() {
        return Ok(mod_);
    }
    let Ok(provider) = mod_.source.provider() else {
        return Ok(mod_);
    };
    let details = provider.project(&mod_.id).await?;
    Ok(InstalledMod {
        id: details.id,
        name: details.name,
        download_count: details.download_count,
        version: details.version,
        mod_type: details.mod_type,
        slug: details.slug,
        thumbnail_urls: details.thumbnail_urls,
        description: details.description,
        license: details.license,
        mod_icon_url: details.mod_icon_url,
        ..mod_
    })
}

/// A project on the provider that has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRef {
    pub provider: Provider,
    /// The project's id or, on Modrinth, its slug.
    pub id: String,
}

/// Which of a project's files to install.
#[derive(Debug, Clone, PartialEq)]
pub enum FileChoice {
    /// The newest for this version and, unless it is a resource or shader
    /// pack, this loader.
    Newest {
        minecraft: String,
        loader: ModLoader,
    },
    /// The one with this id, which Modrinth calls a version.
    Exact(String),
    /// The one an update check found.
    Resolved(UniversalModFile),
}

/// Where a file goes.
#[derive(Debug, Clone, PartialEq)]
pub enum InstallTarget {
    /// A mod: its jar goes into the pack and its entry into the manifest.
    Pack(PackDir),
    /// A resource or shader pack, copied into each game folder.
    GameDirs {
        kind: ContentKind,
        dirs: Vec<GameDir>,
    },
}

impl InstallTarget {
    /// The modpack whose mods it adds to.
    pub fn modpack(&self) -> Option<&str> {
        match self {
            Self::Pack(pack) => Some(pack.name()),
            Self::GameDirs { .. } => None,
        }
    }
}

/// Downloads one of a project's files, if there is somewhere to put it, and
/// puts it there, once however many folders it goes to. [`HostEvent::ModProgress`] tells how far it is. A file the
/// user asked for counts as usage once it is installed, and an update doesn't.
pub async fn install(
    project: &ProjectRef,
    file: FileChoice,
    target: InstallTarget,
    settings: &impl SettingsStore,
    events: &impl EventSink,
) -> Result<()> {
    let ProjectRef { provider, id } = project;
    log::info!("Installing {file:?} of {id} from {provider:?} into {target:?}");
    match &target {
        InstallTarget::Pack(pack) if pack.manifest()?.is_none() => {
            return Err(ErrorCode::ModpackMissing.into());
        }
        InstallTarget::GameDirs { dirs, .. } if dirs.is_empty() => {
            return Err(ErrorCode::InvalidRequest.into());
        }
        InstallTarget::Pack(_) | InstallTarget::GameDirs { .. } => {}
    }

    let is_update = matches!(file, FileChoice::Resolved(_));
    let file = match file {
        FileChoice::Newest { minecraft, loader } => {
            let mod_type = match target {
                InstallTarget::Pack(_) => ModType::Mod,
                InstallTarget::GameDirs { kind, .. } => kind.mod_type(),
            };
            let newest = provider.latest_file(id, minecraft, loader, mod_type);
            newest.await?.ok_or(ErrorCode::NoVersion)?
        }
        FileChoice::Exact(file_id) => provider.file(id, &file_id).await?,
        FileChoice::Resolved(file) => file,
    };
    if file.is_barred() {
        return Err(ErrorCode::ThirdPartyDownloadDisabled.into());
    }
    let source = ModSource::from(*provider);
    let file_name = crate::modpacks::safe_download_file_name(&file.download_url, &source)?;
    let entry = InstalledMod::minimal(id.clone(), source, file.download_url.clone());

    let modpack = target.modpack().map(str::to_string);
    let report = |stage, progress| {
        events.publish(HostEvent::ModProgress(ModProgress {
            mod_id: id.clone(),
            modpack: modpack.clone(),
            stage,
            progress,
        }))
    };
    let download = get_file(file, |progress| report(ModStage::Download, progress)).await?;
    report(ModStage::Install, Progress::new(0.5));
    match target {
        InstallTarget::Pack(pack) => {
            let entry = enrich_installed_mod(entry.clone())
                .await
                .unwrap_or_else(|error| {
                    log::warn!("Failed to look up the details of {id}: {error}");
                    entry
                });
            let put = move || put_in_pack(&pack, &download, &file_name, entry);
            tokio::task::spawn_blocking(put).await??;
        }
        InstallTarget::GameDirs { kind, dirs } => {
            let put = move || {
                dirs.iter()
                    .try_for_each(|dir| put_in_game_dir(dir, kind, &download, &file_name))
            };
            tokio::task::spawn_blocking(put).await??;
        }
    }
    report(ModStage::Install, Progress::DONE);

    if !is_update {
        count_installed(settings, &[*provider]);
    }
    Ok(())
}

/// Downloads a file, or finds it in the shared cache, and returns where it is.
async fn get_file(file: UniversalModFile, downloading: impl Fn(Progress)) -> Result<PathBuf> {
    if file.sha1.is_empty() && file.sha512.is_none() {
        return Err(anyhow::Error::from(crate::error::ErrorCode::Checksum));
    }

    if let Some(cached_file) = get_cache_index(file.sha1.clone()).await? {
        log::info!("Cache hit for {} (sha1={})", file.file_name, file.sha1);
        let cached_path = PathBuf::from(&cached_file.file_name);
        let hashed = {
            let cached_path = cached_path.clone();
            tokio::task::spawn_blocking(move || hash_file(&cached_path)).await?
        };
        match hashed {
            Ok(hashes) if file.matches_hashes(&hashes) => {
                // The entry can lose its file, or point at another one, between
                // the hash and the refresh. Only the file just hashed is used.
                match cache::refresh_cache_entry(file.file_name.clone(), hashes.sha1).await {
                    Ok(file_path) if file_path == cached_path => {
                        downloading(Progress::DONE);
                        return Ok(file_path);
                    }
                    Ok(_) => log::warn!(
                        "Cache entry for sha1={} moved while it was read; re-downloading",
                        file.sha1
                    ),
                    Err(error) => log::warn!(
                        "Cache entry for sha1={} went away ({error}); re-downloading",
                        file.sha1
                    ),
                }
            }
            Ok(_) => {
                log::warn!("Discarding corrupt cache entry for sha1={}", file.sha1);
                let _ = std::fs::remove_file(&cached_path);
            }
            Err(error) => {
                // Not fatal: the download below writes the file again under
                // the same entry.
                log::warn!(
                    "Cached file for sha1={} is unreadable ({error}); re-downloading",
                    file.sha1
                );
                let _ = std::fs::remove_file(&cached_path);
            }
        }
    }

    log::info!("Cache miss, downloading from {}", file.download_url);
    let download = PartialDownload(cache::download_path()?);
    let hashes = fetch(&file.download_url, &download.0, |received| {
        downloading(Progress::of(received, file.size).unfinished());
    })
    .await?;
    if !file.matches_hashes(&hashes) {
        return Err(anyhow::Error::from(crate::error::ErrorCode::Checksum));
    }
    let file_path = cache::add_cache_file(file.file_name, &download.0, hashes.sha1).await?;
    downloading(Progress::DONE);
    Ok(file_path)
}

/// A download in the cache folder that is not in the cache yet, removed if
/// the download fails or its future is dropped.
struct PartialDownload(PathBuf);

impl Drop for PartialDownload {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Resolves the file name a download URL installs as.
///
/// Lenient on purpose, unlike `crate::modpacks::safe_download_file_name`: an
/// entry written under an older URL policy must still resolve to the jar it
/// created, so it can be removed.
pub(crate) fn download_file_name(download_url: &str) -> Option<String> {
    reqwest::Url::parse(download_url)
        .ok()
        .and_then(|url| url.path_segments()?.next_back().map(ToOwned::to_owned))
        .and_then(|name| {
            urlencoding::decode(&name)
                .ok()
                .map(|name| name.into_owned())
        })
        .filter(|name| {
            let mut components = Path::new(name).components();
            matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
        })
}

/// Puts a mod's file into a pack instead of the files the mod had there, and
/// records it with the SHA-512 of the bytes written.
fn put_in_pack(
    pack: &PackDir,
    file: &Path,
    file_name: &str,
    mut installed: InstalledMod,
) -> Result<()> {
    pack.edit(|manifest| {
        let target = pack.path().join(file_name);
        installed.sha512 = Some(copy_into_place(file, &target)?);
        // Compare resolved paths: on a case-insensitive filesystem `Sodium.jar`
        // and `sodium.jar` are the jar that was just written.
        let target = std::fs::canonicalize(target)?;
        let (replaced, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut manifest.mods)
            .into_iter()
            .partition(|existing| existing.is_same_mod(&installed));
        // Old jars go before the manifest is committed: if one is locked (the
        // game is running), its entry survives and a retry still finds the jar.
        for old_name in replaced
            .iter()
            .filter_map(|existing| download_file_name(&existing.download_url))
        {
            if let Ok(old_file) = std::fs::canonicalize(pack.path().join(old_name))
                && old_file != target
                && old_file.is_file()
            {
                std::fs::remove_file(old_file)?;
            }
        }
        manifest.mods = kept;
        manifest.mods.push(installed);
        Ok(())
    })
}

fn put_in_game_dir(dir: &GameDir, kind: ContentKind, file: &Path, file_name: &str) -> Result<()> {
    let folder = dir.content_folder(kind);
    std::fs::create_dir_all(&folder)?;
    copy_into_place(file, &folder.join(file_name))?;
    Ok(())
}

/// Copies `file` over `target` in one step and returns its SHA-512.
fn copy_into_place(file: &Path, target: &Path) -> Result<String> {
    // Writing through a link would replace whatever file it points at.
    if target.is_symlink() {
        return Err(anyhow::Error::from(crate::error::ErrorCode::FileAccess));
    }
    let mut source_file = std::fs::File::open(file)?;
    let mut sha512 = String::new();
    crate::modpacks::write_atomically(target, |target| {
        sha512 = copy_hashing(&mut source_file, target)?.sha512;
        Ok(())
    })?;
    Ok(sha512)
}

/// Attempts to identify local mod files in a modpack using enabled providers.
pub async fn identify_modpack(
    mc_folder: &Path,
    modpack: String,
    curseforge_enabled: bool,
    modrinth_enabled: bool,
) -> Result<Vec<IdentifiedMod>> {
    log::info!(
        "Identifying mods in modpack \"{modpack}\" (curseforge={curseforge_enabled}, modrinth={modrinth_enabled})"
    );
    let jars = unknown_jars(mc_folder, &modpack).await?;
    let found = identify_jars(&jars, curseforge_enabled, modrinth_enabled).await;
    if let Some(error) = found.modrinth_error {
        return Err(error);
    }
    log::info!("Identified {} mod(s)", found.mods.len());
    Ok(found.mods)
}

/// Whether `file_name` ends in `.jar`, in any case.
pub(crate) fn has_jar_extension(file_name: &str) -> bool {
    let bytes = file_name.as_bytes();
    bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".jar")
}

/// The names of the `.jar` files in a pack's folder.
pub(crate) fn jar_names(folder: &Path) -> std::io::Result<Vec<String>> {
    Ok(std::fs::read_dir(folder)?
        .flatten()
        .filter(|entry| !entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| has_jar_extension(name))
        .collect())
}

/// The `jars` in `folder` none of `mods` put there: a pack's unknown mods,
/// which a listing announces and identification looks up. An uploaded entry is
/// named by its file's hash, so a jar rebuilt over an uploaded one is unknown
/// again: the entry would install the old build.
pub(crate) fn unlisted(folder: &Path, mut jars: Vec<String>, mods: &[InstalledMod]) -> Vec<String> {
    let listed: std::collections::HashMap<String, &InstalledMod> = mods
        .iter()
        .filter_map(|mod_| Some((download_file_name(&mod_.download_url)?, mod_)))
        .collect();
    jars.retain(|jar| {
        listed
            .get(jar)
            .is_none_or(|entry| is_changed_upload(entry, &folder.join(jar)))
    });
    jars
}

/// Whether `file`, the jar of `entry`, is another build than the one uploaded.
fn is_changed_upload(entry: &InstalledMod, file: &Path) -> bool {
    entry.source == ModSource::Quadrant
        && cached_sha512(file).is_ok_and(|sha512| sha512 != entry.id)
}

/// A file's SHA-512, remembered until the file's size or modification
/// time changes: every listing of a pack asks for its uploaded jars.
fn cached_sha512(file: &Path) -> std::io::Result<String> {
    type Hashed = (u64, std::time::SystemTime, String);
    static HASHES: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, Hashed>>,
    > = std::sync::LazyLock::new(Default::default);
    let hashes = || {
        HASHES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };

    let metadata = std::fs::metadata(file)?;
    let (size, modified) = (metadata.len(), metadata.modified()?);
    if let Some((known_size, known_modified, sha512)) = hashes().get(file)
        && (*known_size, *known_modified) == (size, modified)
    {
        return Ok(sha512.clone());
    }
    let sha512 = hash_file(file)?.sha512;
    hashes().insert(file.to_path_buf(), (size, modified, sha512.clone()));
    Ok(sha512)
}

/// What the providers know about a set of jars.
#[derive(Default)]
pub(crate) struct IdentifiedJars {
    pub mods: Vec<IdentifiedMod>,
    /// File names of jars CurseForge publishes but whose author doesn't let
    /// other apps download them, so no entry could install them.
    pub barred_on_curseforge: Vec<String>,
    pub curseforge_failed: bool,
    pub modrinth_error: Option<anyhow::Error>,
}

/// Looks `jars` up on each enabled provider. A provider that fails leaves the
/// other's answers standing.
pub(crate) async fn identify_jars(
    jars: &[UnknownJar],
    curseforge_enabled: bool,
    modrinth_enabled: bool,
) -> IdentifiedJars {
    let mut found = IdentifiedJars::default();
    if jars.is_empty() {
        return found;
    }
    if curseforge_enabled && Provider::CurseForge.is_available() {
        match curseforge::identify(jars).await {
            Ok((mods, barred)) => {
                found.mods = mods;
                found.barred_on_curseforge = barred;
            }
            Err(error) => {
                log::warn!("CurseForge could not identify the unknown mods: {error}");
                found.curseforge_failed = true;
            }
        }
    }
    if modrinth_enabled {
        match modrinth::identify(jars).await {
            Ok(mut mods) => found.mods.append(&mut mods),
            Err(error) => found.modrinth_error = Some(error),
        }
    }
    found
}

/// A `.jar` in a pack folder that no manifest entry installs, with the hashes the
/// providers identify files by.
pub(crate) struct UnknownJar {
    pub file_name: String,
    pub size: u64,
    /// Whether the file is a jar by [`is_jar`].
    pub is_jar: bool,
    pub sha1: String,
    pub sha512: String,
    pub fingerprint: u32,
}

/// Reads and hashes the pack's unknown jars once, on a blocking thread, for
/// every provider to look up.
pub(crate) async fn unknown_jars(mc_folder: &Path, modpack: &str) -> Result<Vec<UnknownJar>> {
    let listed = crate::modpacks::get_modpack(mc_folder, modpack)
        .await?
        .ok_or_else(|| anyhow::Error::from(crate::error::ErrorCode::ModpackMissing))?;
    let modpack_folder = crate::models::modpack_path(mc_folder, modpack);
    tokio::task::spawn_blocking(move || {
        let mut jars = Vec::new();
        for file_name in unlisted(&modpack_folder, jar_names(&modpack_folder)?, &listed.mods) {
            let contents = match std::fs::read(modpack_folder.join(&file_name)) {
                Ok(contents) => contents,
                Err(error) => {
                    log::warn!("Skipping unreadable file {file_name}: {error}");
                    continue;
                }
            };
            let Hashes { sha1, sha512 } = Hashes::of(&contents);
            jars.push(UnknownJar {
                size: contents.len() as u64,
                is_jar: is_jar(&modpack_folder.join(&file_name)),
                sha1,
                sha512,
                fingerprint: curseforge_fingerprint::compute_hash(&contents),
                file_name,
            });
        }
        Ok(jars)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{models::InstalledModpack, settings::MemorySettings};

    #[test]
    fn mod_type_reads_every_label_a_frontend_sends() {
        for (label, expected) in [
            ("\"Mod\"", ModType::Mod),
            ("\"ResourcePack\"", ModType::ResourcePack),
            ("\"ShaderPack\"", ModType::ShaderPack),
            ("\"Shader\"", ModType::ShaderPack),
            ("\"DataPack\"", ModType::DataPack),
            ("\"Unknown\"", ModType::Unknown),
        ] {
            assert_eq!(
                serde_json::from_str::<ModType>(label).unwrap(),
                expected,
                "{label}"
            );
        }
        assert_eq!(
            serde_json::to_string(&ModType::ShaderPack).unwrap(),
            "\"ShaderPack\""
        );
    }

    #[test]
    fn a_mods_file_goes_into_the_pack_and_its_entry_into_the_manifest() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(dir.path(), "alpha", Vec::new());

        let saved = install_into_alpha(
            dir.path(),
            mod_entry("mod", ModSource::Online, "", "mod.jar"),
        );

        assert_eq!(saved.mods.len(), 1);
        assert_eq!(saved.mods[0].sha512, Some(cache::sha512_hex(b"new bytes")));
        let folder = dir.path().join("modpacks/alpha");
        assert_eq!(
            std::fs::read_to_string(folder.join("mod.jar")).unwrap(),
            "new bytes"
        );
        // The copy goes through a temp file that does not outlive it.
        let mut names: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["mod.jar", "modConfigV2.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_mods_file_is_never_written_through_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(dir.path(), "alpha", Vec::new());
        let elsewhere = dir.path().join("elsewhere.txt");
        std::fs::write(&elsewhere, "keep").unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.path().join("modpacks/alpha/mod.jar")).unwrap();

        let entry = mod_entry("mod", ModSource::Online, "", "mod.jar");
        assert!(try_install_into_alpha(dir.path(), entry).is_err());

        assert_eq!(std::fs::read_to_string(elsewhere).unwrap(), "keep");
    }

    #[test]
    fn a_provider_file_must_match_every_hash_it_names() {
        let file = |sha1: &str, sha512: Option<String>| UniversalModFile {
            id: None,
            file_name: "mod.jar".to_string(),
            download_url: "https://cdn.modrinth.com/mod.jar".to_string(),
            sha1: sha1.to_string(),
            sha512,
            size: 3,
        };
        let sha1 = file_hash(b"jar");
        let sha512 = Some(cache::sha512_hex(b"jar"));
        assert!(file(&sha1, None).matches(b"jar"));
        assert!(file("", sha512.clone()).matches(b"jar"));
        assert!(file(&sha1, sha512.clone()).matches(b"jar"));
        assert!(!file(&sha1, Some(cache::sha512_hex(b"other"))).matches(b"jar"));
        assert!(!file(&file_hash(b"other"), sha512).matches(b"jar"));
        assert!(!file("", None).matches(b"jar"));
    }

    fn seed_modpack(mc_folder: &Path, name: &str, mods: Vec<InstalledMod>) {
        crate::modpacks::create_modpack(mc_folder, name, "1.20.1", ModLoader::Fabric).unwrap();
        PackDir::open(mc_folder, name)
            .unwrap()
            .edit(|manifest| {
                manifest.mods = mods;
                Ok(())
            })
            .unwrap();
    }

    fn manifest(mc_folder: &Path, modpack: &str) -> InstalledModpack {
        let pack = PackDir::open(mc_folder, modpack).unwrap();
        pack.manifest().unwrap().unwrap()
    }

    fn installed_jar(mc_folder: &Path, modpack: &str, file_name: &str) -> PathBuf {
        let path = crate::models::modpack_path(mc_folder, modpack).join(file_name);
        std::fs::write(&path, "old bytes").unwrap();
        path
    }

    fn mod_entry(id: &str, source: ModSource, slug: &str, file_name: &str) -> InstalledMod {
        InstalledMod {
            slug: slug.to_string(),
            ..InstalledMod::minimal(
                id.to_string(),
                source,
                format!("https://example.invalid/{file_name}"),
            )
        }
    }

    fn try_install_into_alpha(mc_folder: &Path, entry: InstalledMod) -> Result<()> {
        let file = mc_folder.join("download.jar");
        std::fs::write(&file, "new bytes").unwrap();
        let file_name = download_file_name(&entry.download_url).unwrap();
        put_in_pack(
            &PackDir::open(mc_folder, "alpha")?,
            &file,
            &file_name,
            entry,
        )
    }

    fn install_into_alpha(mc_folder: &Path, entry: InstalledMod) -> InstalledModpack {
        try_install_into_alpha(mc_folder, entry).unwrap();
        manifest(mc_folder, "alpha")
    }

    #[test]
    fn a_new_file_of_a_mod_replaces_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(
            dir.path(),
            "alpha",
            vec![mod_entry(
                "sodium",
                ModSource::Modrinth,
                "",
                "sodium-old.jar",
            )],
        );
        let old_jar = installed_jar(dir.path(), "alpha", "sodium-old.jar");

        let updated = install_into_alpha(
            dir.path(),
            mod_entry("sodium", ModSource::Modrinth, "", "sodium-new.jar"),
        );

        assert_eq!(updated.mods.len(), 1);
        assert!(!old_jar.exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("modpacks/alpha/sodium-new.jar")).unwrap(),
            "new bytes"
        );
    }

    #[test]
    fn a_new_file_of_a_mod_can_have_the_name_of_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(
            dir.path(),
            "alpha",
            vec![mod_entry("sodium", ModSource::Modrinth, "", "sodium.jar")],
        );
        let jar = installed_jar(dir.path(), "alpha", "sodium.jar");

        let updated = install_into_alpha(
            dir.path(),
            mod_entry("sodium", ModSource::Modrinth, "", "sodium.jar"),
        );

        assert_eq!(updated.mods.len(), 1);
        assert_eq!(std::fs::read_to_string(&jar).unwrap(), "new bytes");
    }

    // On a case-insensitive filesystem both names are one file, and deleting
    // the "old" jar would delete the one just installed.
    #[test]
    fn a_new_file_stays_when_its_name_differs_from_the_old_one_only_by_case() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(
            dir.path(),
            "alpha",
            vec![mod_entry(
                "394468",
                ModSource::CurseForge,
                "sodium",
                "Sodium.jar",
            )],
        );
        installed_jar(dir.path(), "alpha", "Sodium.jar");

        let updated = install_into_alpha(
            dir.path(),
            mod_entry("AANobbMI", ModSource::Modrinth, "sodium", "sodium.jar"),
        );

        assert_eq!(updated.mods.len(), 1);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("modpacks/alpha/sodium.jar")).unwrap(),
            "new bytes"
        );
    }

    // A jar the game holds open cannot be deleted on Windows. Its manifest
    // entry must survive so the next install still knows to remove it.
    #[cfg(windows)]
    #[test]
    fn the_entry_of_a_jar_that_could_not_be_deleted_stays() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        seed_modpack(
            dir.path(),
            "alpha",
            vec![mod_entry(
                "394468",
                ModSource::CurseForge,
                "sodium",
                "sodium-curseforge.jar",
            )],
        );
        let locked_jar = installed_jar(dir.path(), "alpha", "sodium-curseforge.jar");
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked_jar)
            .unwrap();
        let install = || {
            let entry = mod_entry(
                "AANobbMI",
                ModSource::Modrinth,
                "sodium",
                "sodium-modrinth.jar",
            );
            try_install_into_alpha(dir.path(), entry)
        };

        assert!(install().is_err());
        assert_eq!(manifest(dir.path(), "alpha").mods[0].id, "394468");

        drop(lock);
        install().unwrap();
        assert_eq!(manifest(dir.path(), "alpha").mods.len(), 1);
        assert!(!locked_jar.exists());
    }

    #[test]
    fn a_mod_replaces_the_same_one_from_the_other_provider() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(
            dir.path(),
            "alpha",
            vec![mod_entry(
                "394468",
                ModSource::CurseForge,
                "Sodium",
                "sodium-curseforge.jar",
            )],
        );
        let old_jar = installed_jar(dir.path(), "alpha", "sodium-curseforge.jar");

        let updated = install_into_alpha(
            dir.path(),
            mod_entry(
                "AANobbMI",
                ModSource::Modrinth,
                "sodium",
                "sodium-modrinth.jar",
            ),
        );

        assert_eq!(updated.mods.len(), 1);
        assert_eq!(updated.mods[0].id, "AANobbMI");
        assert!(!old_jar.exists());
        assert!(
            dir.path()
                .join("modpacks/alpha/sodium-modrinth.jar")
                .is_file()
        );
    }

    #[test]
    fn other_mods_stay_when_one_is_installed() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(
            dir.path(),
            "alpha",
            vec![
                mod_entry("360438", ModSource::CurseForge, "lithium", "lithium.jar"),
                mod_entry("238222", ModSource::CurseForge, "", "jei.jar"),
            ],
        );
        let lithium_jar = installed_jar(dir.path(), "alpha", "lithium.jar");
        let jei_jar = installed_jar(dir.path(), "alpha", "jei.jar");

        let updated = install_into_alpha(
            dir.path(),
            mod_entry(
                "AANobbMI",
                ModSource::Modrinth,
                "sodium",
                "sodium-modrinth.jar",
            ),
        );

        assert_eq!(updated.mods.len(), 3);
        assert!(lithium_jar.is_file());
        assert!(jei_jar.is_file());
    }

    #[test]
    fn mod_type_from_string_covers_aliases_and_fallback() {
        let cases = [
            ("mod", ModType::Mod),
            ("Mod", ModType::Mod),
            ("shader", ModType::ShaderPack),
            ("shaderpack", ModType::ShaderPack),
            ("ShaderPack", ModType::ShaderPack),
            ("resourcepack", ModType::ResourcePack),
            ("modpack", ModType::Modpack),
            ("datapack", ModType::DataPack),
            ("", ModType::Unknown),
            ("plugin", ModType::Unknown),
        ];
        for (input, expected) in cases {
            assert_eq!(ModType::from(input.to_string()), expected, "{input:?}");
        }
    }

    #[test]
    fn mod_type_curseforge_class_ids_round_trip() {
        let cases = [
            (ModType::Mod, 6),
            (ModType::ResourcePack, 12),
            (ModType::ShaderPack, 6552),
            (ModType::Modpack, 4471),
            (ModType::DataPack, 6945),
        ];
        for (mod_type, class_id) in cases {
            assert_eq!(mod_type.curseforge_id(), class_id as i32);
            assert_eq!(ModType::from_curseforge_class(class_id), mod_type);
        }
        assert_eq!(ModType::Unknown.curseforge_id(), 999);
        assert_eq!(ModType::from_curseforge_class(0), ModType::Unknown);
        assert_eq!(ModType::from_curseforge_class(999), ModType::Unknown);
    }

    #[test]
    fn modrinth_has_a_word_for_every_content_type() {
        assert_eq!(ModType::Mod.modrinth_name(), "mod");
        assert_eq!(ModType::ResourcePack.modrinth_name(), "resourcepack");
        assert_eq!(ModType::ShaderPack.modrinth_name(), "shader");
        assert_eq!(ModType::Modpack.modrinth_name(), "modpack");
        assert_eq!(ModType::DataPack.modrinth_name(), "datapack");
        assert_eq!(ModType::Unknown.modrinth_name(), "unknown");
    }

    #[test]
    fn get_user_agent_embeds_crate_version() {
        let agent = get_user_agent();
        assert!(agent.starts_with("QuadrantMC/quadrant/v"));
        assert!(agent.contains(env!("CARGO_PKG_VERSION")));
    }

    #[derive(Default)]
    struct CollectingEvents {
        events: std::sync::Mutex<Vec<HostEvent>>,
    }

    impl EventSink for CollectingEvents {
        fn publish(&self, event: HostEvent) {
            self.events.lock().unwrap().push(event);
        }
    }

    fn mod_on_modrinth(id: &str) -> ProjectRef {
        ProjectRef {
            provider: Provider::Modrinth,
            id: id.to_string(),
        }
    }

    fn newest() -> FileChoice {
        FileChoice::Newest {
            minecraft: "1.20.1".to_string(),
            loader: ModLoader::Fabric,
        }
    }

    /// A file of `bytes` at `url`.
    fn file_at(url: String, bytes: &[u8]) -> UniversalModFile {
        UniversalModFile {
            id: None,
            file_name: "file".to_string(),
            download_url: url,
            sha1: file_hash(bytes),
            sha512: None,
            size: bytes.len() as u64,
        }
    }

    /// A modpack to install into.
    fn into_alpha(mc_folder: &Path) -> InstallTarget {
        if !crate::models::modpack_path(mc_folder, "alpha").exists() {
            seed_modpack(mc_folder, "alpha", Vec::new());
        }
        InstallTarget::Pack(PackDir::open(mc_folder, "alpha").unwrap())
    }

    /// A Modrinth version of Sodium whose file is `name`, with these bytes.
    fn sodium_version(server: &httpmock::MockServer, name: &str, bytes: &[u8]) -> Value {
        json!({
            "project_id": "AANobbMI",
            "date_published": "2026-01-01T00:00:00Z",
            "files": [{
                "hashes": { "sha1": file_hash(bytes), "sha512": cache::sha512_hex(bytes) },
                "url": server.url(format!("/{name}")),
                "filename": name,
                "primary": true,
                "size": bytes.len()
            }]
        })
    }

    #[tokio::test]
    async fn a_mod_counts_as_usage_once_it_is_installed() {
        let _guard = cache::tests::set_cache_dir();
        let server = http::ProviderServer::start().await;
        let version = sodium_version(&server, "sodium.jar", b"mod bytes");
        server.mock(|when, then| {
            when.path("/v2/project/sodium/version");
            then.status(200).json_body(json!([version]));
        });
        let dir = tempfile::tempdir().unwrap();
        let settings = MemorySettings::default();
        let install_file = async |file| {
            let events = CollectingEvents::default();
            let sodium = mod_on_modrinth("sodium");
            install(&sodium, file, into_alpha(dir.path()), &settings, &events).await
        };
        let counted = || settings.get(&crate::settings::MODRINTH_USAGE).unwrap();

        // The download answers 404.
        install_file(newest()).await.unwrap_err();
        assert_eq!(counted(), 0);

        server.mock(|when, then| {
            when.path("/sodium.jar");
            then.status(200).body("mod bytes");
        });
        install_file(newest()).await.unwrap();
        assert_eq!(counted(), 1);
        assert_eq!(settings.writes(), 1);

        let update = file_at(server.url("/sodium.jar"), b"mod bytes");
        install_file(FileChoice::Resolved(update)).await.unwrap();
        assert_eq!(counted(), 1);
    }

    #[tokio::test]
    async fn the_named_version_of_a_modrinth_mod_is_the_one_installed() {
        let _guard = cache::tests::set_cache_dir();
        let server = http::ProviderServer::start().await;
        let newest = sodium_version(&server, "new.jar", b"new");
        let named = sodium_version(&server, "old.jar", b"old");
        server.mock(|when, then| {
            when.path_matches("/v2/project/(sodium|lithium)/version");
            then.status(200).json_body(json!([newest]));
        });
        server.mock(|when, then| {
            when.path("/v2/version/named");
            then.status(200).json_body(named);
        });
        for (path, body) in [("/new.jar", "new"), ("/old.jar", "old")] {
            server.mock(|when, then| {
                when.path(path);
                then.status(200).body(body);
            });
        }
        for (slug, id) in [("sodium", "AANobbMI"), ("lithium", "gvQqBUqZ")] {
            server.mock(|when, then| {
                when.path(format!("/v2/project/{slug}"));
                then.status(200).json_body(json!({
                    "id": id, "slug": slug, "title": slug, "project_type": "mod"
                }));
            });
        }
        let dir = tempfile::tempdir().unwrap();
        let install_named = async |id: &str| {
            install(
                &mod_on_modrinth(id),
                FileChoice::Exact("named".to_string()),
                into_alpha(dir.path()),
                &MemorySettings::default(),
                &CollectingEvents::default(),
            )
            .await
        };

        install_named("sodium").await.unwrap();
        assert!(dir.path().join("modpacks/alpha/old.jar").is_file());
        assert!(!dir.path().join("modpacks/alpha/new.jar").exists());
        // Not under the slug it was asked for by.
        assert_eq!(manifest(dir.path(), "alpha").mods[0].id, "AANobbMI");

        // The version is Sodium's.
        let error = install_named("lithium").await.unwrap_err();
        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorNotFound"
        );
        assert_eq!(manifest(dir.path(), "alpha").mods.len(), 1);
    }

    #[tokio::test]
    async fn an_update_says_how_far_it_is_like_any_install() {
        let _guard = cache::tests::set_cache_dir();
        let server = http::ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/sodium.jar");
            then.status(200).body("mod bytes");
        });
        let dir = tempfile::tempdir().unwrap();
        let events = CollectingEvents::default();

        install(
            &mod_on_modrinth("sodium"),
            FileChoice::Resolved(file_at(server.url("/sodium.jar"), b"mod bytes")),
            into_alpha(dir.path()),
            &MemorySettings::default(),
            &events,
        )
        .await
        .unwrap();

        let events = events.events.into_inner().unwrap();
        let at = |stage, progress| {
            HostEvent::ModProgress(ModProgress {
                mod_id: "sodium".to_string(),
                modpack: Some("alpha".to_string()),
                stage,
                progress,
            })
        };
        assert_eq!(
            events[events.len() - 3..],
            [
                at(ModStage::Download, Progress::DONE),
                at(ModStage::Install, Progress::new(0.5)),
                at(ModStage::Install, Progress::DONE),
            ]
        );
    }

    #[tokio::test]
    async fn a_pack_is_downloaded_once_for_every_game_folder_it_goes_to() {
        let _guard = cache::tests::set_cache_dir();
        let server = http::ProviderServer::start().await;
        let download = server.mock(|when, then| {
            when.path("/Faithful.zip");
            then.status(200).body("pack bytes");
        });
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("minecraft"), dir.path().join("other")];

        install(
            &mod_on_modrinth("faithful"),
            FileChoice::Resolved(file_at(server.url("/Faithful.zip"), b"pack bytes")),
            InstallTarget::GameDirs {
                kind: ContentKind::ResourcePack,
                dirs: roots.iter().map(|root| GameDir::minecraft(root)).collect(),
            },
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        download.assert_calls(1);
        for root in roots {
            let pack = std::fs::read(root.join("resourcepacks/Faithful.zip"));
            assert_eq!(pack.unwrap(), b"pack bytes");
        }
    }

    #[tokio::test]
    async fn a_target_nothing_can_go_to_is_refused_before_the_download() {
        let server = http::ProviderServer::start().await;
        let any = server.mock(|_, then| {
            then.status(200);
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("modpacks/bare")).unwrap();
        let without_manifest = InstallTarget::Pack(PackDir::open(dir.path(), "bare").unwrap());
        let nowhere = InstallTarget::GameDirs {
            kind: ContentKind::ShaderPack,
            dirs: Vec::new(),
        };
        for (target, expected) in [
            (without_manifest, "errorModpackMissing"),
            (nowhere, "errorInvalidRequest"),
        ] {
            let error = install(
                &mod_on_modrinth("sodium"),
                newest(),
                target,
                &MemorySettings::default(),
                &CollectingEvents::default(),
            )
            .await
            .unwrap_err();
            assert_eq!(error.to_string(), expected);
        }
        any.assert_calls(0);
    }

    #[tokio::test]
    async fn a_file_is_downloaded_only_from_its_providers_cdn() {
        let dir = tempfile::tempdir().unwrap();
        let attempt = async |provider, url: &str| {
            let events = CollectingEvents::default();
            let error = install(
                &ProjectRef {
                    provider,
                    id: "x".to_string(),
                },
                FileChoice::Resolved(file_at(url.to_string(), b"mod bytes")),
                into_alpha(dir.path()),
                &MemorySettings::default(),
                &events,
            )
            .await
            .unwrap_err();
            assert!(events.events.lock().unwrap().is_empty(), "{url}");
            error.to_string()
        };
        for (provider, url) in [
            (Provider::Modrinth, "https://evil.example/x.jar"),
            (Provider::Modrinth, "https://edge.forgecdn.net/files/x.jar"),
            (Provider::CurseForge, "https://cdn.modrinth.com/data/x.jar"),
        ] {
            let error = attempt(provider, url).await;
            assert_eq!(error, "errorUnsafeDownload", "{provider:?} {url}");
        }
        // Its author bars other apps from downloading it.
        let barred = attempt(Provider::CurseForge, "").await;
        assert_eq!(barred, "thirdPartyDownloadDisabled");
        assert!(manifest(dir.path(), "alpha").mods.is_empty());
    }

    #[tokio::test]
    async fn an_update_is_another_file_than_the_one_installed() {
        let server = http::ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/v2/project/AANobbMI/version")
                .query_param("game_versions", "[\"1.20.1\"]")
                .query_param("loaders", "[\"fabric\"]");
            then.status(200).json_body(serde_json::json!([{
                "project_id": "AANobbMI",
                "date_published": "2026-01-01T00:00:00Z",
                "files": [{
                    "hashes": { "sha1": "1", "sha512": "2" },
                    "url": "https://cdn.modrinth.com/new.jar",
                    "filename": "new.jar",
                    "primary": true,
                    "size": 1
                }]
            }]));
        });
        let check = |source, url: &str| {
            let installed = InstalledMod::minimal("AANobbMI".into(), source, url.into());
            async move { check_update(&installed, "1.20.1".into(), ModLoader::Fabric).await }
        };

        let old = check(ModSource::Modrinth, "https://cdn.modrinth.com/old.jar").await;
        let Ok(UpdateCheck::Available(file)) = old else {
            panic!("{old:?}");
        };
        assert_eq!(file.file_name, "new.jar");
        let new = check(ModSource::Modrinth, "https://cdn.modrinth.com/new.jar").await;
        assert!(matches!(new, Ok(UpdateCheck::UpToDate)), "{new:?}");
        let link = check(ModSource::Online, "https://cdn.modrinth.com/old.jar").await;
        assert_eq!(link.unwrap_err().to_string(), "unsupportedDownload");
    }

    #[test]
    fn an_installed_mod_is_found_by_its_id_or_by_its_slug_on_the_other_site() {
        let entry = |id: &str, source, slug: &str| InstalledMod {
            slug: slug.into(),
            ..InstalledMod::minimal(id.into(), source, String::new())
        };
        let mods = [entry("238222", ModSource::CurseForge, "jei")];
        let jei = Project::from(&entry("u6dRKJwZ", ModSource::Modrinth, "jei"));
        let sodium = Project::from(&entry("AANobbMI", ModSource::Modrinth, "sodium"));
        assert_eq!(jei.installed_in(&mods), Some(&mods[0]));
        assert_eq!(sodium.installed_in(&mods), None);
        let pack = Project {
            mod_type: ModType::ResourcePack,
            ..jei
        };
        assert_eq!(pack.installed_in(&mods), None);
    }

    #[tokio::test]
    async fn get_file_redownloads_when_cached_file_is_missing() {
        let _guard = crate::mc_mod::cache::tests::set_cache_dir();
        let server = httpmock::MockServer::start();
        let download = server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/mod.jar");
            then.status(200).body("fresh bytes");
        });
        let bytes = b"fresh bytes";
        let sha1 = crate::mc_mod::cache::file_hash(bytes);
        let cached =
            crate::mc_mod::cache::add_cache_index("mod.jar".to_string(), bytes, sha1.clone())
                .await
                .unwrap();
        std::fs::remove_file(&cached).unwrap();

        let path = get_file(
            UniversalModFile {
                id: None,
                file_name: "mod.jar".to_string(),
                download_url: format!("{}/mod.jar", server.base_url()),
                sha1,
                sha512: None,
                size: bytes.len() as u64,
            },
            |_| {},
        )
        .await
        .unwrap();

        download.assert();
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        assert!(partial_downloads().is_empty());
    }

    #[tokio::test]
    async fn get_file_reports_a_refused_download_without_blaming_sign_in() {
        let _guard = crate::mc_mod::cache::tests::set_cache_dir();
        let server = httpmock::MockServer::start();
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/refused.jar");
            then.status(403);
        });

        let error = get_file(
            UniversalModFile {
                id: None,
                file_name: "refused.jar".to_string(),
                download_url: format!("{}/refused.jar", server.base_url()),
                sha1: "0000000000000000000000000000000000000000".to_string(),
                sha512: None,
                size: 1,
            },
            |_| {},
        )
        .await
        .unwrap_err();

        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorDownloadRefused"
        );
    }

    #[tokio::test]
    async fn get_file_refuses_a_file_with_no_hash_and_a_wrong_sha512() {
        let _guard = crate::mc_mod::cache::tests::set_cache_dir();
        let server = httpmock::MockServer::start();
        let download = server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/mod.jar");
            then.status(200).body("tampered");
        });
        let file = |sha1: &str, sha512: Option<String>| UniversalModFile {
            id: None,
            file_name: "mod.jar".to_string(),
            download_url: format!("{}/mod.jar", server.base_url()),
            sha1: sha1.to_string(),
            sha512,
            size: 8,
        };

        let error = get_file(file("", None), |_| {}).await.unwrap_err();
        assert_eq!(error.to_string(), "errorChecksum");
        download.assert_calls(0);

        let error = get_file(
            file(
                &file_hash(b"tampered"),
                Some(cache::sha512_hex(b"original")),
            ),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "errorChecksum");
        download.assert_calls(1);
        assert!(partial_downloads().is_empty());
    }

    #[test]
    fn provider_ids_cannot_steer_a_request_path() {
        for (id, numeric) in [
            ("238222", true),
            ("AANobbMI", false),
            ("fabric-api", false),
            ("my_mod", false),
            ("create.addon", false),
            ("mod+(fork)", false),
            ("...", false),
        ] {
            assert_eq!(check_provider_id(id, numeric).unwrap(), id);
        }
        for (id, numeric) in [
            ("", true),
            ("../../x", true),
            ("12/../34", true),
            ("12?x=1", true),
            ("abc", true),
            ("-1", true),
            ("1.2", true),
            (".", false),
            ("..", false),
            ("a/b", false),
            ("a\\b", false),
            ("a?b", false),
            ("a#b", false),
            ("a%2fb", false),
            ("a b", false),
            (&"a".repeat(65), false),
        ] {
            let error = check_provider_id(id, numeric).unwrap_err();
            assert!(crate::error::is_not_found(&error), "{id}");
        }
    }

    #[tokio::test]
    async fn modrinth_dependencies_refuse_an_id_that_leaves_the_project_path() {
        let server = http::ProviderServer::start().await;
        let any = server.mock(|_, then| {
            then.status(200).json_body(serde_json::json!({}));
        });
        let result = Provider::Modrinth.dependencies("../../v2/search?x=").await;
        assert!(result.is_err());
        any.assert_calls(0);
    }

    fn partial_downloads() -> Vec<String> {
        let cache_dir = std::env::var("QUADRANT_TEST_CACHE_DIR").unwrap();
        std::fs::read_dir(cache_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .filter(|name| name.ends_with(".part"))
            .collect()
    }
}
