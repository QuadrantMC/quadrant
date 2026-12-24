//! Local modpack filesystem operations and import/export flows.

use crate::{
    Result,
    account::quadrant_sync::CloudLink,
    error::{ErrorCode, is_not_found},
    events::{HostEvent, Progress},
    game_dir::GameDir,
    mc_mod::{
        Provider, count_installed,
        download::{fetch, hash_file},
        enrich_installed_mod,
    },
    models::{
        InstalledMod, InstalledModpack, LocalModpack, ModLoader, ModSource, SyncInfo,
        UnreadableManifest, is_portable_file_name, is_refused_in_names, modpack_path,
    },
    pack_dir::{PackDir, SYNC_INFO, lock_packs, validate_modpack_name},
    ports::{EventSink, SettingsStore},
    prism,
};
use anyhow::{Context as _, anyhow};
use chrono::Utc;
use futures::StreamExt;
use std::{
    cmp::Ordering,
    collections::HashSet,
    io::Write,
    path::{Path, PathBuf},
};
use zip::write::{ExtendedFileOptions, FileOptions};

/// Opens `path`, creating it, and holds an exclusive advisory lock on it until
/// the returned file is dropped. Quadrant, Quadrant-Native and the CLI share
/// the data folder, the game folder and the mod cache, and this keeps their
/// read-modify-write cycles of one file from interleaving. Take it after any
/// in-process lock for the same file, never while holding it across an await.
pub fn lock_file(path: &Path) -> std::io::Result<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

/// Writes `contents` through a sibling temp file and an atomic rename, so a
/// crash mid-write never leaves a truncated manifest or metadata file behind.
pub fn write_file_atomically(
    path: impl AsRef<Path>,
    contents: impl AsRef<[u8]>,
) -> std::io::Result<()> {
    write_atomically(path.as_ref(), |file| file.write_all(contents.as_ref()))
}

/// Fills a sibling temp file with `write` and renames it over `path`, so the
/// destination is either the old file or the whole new one. Streaming callers
/// use this instead of [`write_file_atomically`] to avoid holding the contents
/// in memory.
pub(crate) fn write_atomically(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let parent = parent.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no parent")
    })?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let temp_path = parent.join(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let fill = || -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temp_path)?;
        write(&mut file)?;
        file.sync_all()?;
        std::fs::rename(&temp_path, path)
    };
    let result = fill();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

/// The empty pack that is applied so that no mods are.
pub const FREE_MODPACK: &str = "free";

/// `typed` without the characters a pack's name can't have.
pub fn strip_refused_characters(typed: &str) -> String {
    typed.replace(is_refused_in_names, "")
}

/// The pack name someone typed, or nothing when none of it can be used.
pub fn clean_name(typed: &str) -> Option<String> {
    let name = strip_refused_characters(typed).trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// The order of a list of packs: the applied one first, then the most
/// recently synced, then by name.
pub fn listing_order(a: &LocalModpack, b: &LocalModpack) -> Ordering {
    b.is_applied
        .cmp(&a.is_applied)
        .then(b.last_synced.cmp(&a.last_synced))
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
}

/// What installing a pack replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replaced {
    Nothing,
    /// The local copy of the same cloud pack, which may predate the link.
    OwnCopy,
    /// A pack that has nothing to do with the one being installed.
    AnotherPack,
}

/// What installing a pack as `name` replaces. `cloud_id` is the cloud pack it
/// comes from, if it comes from one. The folder decides, so names match in
/// whatever case the file system matches them.
///
/// Ask before an install, which replaces a pack that has nothing to do with
/// the new one just the same.
pub fn replaced_by_install(
    mc_folder: &Path,
    name: &str,
    cloud_id: Option<&str>,
) -> Result<Replaced> {
    validate_modpack_name(name)?;
    let pack = PackDir::at(mc_folder, name);
    if !pack.path().exists() {
        return Ok(Replaced::Nothing);
    }
    let Some(cloud_id) = cloud_id else {
        return Ok(Replaced::AnotherPack);
    };
    Ok(match pack.sync_info().and_then(|info| info.modpack_id) {
        Some(linked) if linked != cloud_id => Replaced::AnotherPack,
        _ => Replaced::OwnCopy,
    })
}

/// The stricter check for a name that is about to become a folder, so a new
/// or incoming pack can never alias an existing one.
pub(crate) fn validate_new_modpack_name(name: &str) -> Result<()> {
    if !is_portable_file_name(name) {
        return Err(anyhow::Error::from(ErrorCode::InvalidModpackName));
    }
    Ok(())
}

/// [`validate_new_modpack_name`] unless a pack folder has exactly this name,
/// so packs named before the portable rule can still be updated. Only an exact
/// entry counts: Windows resolves `Survival.` to `Survival`, which must still be
/// refused.
fn validate_install_modpack_name(mc_folder: &Path, name: &str) -> Result<()> {
    validate_modpack_name(name)?;
    let exists = PackDir::all(mc_folder)?
        .iter()
        .any(|pack| pack.name() == name);
    if exists {
        Ok(())
    } else {
        validate_new_modpack_name(name)
    }
}

/// Whether a manifest entry from `source` may download from `url`. Provider
/// entries come only from that provider's CDN over HTTPS, and uploaded files
/// only from the files route of the Quadrant API this build talks to, so a
/// shared or synced pack can not dress up another server as one of them.
pub fn is_trusted_download_url(source: &ModSource, url: &reqwest::Url) -> bool {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let test_server = cfg!(test) && host == "127.0.0.1";
    let host_trusted = match source {
        ModSource::Modrinth => host == "cdn.modrinth.com",
        ModSource::CurseForge => {
            matches!(
                host.as_str(),
                "edge.forgecdn.net" | "mediafilez.forgecdn.net"
            )
        }
        // Online mods are links the user added, so any HTTPS host is theirs to
        // pick. Frontends name the host before such a pack is installed.
        ModSource::Online => true,
        ModSource::Quadrant => return is_upload_file_url(url),
    };
    (url.scheme() == "https" || test_server && url.scheme() == "http")
        && (host_trusted || test_server)
}

/// Whether `url` is under the configured API's `/quadrant/uploads/files/`,
/// on its scheme, host and port. The API base already only allows plain HTTP
/// to this machine, so a development API works here exactly when the app
/// talks to one.
fn is_upload_file_url(url: &reqwest::Url) -> bool {
    let Ok(base) = reqwest::Url::parse(&crate::account::backend_base_url()) else {
        return false;
    };
    let files = format!(
        "{}/quadrant/uploads/files/",
        base.path().trim_end_matches('/')
    );
    url.scheme() == base.scheme()
        && url.host() == base.host()
        && url.port_or_known_default() == base.port_or_known_default()
        && url.path().starts_with(&files)
}

pub(crate) fn safe_download_file_name(download_url: &str, source: &ModSource) -> Result<String> {
    let url = reqwest::Url::parse(download_url)?;
    if !is_trusted_download_url(source, &url) {
        return Err(anyhow::Error::from(ErrorCode::UnsafeDownload));
    }

    let encoded = url
        .path_segments()
        .and_then(|mut segments| segments.rfind(|part| !part.is_empty()))
        .ok_or_else(|| anyhow::Error::from(ErrorCode::UnsafeDownload))?;
    let decoded = urlencoding::decode(encoded)?.into_owned();
    if !is_portable_file_name(&decoded) {
        return Err(anyhow::Error::from(ErrorCode::UnsafeDownload));
    }
    Ok(decoded)
}

/// Discovers local modpacks under `<mcFolder>/modpacks`. Names the manifests
/// lack are fetched, so this can wait for the network.
pub async fn get_modpacks(mc_folder: &Path, hide_free: bool) -> Result<Vec<LocalModpack>> {
    let mut modpacks = Vec::new();
    for pack in PackDir::all(mc_folder)? {
        if hide_free && pack.name() == FREE_MODPACK {
            continue;
        }
        modpacks.extend(list_modpack(&pack).await?);
    }
    Ok(modpacks)
}

/// The one pack `name` as [`get_modpacks`] lists it, without reading every
/// other pack.
pub async fn get_modpack(mc_folder: &Path, name: &str) -> Result<Option<LocalModpack>> {
    validate_modpack_name(name)?;
    let pack = PackDir::at(mc_folder, name);
    if !pack.path().is_dir() {
        return Ok(None);
    }
    list_modpack(&pack).await
}

/// What a frontend shows of a pack. Names the manifest lacks are fetched and
/// written back to it, so this can wait for the network: a change to a pack
/// reads its [`PackDir`] instead.
async fn list_modpack(pack: &PackDir) -> Result<Option<LocalModpack>> {
    let folder = pack.path();
    // One unreadable pack must not blank the whole listing.
    let jars = match crate::mc_mod::jar_names(&folder) {
        Ok(jars) => jars,
        Err(error) => {
            log::warn!(
                "Skipping unreadable modpack folder {}: {error}",
                folder.display()
            );
            return Ok(None);
        }
    };

    let mut listed = LocalModpack {
        name: pack.name().to_string(),
        version: "-".to_string(),
        mods: Vec::new(),
        mod_loader: ModLoader::Unknown,
        is_applied: GameDir::minecraft(pack.mc_folder()).runs(pack),
        last_synced: 0,
        modpack_id: None,
        unknown_mods: !jars.is_empty(),
        manifest_error: None,
    };
    let Some(manifest) = pack.manifest().transpose() else {
        return Ok(Some(listed));
    };
    if let Some(sync_info) = pack.sync_info() {
        listed.last_synced = sync_info.last_synced.saturating_mul(1000);
        listed.modpack_id = sync_info.modpack_id;
    }
    let mut manifest = match manifest {
        Ok(manifest) => manifest,
        Err(error) => {
            let reason = match error.downcast::<UnreadableManifest>() {
                Ok(unreadable) => unreadable.reason,
                Err(error) => error.to_string(),
            };
            log::warn!(
                "Modpack \"{}\" has an unreadable manifest: {reason}",
                pack.name()
            );
            listed.manifest_error = Some(reason);
            return Ok(Some(listed));
        }
    };

    let learned_names = enrich_unnamed_mods(&mut manifest).await;
    if (learned_names || pack.has_legacy_manifest())
        && let Err(error) = record_names(pack, &manifest.mods)
    {
        log::error!(
            "Failed to write modConfigV2.json for modpack \"{}\": {error}",
            pack.name()
        );
    }

    listed.unknown_mods = has_unknown_mods(&folder, jars, &manifest.mods).await?;
    listed.version = manifest.version;
    listed.mod_loader = manifest.mod_loader;
    listed.mods = manifest.mods;
    Ok(Some(listed))
}

/// Whether any of `jars` is an unknown mod. Uploaded jars are hashed for it, on
/// a blocking thread.
async fn has_unknown_mods(folder: &Path, jars: Vec<String>, mods: &[InstalledMod]) -> Result<bool> {
    if mods.iter().all(|mod_| mod_.source != ModSource::Quadrant) {
        return Ok(!crate::mc_mod::unlisted(folder, jars, mods).is_empty());
    }
    let (folder, mods) = (folder.to_path_buf(), mods.to_vec());
    let check = move || !crate::mc_mod::unlisted(&folder, jars, &mods).is_empty();
    Ok(tokio::task::spawn_blocking(check).await?)
}

/// How long an entry whose details could not be fetched is left alone, so an
/// offline listing does not wait on the same failing requests every time.
const ENRICH_RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(10 * 60);
const ENRICH_CONCURRENCY: usize = 8;

type EnrichKey = (String, String);

static ENRICH_FAILURES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<EnrichKey, std::time::Instant>>,
> = std::sync::LazyLock::new(Default::default);

fn enrich_key(mod_: &InstalledMod) -> EnrichKey {
    (format!("{:?}", mod_.source), mod_.id.clone())
}

/// Fetches the details of the provider entries that have no name, a few at a
/// time. Returns whether any entry learned its name.
async fn enrich_unnamed_mods(modpack: &mut InstalledModpack) -> bool {
    let now = std::time::Instant::now();
    let pending: Vec<usize> = {
        let failures = ENRICH_FAILURES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        modpack
            .mods
            .iter()
            .enumerate()
            .filter(|(_, mod_)| mod_.name.is_empty() && mod_.source.provider().is_ok())
            .filter(|(_, mod_)| {
                failures
                    .get(&enrich_key(mod_))
                    .is_none_or(|failed_at| now.duration_since(*failed_at) >= ENRICH_RETRY_AFTER)
            })
            .map(|(index, _)| index)
            .collect()
    };
    if pending.is_empty() {
        return false;
    }

    let results: Vec<(usize, Result<InstalledMod>)> =
        futures::stream::iter(pending.into_iter().map(|index| {
            let mod_ = modpack.mods[index].clone();
            async move { (index, enrich_installed_mod(mod_).await) }
        }))
        .buffer_unordered(ENRICH_CONCURRENCY)
        .collect()
        .await;

    let mut changed = false;
    let mut failures = ENRICH_FAILURES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (index, result) in results {
        let key = enrich_key(&modpack.mods[index]);
        match result {
            Ok(enriched) if !enriched.name.is_empty() => {
                failures.remove(&key);
                // A listing leaves the id as the manifest has it, which is
                // what a change to the entry names.
                modpack.mods[index] = InstalledMod {
                    id: key.1,
                    ..enriched
                };
                changed = true;
            }
            // The provider has no name for it either.
            Ok(_) => {
                failures.insert(key, now);
            }
            Err(e) => {
                log::warn!(
                    "Failed to enrich mod {} in modpack \"{}\": {}",
                    modpack.mods[index].id,
                    modpack.name,
                    e
                );
                failures.insert(key, now);
            }
        }
    }
    changed
}

/// Writes the names a listing fetched onto the manifest as it is now: the
/// fetches took a while, and another write may have landed meanwhile. Writing
/// also moves a `modConfig.json` to `modConfigV2.json`.
fn record_names(pack: &PackDir, listed: &[InstalledMod]) -> Result<()> {
    pack.edit(|manifest| {
        for mod_ in manifest.mods.iter_mut().filter(|mod_| mod_.name.is_empty()) {
            let enriched = listed.iter().find(|enriched| {
                !enriched.name.is_empty()
                    && enriched.id == mod_.id
                    && enriched.source == mod_.source
                    && enriched.download_url == mod_.download_url
            });
            if let Some(enriched) = enriched {
                *mod_ = InstalledMod {
                    sha512: mod_.sha512.take(),
                    ..enriched.clone()
                };
            }
        }
        Ok(())
    })
}

/// Applies the named modpack by making `<mcFolder>/mods` point at it.
pub fn apply_modpack(mc_folder: &Path, name: &str) -> Result<()> {
    let pack = PackDir::open(mc_folder, name)?;
    log::info!("Applying modpack \"{name}\"");
    GameDir::minecraft(mc_folder).link(&pack.lock()?, &pack)
}

/// Creates a new modpack folder and manifest.
pub fn create_modpack(
    mc_folder: &Path,
    name: &str,
    version: &str,
    mod_loader: ModLoader,
) -> Result<()> {
    validate_new_modpack_name(name)?;
    log::info!("Creating modpack \"{name}\" (version={version}, mod_loader={mod_loader:?})");
    let pack = PackDir::at(mc_folder, name);
    let lock = pack.lock()?;
    std::fs::create_dir(pack.path()).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            anyhow::Error::from(ErrorCode::ModpackExists)
        } else {
            error.into()
        }
    })?;
    let manifest = InstalledModpack {
        version: version.to_string(),
        mod_loader,
        ..pack.manifest_or_empty()?
    };
    pack.write_manifest(&lock, manifest)
}

/// What to change about a modpack. `None` keeps what it has.
#[derive(Debug, Clone, Default)]
pub struct PackChange {
    pub name: Option<String>,
    pub version: Option<String>,
    pub mod_loader: Option<ModLoader>,
}

/// Changes a modpack's name, Minecraft version and mod loader. A renamed pack
/// stays applied in the Minecraft folder and in every instance under
/// `prism_instances`. An instance whose link can't be changed is only logged.
pub fn update_modpack(
    mc_folder: &Path,
    prism_instances: Option<&Path>,
    modpack: &str,
    change: PackChange,
) -> Result<()> {
    let mut pack = PackDir::open(mc_folder, modpack)?;
    log::info!("Updating modpack \"{modpack}\": {change:?}");
    if let Some(name) = change.name.filter(|name| name != modpack) {
        pack = rename_modpack(&pack, prism_instances, &name)?;
    }
    pack.edit_or_create(|manifest| {
        if let Some(version) = change.version {
            manifest.version = version;
        }
        if let Some(mod_loader) = change.mod_loader {
            manifest.mod_loader = mod_loader;
        }
        Ok(())
    })
}

/// Renames a pack's folder and the links to it. The manifest takes the new
/// name when it is next written.
fn rename_modpack(pack: &PackDir, prism_instances: Option<&Path>, name: &str) -> Result<PackDir> {
    validate_new_modpack_name(name)?;
    let renamed = PackDir::at(pack.mc_folder(), name);
    let (old_folder, new_folder) = (pack.path(), renamed.path());
    let lock = pack.lock()?;
    // A broken manifest can't take the new name, so it refuses the rename too.
    pack.manifest()?;
    // A case-only rename on a case-insensitive file system finds the pack
    // itself at the destination.
    let is_same_folder = matches!(
        (new_folder.canonicalize(), old_folder.canonicalize()),
        (Ok(new_folder), Ok(old_folder)) if new_folder == old_folder
    );
    if !is_same_folder && (new_folder.try_exists()? || new_folder.is_symlink()) {
        return Err(anyhow::Error::from(ErrorCode::ModpackExists));
    }

    // Asked before the rename, which leaves every link to the pack dangling.
    let minecraft = GameDir::minecraft(pack.mc_folder());
    let minecraft_runs_it = minecraft.runs(pack);
    let instances = prism::instances_running(prism_instances, pack);
    std::fs::rename(&old_folder, &new_folder)?;
    for instance_dir in instances {
        // Worth a warning, not a failed rename the user would have to undo.
        if let Err(error) = GameDir::prism(&instance_dir).link(&lock, &renamed) {
            log::warn!(
                "Failed to relink Prism instance \"{}\" to \"{name}\": {error}",
                instance_dir.display()
            );
        }
    }
    if minecraft_runs_it {
        minecraft.link(&lock, &renamed)?;
    }
    Ok(renamed)
}

/// Deletes a modpack and every link to it. The Prism instances that ran it get
/// their own `mods` folder and components back; one whose link can't be changed
/// is only logged.
pub fn delete_modpack(mc_folder: &Path, prism_instances: Option<&Path>, name: &str) -> Result<()> {
    let pack = PackDir::open(mc_folder, name)?;
    log::info!("Deleting modpack \"{name}\"");
    let lock = pack.lock()?;
    for instance_dir in prism::instances_running(prism_instances, &pack) {
        if let Err(error) = prism::detach(&lock, &instance_dir) {
            log::warn!(
                "Failed to unlink Prism instance \"{}\": {error}",
                instance_dir.display()
            );
        }
    }
    let minecraft = GameDir::minecraft(mc_folder);
    if minecraft.runs(&pack) {
        minecraft.unlink(&lock)?;
    }
    std::fs::remove_dir_all(pack.path())?;
    Ok(())
}

/// Registers a mod entry inside the target modpack manifest.
pub async fn register_mod(mc_folder: &Path, modpack: &str, mut mod_: InstalledMod) -> Result<()> {
    let pack = PackDir::open(mc_folder, modpack)?;
    log::info!("Registering mod {} in modpack \"{modpack}\"", mod_.id);

    match enrich_installed_mod(mod_.clone()).await {
        Ok(enriched) => mod_ = enriched,
        Err(e) => log::warn!(
            "Failed to enrich mod {} in modpack \"{modpack}\": {e}",
            mod_.id
        ),
    }

    // The file already in the pack is what this entry installs. A hash sent
    // along (from identifying a renamed file) only stands in when it is absent.
    let file_name = crate::mc_mod::download_file_name(&mod_.download_url);
    let installed_file = file_name
        .as_ref()
        .map(|file_name| pack.path().join(file_name))
        .filter(|path| path.is_file());
    let mut installed_sha512 = None;
    if let Some(path) = installed_file {
        let sha512 = tokio::task::spawn_blocking(move || hash_file(&path))
            .await??
            .sha512;
        // An uploaded file is named by its hash, so an entry whose file no
        // longer hashes to its id would install something else than the jar
        // the server keeps.
        if mod_.source == ModSource::Quadrant && sha512 != mod_.id {
            return Err(anyhow::Error::from(ErrorCode::UploadFileChanged));
        }
        installed_sha512 = Some(sha512.clone());
        mod_.sha512 = Some(sha512);
    }

    pack.edit_or_create(|manifest| {
        let registered = |existing: &InstalledMod| {
            existing.id == mod_.id || existing.source == mod_.source && existing.is_same_mod(&mod_)
        };
        if manifest.mods.iter().any(registered) {
            return Err(anyhow::Error::from(ErrorCode::ModAlreadyRegistered));
        }
        // An uploaded entry is named by its file's hash. One whose file has been
        // replaced by another build would install the old one over it.
        if let Some(sha512) = installed_sha512 {
            manifest.mods.retain(|existing| {
                existing.source != ModSource::Quadrant
                    || existing.id == sha512
                    || crate::mc_mod::download_file_name(&existing.download_url) != file_name
            });
        }
        manifest.mods.push(mod_);
        Ok(())
    })
}

/// Removes a mod entry and its downloaded file from a modpack.
pub fn delete_mod(mc_folder: &Path, modpack: &str, mod_id: &str) -> Result<()> {
    let pack = PackDir::open(mc_folder, modpack)?;
    log::info!("Deleting mod {mod_id} from modpack \"{modpack}\"");
    pack.edit(|manifest| {
        let (deleted, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut manifest.mods)
            .into_iter()
            .partition(|mod_| mod_.id == mod_id);
        if deleted.is_empty() {
            return Err(crate::error::ErrorCode::ModMissing.into());
        }
        for mod_ in deleted {
            // Entries whose download URL fails the current policy (legacy
            // manifests, manually edited packs) must still be removable from
            // the manifest; only their on-disk file is left alone.
            match safe_download_file_name(&mod_.download_url, &mod_.source) {
                Ok(name) => {
                    let file = pack.path().join(name);
                    if file.exists() {
                        std::fs::remove_file(file)?;
                    }
                }
                Err(error) => log::warn!(
                    "Removing mod {mod_id} from \"{modpack}\" without deleting its file: {error}"
                ),
            }
        }
        manifest.mods = kept;
        Ok(())
    })
}

/// Fails when the named pack has a manifest that does not parse, so a caller
/// holding a listing from elsewhere cannot push it over the real one.
pub fn check_manifest_readable(mc_folder: &Path, name: &str) -> Result<()> {
    validate_modpack_name(name)?;
    PackDir::at(mc_folder, name).manifest().map(drop)
}

/// Records a `sha512` for every entry whose file is in its pack folder but
/// whose manifest predates hashes, and returns how many it recorded. It runs
/// on every launch: entries that have one, and packs with nothing to add, are
/// left alone, so after the first launch of a version it finds no work.
pub async fn backfill_mod_hashes(mc_folder: &Path) -> Result<usize> {
    let mc_folder = mc_folder.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut recorded = 0;
        for pack in PackDir::all(&mc_folder)? {
            match backfill_pack_hashes(&pack) {
                Ok(count) => recorded += count,
                Err(error) => log::warn!(
                    "Skipped recording file hashes for {}: {error}",
                    pack.path().display()
                ),
            }
        }
        Ok(recorded)
    })
    .await?
}

fn backfill_pack_hashes(pack: &PackDir) -> Result<usize> {
    let Some(manifest) = pack.manifest()? else {
        return Ok(0);
    };
    let folder = pack.path();
    let hashes: Vec<(String, String)> = manifest
        .mods
        .into_iter()
        .filter(|mod_| mod_.sha512.is_none())
        .filter_map(|mod_| {
            let path = folder.join(crate::mc_mod::download_file_name(&mod_.download_url)?);
            let hash = hash_file(&path).ok()?.sha512;
            Some((mod_.download_url, hash))
        })
        .collect();
    if hashes.is_empty() {
        return Ok(0);
    }

    // Hashing took a while, so only entries that still name the same download
    // take a hash.
    pack.edit(|manifest| {
        let mut recorded = 0;
        for mod_ in manifest
            .mods
            .iter_mut()
            .filter(|mod_| mod_.sha512.is_none())
        {
            if let Some((_, hash)) = hashes.iter().find(|(url, _)| url == &mod_.download_url) {
                mod_.sha512 = Some(hash.clone());
                recorded += 1;
            }
        }
        Ok(recorded)
    })
}

/// Persists the sync metadata for a modpack. One that was renamed while it
/// synced is found by the cloud modpack it is linked to: without the new time
/// its next push would look like one from an old copy.
pub fn set_modpack_sync_date(
    mc_folder: &Path,
    time: u64,
    modpack: &str,
    modpack_id: Option<&str>,
) -> Result<()> {
    validate_modpack_name(modpack)?;
    let info = SyncInfo {
        last_synced: time as i64,
        modpack_id: modpack_id.map(ToOwned::to_owned),
    };
    let lock = lock_packs(mc_folder)?;
    let mut pack = PackDir::at(mc_folder, modpack);
    if !pack.path().is_dir() {
        let is_linked = |pack: &PackDir| {
            let linked_to = pack.sync_info().and_then(|info| info.modpack_id);
            linked_to.is_some() && linked_to == info.modpack_id
        };
        pack = PackDir::all(mc_folder)?
            .into_iter()
            .find(is_linked)
            .ok_or(ErrorCode::ModpackMissing)?;
    }
    pack.set_sync_info(&lock, &info)
}

/// The entries of an incoming mod list that deserve a warning before it is
/// installed over `current`, the list it replaces.
#[derive(Debug, Clone, Default)]
pub struct IncomingModsReview {
    /// New or changed entries that download from a link someone added, which
    /// can be any HTTPS host.
    pub online: Vec<InstalledMod>,
    /// New or changed entries with no `sha512`, so their files can not be
    /// verified. Packs shared from older versions have none at all.
    pub unverified: Vec<InstalledMod>,
    /// New or changed files uploaded to Quadrant by an account other than
    /// this one, which no provider published.
    pub uploaded_by_others: Vec<InstalledMod>,
}

/// Sorts out the incoming entries that are new or changed against `current`
/// (same id, source and download). Pass an empty `current` to review a whole
/// shared pack. `own_uploads` holds the SHA-512s of the signed-in account's
/// uploads; pass none when signed out, so every uploaded file is reviewed.
pub fn review_incoming_mods(
    current: &[InstalledMod],
    incoming: &[InstalledMod],
    own_uploads: &std::collections::HashSet<String>,
) -> IncomingModsReview {
    let mut review = IncomingModsReview::default();
    let changed = incoming.iter().filter(|mod_| {
        !current.iter().any(|existing| {
            existing.id == mod_.id
                && existing.source == mod_.source
                && existing.download_url == mod_.download_url
        })
    });
    for mod_ in changed {
        if mod_.source == ModSource::Online {
            review.online.push(mod_.clone());
        }
        // Judged by the hash the download is checked against, not the id a
        // shared manifest could copy from one of this account's uploads.
        let own = mod_
            .sha512
            .as_ref()
            .is_some_and(|hash| own_uploads.contains(hash));
        if mod_.source == ModSource::Quadrant && !own {
            review.uploaded_by_others.push(mod_.clone());
        }
        if mod_.sha512.is_none() {
            review.unverified.push(mod_.clone());
        }
    }
    review
}

/// Downloads the files declared by a modpack manifest into its local folder.
///
/// Whatever pack had the name is replaced, so its Quadrant Sync link goes too:
/// the next sync would push the new contents over the cloud copy of the old
/// pack. A failed install leaves an existing pack and its link alone, and
/// removes the folder it made for a new one.
///
/// Progress is emitted through [`HostEvent::ModpackDownloadProgress`].
pub async fn install_modpack(
    mc_folder: &Path,
    mod_config: InstalledModpack,
    settings: &impl SettingsStore,
    event_sink: &impl EventSink,
) -> Result<()> {
    install(mc_folder, mod_config, None, settings, event_sink).await
}

/// [`install_modpack`] for a pack from Quadrant Sync, linked to its cloud copy
/// in the same change.
///
/// Fails with [`ErrorCode::CloudLinkNotSaved`] when the pack was installed but
/// the link couldn't be written. The pack is an ordinary local one then.
pub async fn install_synced_modpack(
    mc_folder: &Path,
    mod_config: InstalledModpack,
    link: &CloudLink,
    settings: &impl SettingsStore,
    event_sink: &impl EventSink,
) -> Result<()> {
    install(mc_folder, mod_config, Some(link), settings, event_sink).await
}

async fn install(
    mc_folder: &Path,
    mod_config: InstalledModpack,
    link: Option<&CloudLink>,
    settings: &impl SettingsStore,
    event_sink: &impl EventSink,
) -> Result<()> {
    let mut announced = AnnouncedInstall {
        modpack: mod_config.name.clone(),
        event_sink,
        finished: false,
    };
    install_files(mc_folder, mod_config, link, settings, event_sink).await?;
    announced.finished = true;
    Ok(())
}

/// Says that no more progress comes of an install that doesn't finish, also
/// when its future is dropped: signing out ends an automatic update that way.
struct AnnouncedInstall<'a, E: EventSink> {
    modpack: String,
    event_sink: &'a E,
    finished: bool,
}

impl<E: EventSink> Drop for AnnouncedInstall<'_, E> {
    fn drop(&mut self) {
        if !self.finished {
            let modpack = std::mem::take(&mut self.modpack);
            self.event_sink
                .publish(HostEvent::ModpackDownloadFailed { modpack });
        }
    }
}

async fn install_files(
    mc_folder: &Path,
    mut mod_config: InstalledModpack,
    link: Option<&CloudLink>,
    settings: &impl SettingsStore,
    event_sink: &impl EventSink,
) -> Result<()> {
    validate_install_modpack_name(mc_folder, &mod_config.name)?;
    log::info!(
        "Installing modpack \"{}\" ({} mod(s))",
        mod_config.name,
        mod_config.mods.len()
    );

    let expected_file_names = mod_config
        .mods
        .iter()
        .map(|mod_| safe_download_file_name(&mod_.download_url, &mod_.source))
        .collect::<Result<Vec<_>>>()?;
    // Case-insensitive file systems would download both into one file.
    let mut unique_file_names = HashSet::new();
    for name in &expected_file_names {
        if !unique_file_names.insert(name.to_lowercase()) {
            return Err(anyhow!("Duplicate download file name: {name}"));
        }
    }

    let pack = PackDir::at(mc_folder, &mod_config.name);
    let modpack_folder = pack.path();
    let mut new_folder = NewPackFolder::create(&modpack_folder)?;
    let old_mod_config = pack.manifest()?;

    enrich_unnamed_mods(&mut mod_config).await;

    let staging = modpack_folder.join(format!(
        ".quadrant-install-{}",
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir(&staging)?;
    let staging = StagingDir(staging);
    let downloaded = download_missing_files(
        &mut mod_config,
        &expected_file_names,
        &modpack_folder,
        &staging.0,
        old_mod_config.as_ref(),
        event_sink,
    )
    .await?;

    let lock = pack.lock()?;
    let current_mod_config = pack.manifest()?;
    // Only files the manifest tracks now go, and the plan is made before
    // anything moves. Entries from an older URL policy still name their jar.
    let expected_lowercase: HashSet<_> = expected_file_names
        .iter()
        .map(|name| name.to_lowercase())
        .collect();
    let obsolete_files: Vec<_> = current_mod_config
        .iter()
        .flat_map(|old| &old.mods)
        .filter_map(|old_mod| crate::mc_mod::download_file_name(&old_mod.download_url))
        .filter(|old_name| !expected_lowercase.contains(&old_name.to_lowercase()))
        .map(|old_name| modpack_folder.join(old_name))
        .collect();

    pack.forget_sync_info(&lock)?;

    for entry in std::fs::read_dir(&staging.0)? {
        let entry = entry?;
        let placed = modpack_folder.join(entry.file_name());
        std::fs::rename(entry.path(), &placed)?;
        if let Some(folder) = &mut new_folder {
            folder.placed.push(placed);
        }
    }
    drop(staging);

    for old_path in obsolete_files {
        if old_path.is_file() {
            std::fs::remove_file(old_path)?;
        }
    }

    pack.write_manifest(&lock, mod_config)?;
    if let Some(folder) = &mut new_folder {
        folder.installed = true;
    }

    event_sink.publish(HostEvent::ModpackDownloadProgress {
        modpack: pack.name().to_string(),
        progress: Progress::DONE,
    });
    count_installed(settings, &downloaded);
    log::info!("Modpack installation complete");
    if let Some(link) = link {
        let info = SyncInfo {
            last_synced: link.synced_at.timestamp(),
            modpack_id: Some(link.modpack_id.clone()),
        };
        pack.set_sync_info(&lock, &info)
            .context(ErrorCode::CloudLinkNotSaved)?;
    }
    Ok(())
}

/// Exports a modpack folder as a Quadrant zip archive at the provided path.
///
/// Progress is emitted through [`HostEvent::ExportProgress`].
pub fn export_modpack_to(
    mc_folder: &Path,
    modpack: &str,
    destination: &Path,
    event_sink: &impl EventSink,
) -> Result<()> {
    validate_modpack_name(modpack)?;
    log::info!(
        "Exporting modpack \"{modpack}\" to {}",
        destination.display()
    );
    let modpack_folder = modpack_path(mc_folder, modpack);
    // Only regular files belong in the archive. Subdirectories (for example a
    // staging folder left by an interrupted install) must not abort the export.
    let mut entries = std::fs::read_dir(&modpack_folder)?
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| is_exported_file(&entry.file_name().to_string_lossy()))
        .collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.file_name());

    // Build the archive beside the destination and rename it into place, so a
    // failed export never leaves a truncated zip where the user asked for one.
    let file_name = destination
        .file_name()
        .ok_or_else(|| anyhow!("Invalid export destination"))?
        .to_string_lossy()
        .to_string();
    let partial_destination = destination.with_file_name(format!("{file_name}.part"));
    let result = write_export_archive(&entries, &partial_destination, event_sink).and_then(|()| {
        std::fs::rename(&partial_destination, destination).map_err(anyhow::Error::from)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&partial_destination);
        return result;
    }

    event_sink.publish(HostEvent::ExportProgress(Progress::DONE));
    log::info!("Modpack export complete");
    Ok(())
}

/// What an archive meant for other people leaves out: the sync link to this
/// user's cloud pack, and hidden files, which are the leftovers of an
/// interrupted atomic write (`.modConfigV2.json.<pid>.<n>.tmp`) or of the OS.
fn is_exported_file(name: &str) -> bool {
    name != SYNC_INFO && !name.starts_with('.')
}

fn write_export_archive(
    entries: &[std::fs::DirEntry],
    archive_path: &Path,
    event_sink: &impl EventSink,
) -> Result<()> {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(archive_path)?);
    let compressed: FileOptions<ExtendedFileOptions> = FileOptions::default()
        .compression_method(zip::CompressionMethod::Bzip2)
        .unix_permissions(0o755)
        .compression_level(Some(9))
        .large_file(true);
    // Jars and zips are compressed already; recompressing them costs minutes
    // on a large pack and saves nothing.
    let stored = compressed
        .clone()
        .compression_method(zip::CompressionMethod::Stored)
        .compression_level(None);
    let total_files = entries.len();

    for (index, file) in entries.iter().enumerate() {
        let file_name = file.file_name().to_string_lossy().to_string();
        let lowercase = file_name.to_ascii_lowercase();
        let options = if lowercase.ends_with(".jar") || lowercase.ends_with(".zip") {
            stored.clone()
        } else {
            compressed.clone()
        };
        zip.start_file(file_name, options)?;
        std::io::copy(&mut std::fs::File::open(file.path())?, &mut zip)?;
        // 1.0 is sent once, after the archive is finished and in place.
        event_sink.publish(HostEvent::ExportProgress(Progress::of(
            index as u64 + 1,
            total_files as u64 + 1,
        )));
    }

    zip.finish()?;
    Ok(())
}

/// How many files a pack install downloads at once. More only gets Quadrant
/// rate limited or reset by the CDNs.
const DOWNLOAD_CONCURRENCY: usize = 6;

/// Fills `staging` with every entry's file that the pack folder does not
/// already hold, and records each entry's `sha512` in `mod_config`. An entry
/// that carries one must match it, or nothing is installed. Returns where each
/// file it downloaded from a provider came from.
async fn download_missing_files(
    mod_config: &mut InstalledModpack,
    file_names: &[String],
    modpack_folder: &Path,
    staging: &Path,
    old_mod_config: Option<&InstalledModpack>,
    event_sink: &impl EventSink,
) -> Result<Vec<Provider>> {
    let mods = &mut mod_config.mods;
    let total_mods = mods.len() as u64;
    let mut downloads = Vec::new();
    for (index, (mod_, file_name)) in mods.iter_mut().zip(file_names).enumerate() {
        let final_path = modpack_folder.join(file_name);
        // A version may keep its filename while changing its download URL.
        // Reuse only a file recorded as the same download in the old manifest.
        let same_download = old_mod_config.is_some_and(|old| {
            old.mods.iter().any(|old_mod| {
                old_mod.id == mod_.id
                    && old_mod.source == mod_.source
                    && old_mod.download_url == mod_.download_url
            })
        });
        if same_download && final_path.is_file() {
            let local_hash = tokio::task::spawn_blocking(move || hash_file(&final_path))
                .await??
                .sha512;
            match &mod_.sha512 {
                Some(expected) if !expected.eq_ignore_ascii_case(&local_hash) => {}
                _ => {
                    mod_.sha512 = Some(local_hash);
                    continue;
                }
            }
        }

        let download = download_mod(mod_.clone(), staging.join(file_name));
        downloads.push(async move { download.await.map(|hash| (index, hash)) });
    }

    // Dropping the stream on the first error cancels the downloads in flight.
    let mut downloads = futures::stream::iter(downloads).buffer_unordered(DOWNLOAD_CONCURRENCY);
    let mut downloaded = 0;
    let mut providers = Vec::new();
    while let Some(result) = downloads.next().await {
        let (index, hash) = result?;
        providers.extend(mods[index].source.site());
        mods[index].sha512 = Some(hash);
        downloaded += 1;
        // install_modpack sends 1.0 once the files are moved into the pack.
        event_sink.publish(HostEvent::ModpackDownloadProgress {
            modpack: mod_config.name.clone(),
            progress: Progress::of(downloaded, total_mods + 1),
        });
    }

    Ok(providers)
}

/// Streams one entry's file to `file` and returns its SHA-512, failing with
/// [`ErrorCode::Checksum`] when the entry records a different one.
async fn download_mod(mod_: InstalledMod, file: PathBuf) -> Result<String> {
    safe_download_file_name(&mod_.download_url, &mod_.source)?;
    let sha512 = match fetch(&mod_.download_url, &file, |_| {}).await {
        Err(error) if mod_.source == ModSource::Quadrant && is_not_found(&error) => {
            return Err(error.context(ErrorCode::UploadDeleted));
        }
        fetched => fetched?.sha512,
    };
    if mod_
        .sha512
        .as_ref()
        .is_some_and(|expected| !expected.eq_ignore_ascii_case(&sha512))
    {
        return Err(anyhow::Error::from(ErrorCode::Checksum));
    }
    Ok(sha512)
}

/// A pack folder an install made, removed again unless the install finishes:
/// left behind, it would be listed as a pack and a retry would ask to replace
/// it.
struct NewPackFolder {
    path: PathBuf,
    placed: Vec<PathBuf>,
    installed: bool,
}

impl NewPackFolder {
    /// Makes the folder, or returns `None` when there already is one.
    fn create(path: &Path) -> std::io::Result<Option<Self>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::create_dir(path) {
            Ok(()) => Ok(Some(Self {
                path: path.to_path_buf(),
                placed: Vec::new(),
                installed: false,
            })),
            Err(_) if path.is_dir() => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl Drop for NewPackFolder {
    fn drop(&mut self) {
        if self.installed {
            return;
        }
        for file in &self.placed {
            let _ = std::fs::remove_file(file);
        }
        // Only an empty folder goes, so a file added meanwhile keeps it.
        let _ = std::fs::remove_dir(&self.path);
    }
}

/// The `.quadrant-install-*` folder a pack install downloads into. It is
/// removed however the install ends, including when its future is dropped.
struct StagingDir(PathBuf);

impl Drop for StagingDir {
    fn drop(&mut self) {
        // A cancelled download's last write still runs on another thread, and
        // Windows keeps the folder while its file is open.
        for _ in 0..50 {
            match std::fs::remove_dir_all(&self.0) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => return,
            }
        }
        log::warn!("Couldn't remove {}", self.0.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        mc_mod::{ModType, http::ProviderServer},
        settings::{self, MemorySettings},
    };
    use httpmock::prelude::*;
    use std::{cell::RefCell, io::Read};
    use tempfile::tempdir;

    #[derive(Default)]
    struct CollectingEvents {
        events: RefCell<Vec<HostEvent>>,
    }

    impl EventSink for CollectingEvents {
        fn publish(&self, event: HostEvent) {
            self.events.borrow_mut().push(event);
        }
    }

    fn setup_mc_folder() -> (tempfile::TempDir, PathBuf) {
        let dir = tempdir().unwrap();
        let mc_folder = dir.path().join(".minecraft");
        std::fs::create_dir_all(mc_folder.join("modpacks")).unwrap();
        (dir, mc_folder)
    }

    fn online_mod(id: &str, download_url: String) -> InstalledMod {
        InstalledMod {
            id: id.to_string(),
            source: ModSource::Online,
            download_url,
            name: id.to_string(),
            download_count: 0,
            version: String::new(),
            mod_type: ModType::Unknown,
            slug: String::new(),
            thumbnail_urls: Vec::new(),
            description: String::new(),
            license: String::new(),
            mod_icon_url: String::new(),
            sha512: None,
        }
    }

    fn renamed_to(name: &str) -> PackChange {
        PackChange {
            name: Some(name.to_string()),
            ..Default::default()
        }
    }

    fn to_version(version: &str) -> PackChange {
        PackChange {
            version: Some(version.to_string()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn create_update_register_delete_and_discover_modpacks() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();

        let listed = get_modpacks(&mc_folder, false).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "alpha");

        register_mod(
            &mc_folder,
            "alpha",
            InstalledMod::minimal(
                "mod-1".to_string(),
                ModSource::Modrinth,
                "https://example.invalid/mod.jar".to_string(),
            ),
        )
        .await
        .unwrap();

        let listed = get_modpacks(&mc_folder, false).await.unwrap();
        assert_eq!(listed[0].mods.len(), 1);
        std::fs::write(modpack_path(&mc_folder, "alpha").join("mod.jar"), "jar").unwrap();

        update_modpack(
            &mc_folder,
            None,
            "alpha",
            PackChange {
                name: Some("beta".to_string()),
                version: Some("1.21".to_string()),
                mod_loader: Some(ModLoader::NeoForge),
            },
        )
        .unwrap();
        assert_eq!(read_manifest(&mc_folder, "beta").name, "beta");

        set_modpack_sync_date(&mc_folder, 42, "beta", Some("modpack-123")).unwrap();
        let listed = get_modpacks(&mc_folder, false).await.unwrap();
        assert_eq!(listed[0].name, "beta");
        assert_eq!(listed[0].version, "1.21");
        assert_eq!(listed[0].mod_loader, ModLoader::NeoForge);
        assert_eq!(listed[0].last_synced, 42_000);
        assert_eq!(listed[0].modpack_id.as_deref(), Some("modpack-123"));

        delete_mod(&mc_folder, "beta", "mod-1").unwrap();
        let listed = get_modpacks(&mc_folder, false).await.unwrap();
        assert!(listed[0].mods.is_empty());

        delete_modpack(&mc_folder, None, "beta").unwrap();
        assert!(get_modpacks(&mc_folder, false).await.unwrap().is_empty());
    }

    /// Holds the manifest lock file the way another app sharing the game
    /// folder does, and checks that `write` waits for it.
    fn assert_waits_for_other_apps(
        mc_folder: &Path,
        write: impl FnOnce() -> Result<()> + Send + 'static,
    ) {
        let held = lock_file(&mc_folder.join("modpacks").join(".modpacks.lock")).unwrap();
        let (done, finished) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            let result = write();
            done.send(()).unwrap();
            result
        });
        assert!(
            finished
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "wrote while another app held the manifest lock"
        );
        drop(held);
        writer.join().unwrap().unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn manifest_writers_wait_for_other_apps() {
        let (_dir, mc_folder) = setup_mc_folder();
        let runtime = tokio::runtime::Handle::current();

        let folder = mc_folder.clone();
        assert_waits_for_other_apps(&mc_folder, move || {
            create_modpack(&folder, "alpha", "1.20.1", ModLoader::Fabric)
        });
        let folder = mc_folder.clone();
        assert_waits_for_other_apps(&mc_folder, move || {
            set_modpack_sync_date(&folder, 42, "alpha", Some("modpack-123"))
        });

        let folder = mc_folder.clone();
        assert_waits_for_other_apps(&mc_folder, move || {
            runtime.block_on(register_mod(
                &folder,
                "alpha",
                online_mod("mod-1", "https://example.invalid/mod.jar".to_string()),
            ))
        });
        let folder = mc_folder.clone();
        assert_waits_for_other_apps(&mc_folder, move || delete_mod(&folder, "alpha", "mod-1"));
        let folder = mc_folder.clone();
        assert_waits_for_other_apps(&mc_folder, move || {
            update_modpack(&folder, None, "alpha", to_version("1.21"))
        });
        let folder = mc_folder.clone();
        assert_waits_for_other_apps(&mc_folder, move || {
            update_modpack(&folder, None, "alpha", renamed_to("beta"))
        });

        let listed = get_modpacks(&mc_folder, false).await.unwrap();
        assert_eq!(listed[0].name, "beta");
        assert_eq!(listed[0].version, "1.21");
        assert!(listed[0].mods.is_empty());
        assert_eq!(listed[0].modpack_id.as_deref(), Some("modpack-123"));

        let folder = mc_folder.clone();
        assert_waits_for_other_apps(&mc_folder, move || delete_modpack(&folder, None, "beta"));
        assert!(get_modpacks(&mc_folder, false).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn get_modpacks_reads_legacy_sync_metadata_without_modpack_id() {
        let (_dir, mc_folder) = setup_mc_folder();
        std::fs::create_dir_all(modpack_path(&mc_folder, "legacy")).unwrap();
        std::fs::write(
            modpack_path(&mc_folder, "legacy").join("modConfig.json"),
            serde_json::to_string_pretty(&InstalledModpack {
                mod_config_version: String::new(),
                quadrant_version: String::new(),
                name: "legacy".to_string(),
                version: "1.20.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods: Vec::new(),
            })
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            modpack_path(&mc_folder, "legacy").join("quadrantSync.json"),
            r#"{"last_synced":99}"#,
        )
        .unwrap();

        let listed = get_modpacks(&mc_folder, false).await.unwrap();
        assert_eq!(listed[0].last_synced, 99_000);
        assert_eq!(listed[0].modpack_id, None);
    }

    #[tokio::test]
    async fn get_modpack_reads_only_the_named_pack() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "one", "1.20.1", ModLoader::Fabric).unwrap();
        create_modpack(&mc_folder, "two", "1.21", ModLoader::Quilt).unwrap();
        std::fs::write(
            modpack_path(&mc_folder, "two").join("modConfigV2.json"),
            "{",
        )
        .unwrap();

        let one = get_modpack(&mc_folder, "one").await.unwrap().unwrap();
        assert_eq!(one.name, "one");
        assert_eq!(one.version, "1.20.1");
        assert!(one.manifest_error.is_none());
        assert!(get_modpack(&mc_folder, "missing").await.unwrap().is_none());
        assert!(get_modpack(&mc_folder, "../one").await.is_err());
    }

    #[tokio::test]
    async fn listing_names_an_entry_without_changing_what_it_is_known_by() {
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/v2/project/listed-by-slug");
            then.status(200).json_body(serde_json::json!({
                "id": "AANobbMI", "slug": "listed-by-slug", "title": "Sodium", "project_type": "mod"
            }));
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let bare = InstalledMod::minimal(
            "listed-by-slug".to_string(),
            ModSource::Modrinth,
            "https://cdn.modrinth.com/sodium.jar".to_string(),
        );
        seed_pack(&mc_folder, vec![bare], &[]);

        let listed = get_modpack(&mc_folder, "alpha").await.unwrap().unwrap();

        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        let saved = pack.manifest().unwrap().unwrap();
        for entry in [&listed.mods[0], &saved.mods[0]] {
            assert_eq!(
                (entry.id.as_str(), entry.name.as_str()),
                ("listed-by-slug", "Sodium")
            );
        }
    }

    #[tokio::test]
    async fn listing_leaves_a_manifest_alone_when_no_entry_learned_a_name() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "bare", "1.20.1", ModLoader::Fabric).unwrap();
        let bare = InstalledMod::minimal(
            "listing-cache-test-id".to_string(),
            ModSource::Modrinth,
            "https://cdn.modrinth.com/data/x/versions/y/bare.jar".to_string(),
        );
        let manifest_path = modpack_path(&mc_folder, "bare").join("modConfigV2.json");
        let mut manifest: InstalledModpack =
            serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
        manifest.mods.push(bare.clone());
        std::fs::write(&manifest_path, serde_json::to_string(&manifest).unwrap()).unwrap();
        let before = std::fs::read(&manifest_path).unwrap();
        ENRICH_FAILURES
            .lock()
            .unwrap()
            .insert(enrich_key(&bare), std::time::Instant::now());

        let listed = get_modpack(&mc_folder, "bare").await.unwrap().unwrap();
        assert_eq!(listed.mods.len(), 1);
        assert!(listed.mods[0].name.is_empty());
        assert_eq!(std::fs::read(&manifest_path).unwrap(), before);
    }

    #[test]
    fn export_modpack_to_zip() {
        let (_dir, mc_folder) = setup_mc_folder();
        std::fs::create_dir_all(modpack_path(&mc_folder, "alpha")).unwrap();
        std::fs::write(
            modpack_path(&mc_folder, "alpha").join("modConfigV2.json"),
            "{}",
        )
        .unwrap();
        std::fs::write(modpack_path(&mc_folder, "alpha").join("sample.jar"), "jar").unwrap();

        let destination = mc_folder.join("alpha.quadrantExport.zip");
        let events = CollectingEvents::default();
        export_modpack_to(&mc_folder, "alpha", &destination, &events).unwrap();

        let file = std::fs::File::open(destination).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        assert_eq!(
            archive.by_name("modConfigV2.json").unwrap().compression(),
            zip::CompressionMethod::Bzip2
        );
        let mut file = archive.by_name("sample.jar").unwrap();
        assert_eq!(file.compression(), zip::CompressionMethod::Stored);
        let mut contents = String::new();
        file.read_to_string(&mut contents).unwrap();
        assert_eq!(contents, "jar");

        let progress: Vec<Progress> = events
            .events
            .borrow()
            .iter()
            .filter_map(|event| match event {
                HostEvent::ExportProgress(value) => Some(*value),
                _ => None,
            })
            .collect();
        assert_eq!(progress.iter().filter(|value| value.is_done()).count(), 1);
        assert_eq!(progress.last(), Some(&Progress::DONE));
    }

    #[tokio::test]
    async fn install_modpack_downloads_files_and_updates_usage() {
        let server = MockServer::start();
        let mod_jar = server.mock(|when, then| {
            when.method(GET).path("/mod.jar");
            then.status(200).body("mod-bytes");
        });

        let (_dir, mc_folder) = setup_mc_folder();
        let store = MemorySettings::default();
        let events = CollectingEvents::default();

        install_modpack(
            &mc_folder,
            InstalledModpack {
                mod_config_version: String::new(),
                quadrant_version: String::new(),
                name: "alpha".to_string(),
                version: "1.20.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods: vec![InstalledMod {
                    id: "mod-1".to_string(),
                    source: ModSource::Modrinth,
                    download_url: format!("{}/mod.jar", server.base_url()),
                    name: "Test Mod".to_string(),
                    download_count: 0,
                    version: String::new(),
                    mod_type: ModType::Unknown,
                    slug: String::new(),
                    thumbnail_urls: Vec::new(),
                    description: String::new(),
                    license: String::new(),
                    mod_icon_url: String::new(),
                    sha512: None,
                }],
            },
            &store,
            &events,
        )
        .await
        .unwrap();

        mod_jar.assert();
        assert!(modpack_path(&mc_folder, "alpha").join("mod.jar").exists());
        let installed: InstalledModpack = serde_json::from_slice(
            &std::fs::read(modpack_path(&mc_folder, "alpha").join("modConfigV2.json")).unwrap(),
        )
        .unwrap();
        // An entry shared without a hash gets the one of the bytes written.
        assert_eq!(
            installed.mods[0].sha512,
            Some(crate::mc_mod::cache::sha512_hex(b"mod-bytes"))
        );
        assert_eq!(store.get(&settings::MODRINTH_USAGE).unwrap(), 1);
        assert!(
            events
                .events
                .borrow()
                .contains(&HostEvent::ModpackDownloadProgress {
                    modpack: "alpha".to_string(),
                    progress: Progress::DONE,
                })
        );
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn an_uploaded_file_served_gzipped_installs_as_the_original_jar() {
        use std::io::Write;
        let jar = b"PK\x03\x04uploaded jar bytes".to_vec();
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&jar).unwrap();
        let gzipped = encoder.finish().unwrap();
        let server = MockServer::start();
        let _base = ApiBase::set(&server.base_url());
        let redirect = server.mock(|when, then| {
            when.method(GET).path("/quadrant/uploads/files/abc/up.jar");
            then.status(302)
                .header("location", server.url("/bucket/abc"))
                .header("cache-control", "no-store");
        });
        let bucket = server.mock(|when, then| {
            when.method(GET).path("/bucket/abc");
            then.status(200)
                .header("content-encoding", "gzip")
                .header("content-type", "application/java-archive")
                .body(gzipped);
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let store = MemorySettings::default();

        install_modpack(
            &mc_folder,
            InstalledModpack {
                mod_config_version: String::new(),
                quadrant_version: String::new(),
                name: "alpha".to_string(),
                version: "1.20.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods: vec![InstalledMod {
                    sha512: Some(crate::mc_mod::cache::sha512_hex(&jar)),
                    ..InstalledMod::minimal(
                        "abc".to_string(),
                        ModSource::Quadrant,
                        server.url("/quadrant/uploads/files/abc/up.jar"),
                    )
                }],
            },
            &store,
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        redirect.assert();
        bucket.assert();
        assert_eq!(
            std::fs::read(modpack_path(&mc_folder, "alpha").join("up.jar")).unwrap(),
            jar
        );
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn a_deleted_upload_is_reported_as_deleted() {
        let server = MockServer::start();
        let _base = ApiBase::set(&server.base_url());
        server.mock(|when, then| {
            when.method(GET)
                .path("/quadrant/uploads/files/abc/gone.jar");
            then.status(404).body("File not found");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let store = MemorySettings::default();

        let error = install_modpack(
            &mc_folder,
            InstalledModpack {
                mod_config_version: String::new(),
                quadrant_version: String::new(),
                name: "alpha".to_string(),
                version: "1.20.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods: vec![InstalledMod {
                    sha512: Some("abc".to_string()),
                    ..InstalledMod::minimal(
                        "abc".to_string(),
                        ModSource::Quadrant,
                        server.url("/quadrant/uploads/files/abc/gone.jar"),
                    )
                }],
            },
            &store,
            &CollectingEvents::default(),
        )
        .await
        .unwrap_err();

        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorUploadDeleted"
        );
    }

    #[tokio::test]
    async fn a_refused_pack_download_does_not_ask_to_sign_in() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/refused.jar");
            then.status(403);
        });
        let (_dir, mc_folder) = setup_mc_folder();

        let error = install_modpack(
            &mc_folder,
            incoming(vec![online_mod("refused", server.url("/refused.jar"))]),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap_err();

        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorDownloadRefused"
        );
    }

    #[tokio::test]
    async fn install_modpack_replaces_changed_download_with_same_file_name() {
        let server = MockServer::start();
        let download = server.mock(|when, then| {
            when.method(GET).path("/v2/mod.jar");
            then.status(200).body("new version");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        let folder = modpack_path(&mc_folder, "alpha");
        let mut pack: InstalledModpack =
            serde_json::from_slice(&std::fs::read(folder.join("modConfigV2.json")).unwrap())
                .unwrap();
        pack.mods = vec![online_mod(
            "mod",
            format!("{}/v1/mod.jar", server.base_url()),
        )];
        std::fs::write(
            folder.join("modConfigV2.json"),
            serde_json::to_vec(&pack).unwrap(),
        )
        .unwrap();
        std::fs::write(folder.join("mod.jar"), "old version").unwrap();
        pack.mods[0].download_url = format!("{}/v2/mod.jar", server.base_url());

        install_modpack(
            &mc_folder,
            pack.clone(),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        download.assert();
        assert_eq!(
            std::fs::read_to_string(folder.join("mod.jar")).unwrap(),
            "new version"
        );
        let installed: InstalledModpack =
            serde_json::from_slice(&std::fs::read(folder.join("modConfigV2.json")).unwrap())
                .unwrap();
        assert_eq!(installed.mods[0].download_url, pack.mods[0].download_url);
    }

    #[tokio::test]
    async fn install_modpack_rejects_duplicate_file_names_before_writing() {
        let (_dir, mc_folder) = setup_mc_folder();
        let result = install_modpack(
            &mc_folder,
            InstalledModpack {
                mod_config_version: "2".to_string(),
                quadrant_version: String::new(),
                name: "alpha".to_string(),
                version: "1.20.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods: vec![
                    online_mod("one", "https://example.invalid/one/mod.jar".to_string()),
                    online_mod("two", "https://example.invalid/two/mod.jar".to_string()),
                ],
            },
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Duplicate download file name")
        );
        assert!(!modpack_path(&mc_folder, "alpha").exists());
    }

    #[tokio::test]
    async fn install_modpack_rejects_names_that_alias_another_pack_or_file() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "Survival", "1.20.1", ModLoader::Fabric).unwrap();
        let manifest = modpack_path(&mc_folder, "Survival").join("modConfigV2.json");
        let original = std::fs::read(&manifest).unwrap();
        let pack = |name: &str, mods: Vec<InstalledMod>| InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: name.to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods,
        };
        let install = |pack: InstalledModpack| {
            let mc_folder = mc_folder.clone();
            async move {
                install_modpack(
                    &mc_folder,
                    pack,
                    &MemorySettings::default(),
                    &CollectingEvents::default(),
                )
                .await
            }
        };

        for name in ["Survival.", "Survival ", "NUL"] {
            assert!(install(pack(name, Vec::new())).await.is_err(), "{name:?}");
        }
        for url in [
            "https://example.invalid/NUL.jar",
            "https://example.invalid/x.jar:s",
        ] {
            let mods = vec![online_mod("one", url.to_string())];
            assert!(install(pack("Survival", mods)).await.is_err(), "{url}");
        }
        let mods = vec![
            online_mod("one", "https://example.invalid/one/Sodium.jar".to_string()),
            online_mod("two", "https://example.invalid/two/sodium.jar".to_string()),
        ];
        let error = install(pack("Survival", mods)).await.unwrap_err();
        assert!(error.to_string().contains("Duplicate download file name"));
        assert_eq!(std::fs::read(&manifest).unwrap(), original);
    }

    #[tokio::test]
    async fn a_pack_named_before_the_portable_rule_can_still_be_edited_and_synced() {
        // Each name is legal on this platform but not portable: Windows takes
        // 128 UTF-16 units that are over 255 bytes of UTF-8.
        let legacy = if cfg!(windows) {
            "é".repeat(128)
        } else {
            "a:b".to_string()
        };
        assert!(!is_portable_file_name(&legacy));
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = |version: &str| InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: legacy.clone(),
            version: version.to_string(),
            mod_loader: ModLoader::Fabric,
            mods: Vec::new(),
        };
        let store = MemorySettings::default();
        let events = CollectingEvents::default();
        assert!(
            install_modpack(&mc_folder, pack("1.20.1"), &store, &events)
                .await
                .is_err()
        );
        std::fs::create_dir_all(modpack_path(&mc_folder, &legacy)).unwrap();
        write_manifest(&mc_folder, &pack("1.20.1"));

        let same_name = PackChange {
            name: Some(legacy.clone()),
            ..to_version("1.21")
        };
        update_modpack(&mc_folder, None, &legacy, same_name).unwrap();
        assert_eq!(read_manifest(&mc_folder, &legacy).version, "1.21");
        install_modpack(&mc_folder, pack("1.21.1"), &store, &events)
            .await
            .unwrap();
        assert_eq!(read_manifest(&mc_folder, &legacy).version, "1.21.1");

        assert!(
            update_modpack(&mc_folder, None, &legacy, renamed_to(&format!("{legacy}?"))).is_err()
        );
    }

    #[tokio::test]
    async fn update_modpack_renames_a_pack_by_case_only() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();

        update_modpack(&mc_folder, None, "alpha", renamed_to("Alpha")).unwrap();

        let listed = get_modpacks(&mc_folder, false).await.unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|pack| pack.name.as_str())
                .collect::<Vec<_>>(),
            ["Alpha"]
        );
        assert!(update_modpack(&mc_folder, None, "Alpha", renamed_to("Alpha.")).is_err());
    }

    fn read_manifest(mc_folder: &Path, name: &str) -> InstalledModpack {
        serde_json::from_slice(
            &std::fs::read(modpack_path(mc_folder, name).join("modConfigV2.json")).unwrap(),
        )
        .unwrap()
    }

    /// Writes a manifest as another app sharing the game folder would.
    fn write_manifest(mc_folder: &Path, manifest: &InstalledModpack) {
        std::fs::write(
            modpack_path(mc_folder, &manifest.name).join("modConfigV2.json"),
            serde_json::to_string_pretty(manifest).unwrap(),
        )
        .unwrap();
    }

    fn seed_pack(mc_folder: &Path, mods: Vec<InstalledMod>, files: &[(&str, &str)]) -> String {
        let folder = modpack_path(mc_folder, "alpha");
        std::fs::create_dir_all(&folder).unwrap();
        let manifest = serde_json::to_string_pretty(&InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: "alpha".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods,
        })
        .unwrap();
        std::fs::write(folder.join("modConfigV2.json"), &manifest).unwrap();
        for (name, contents) in files {
            std::fs::write(folder.join(name), contents).unwrap();
        }
        manifest
    }

    fn incoming(mods: Vec<InstalledMod>) -> InstalledModpack {
        InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: "alpha".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods,
        }
    }

    fn hashed(mod_: InstalledMod, contents: &[u8]) -> InstalledMod {
        InstalledMod {
            sha512: Some(crate::mc_mod::cache::sha512_hex(contents)),
            ..mod_
        }
    }

    fn entry_ids(mc_folder: &Path) -> Vec<String> {
        read_manifest(mc_folder, "alpha")
            .mods
            .into_iter()
            .map(|mod_| mod_.id)
            .collect()
    }

    #[tokio::test]
    async fn manifest_edits_keep_what_another_app_wrote() {
        let (_dir, mc_folder) = setup_mc_folder();
        let entry = |id: &str| online_mod(id, format!("https://example.com/{id}.jar"));
        seed_pack(&mc_folder, vec![entry("old")], &[]);

        write_manifest(
            &mc_folder,
            &InstalledModpack {
                version: "1.20.4".to_string(),
                mod_loader: ModLoader::Quilt,
                ..incoming(vec![entry("old"), entry("first")])
            },
        );
        delete_mod(&mc_folder, "alpha", "old").unwrap();
        register_mod(&mc_folder, "alpha", entry("second"))
            .await
            .unwrap();
        assert_eq!(entry_ids(&mc_folder), ["first", "second"]);
        let manifest = read_manifest(&mc_folder, "alpha");
        assert_eq!(manifest.version, "1.20.4");
        assert_eq!(manifest.mod_loader, ModLoader::Quilt);

        write_manifest(
            &mc_folder,
            &incoming(vec![entry("first"), entry("second"), entry("third")]),
        );
        update_modpack(&mc_folder, None, "alpha", to_version("1.21")).unwrap();
        assert_eq!(entry_ids(&mc_folder), ["first", "second", "third"]);
        assert_eq!(read_manifest(&mc_folder, "alpha").version, "1.21");
        // Registering what another writer already added is still refused.
        let duplicate = register_mod(&mc_folder, "alpha", entry("third")).await;
        assert!(duplicate.is_err());

        // The lock file beside the packs is neither a pack nor a stray file.
        let listed = get_modpacks(&mc_folder, false).await.unwrap();
        assert!(mc_folder.join("modpacks/.modpacks.lock").is_file());
        assert_eq!(listed.len(), 1);
        assert!(!listed[0].unknown_mods);
    }

    #[tokio::test]
    async fn only_a_jar_the_manifest_does_not_name_is_an_unknown_mod() {
        for (files, unknown) in [
            (&[("first.jar", "jar")][..], false),
            (&[("first.jar", "jar"), ("notes.txt", "note")][..], false),
            (&[("first.jar", "jar"), ("loose.jar", "jar")][..], true),
            // A listed jar that is gone makes room for nothing.
            (&[("notes.txt", "note")][..], false),
            (&[("loose.jar", "jar")][..], true),
            (&[("first.jar", "jar"), ("LOOSE.JAR", "jar")][..], true),
        ] {
            let (_dir, mc_folder) = setup_mc_folder();
            seed_pack(
                &mc_folder,
                vec![online_mod(
                    "first",
                    "https://example.com/first.jar".to_string(),
                )],
                files,
            );
            let pack = get_modpack(&mc_folder, "alpha").await.unwrap().unwrap();
            assert_eq!(pack.unknown_mods, unknown, "{files:?}");
        }
    }

    #[tokio::test]
    async fn a_folder_named_like_a_jar_is_no_unknown_mod() {
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, Vec::new(), &[]);
        std::fs::create_dir(modpack_path(&mc_folder, "alpha").join("folder.jar")).unwrap();

        let pack = get_modpack(&mc_folder, "alpha").await.unwrap().unwrap();

        assert!(!pack.unknown_mods);
    }

    #[test]
    fn concurrent_manifest_edits_lose_no_entry() {
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, Vec::new(), &[]);
        std::thread::scope(|scope| {
            for worker in 0..4 {
                let mc_folder = &mc_folder;
                scope.spawn(move || {
                    for index in 0..10 {
                        let id = format!("mod-{worker}-{index}");
                        let url = format!("https://example.com/{id}.jar");
                        futures::executor::block_on(register_mod(
                            mc_folder,
                            "alpha",
                            online_mod(&id, url),
                        ))
                        .unwrap();
                    }
                });
            }
        });
        assert_eq!(entry_ids(&mc_folder).len(), 40);
    }

    #[tokio::test]
    async fn a_file_that_fails_its_hash_leaves_the_existing_pack_untouched() {
        let server = MockServer::start();
        let tampered = server.mock(|when, then| {
            when.method(GET).path("/new.jar");
            then.status(200).body("tampered bytes");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let old = online_mod("old", "https://example.invalid/old.jar".to_string());
        let manifest = seed_pack(&mc_folder, vec![old.clone()], &[("old.jar", "old")]);
        let new = online_mod("new", format!("{}/new.jar", server.base_url()));

        let error = install_modpack(
            &mc_folder,
            incoming(vec![hashed(new, b"expected bytes")]),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap_err();

        tampered.assert();
        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorChecksum"
        );
        let folder = modpack_path(&mc_folder, "alpha");
        assert_eq!(
            std::fs::read_to_string(folder.join("modConfigV2.json")).unwrap(),
            manifest
        );
        assert!(folder.join("old.jar").exists());
        assert!(!folder.join("new.jar").exists());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
    }

    #[tokio::test]
    async fn install_modpack_verifies_hashes_and_records_reused_files() {
        let server = MockServer::start();
        let fresh = server.mock(|when, then| {
            when.method(GET).path("/fresh.jar");
            then.status(200).body("fresh bytes");
        });
        let replaced = server.mock(|when, then| {
            when.method(GET).path("/kept.jar");
            then.status(200).body("kept bytes");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let reused = online_mod("reused", format!("{}/reused.jar", server.base_url()));
        let kept = online_mod("kept", format!("{}/kept.jar", server.base_url()));
        seed_pack(
            &mc_folder,
            vec![reused.clone(), kept.clone()],
            &[
                ("reused.jar", "reused bytes"),
                ("kept.jar", "locally changed"),
            ],
        );
        let fresh_mod = online_mod("fresh", format!("{}/fresh.jar", server.base_url()));

        install_modpack(
            &mc_folder,
            incoming(vec![
                reused,
                hashed(kept, b"kept bytes"),
                hashed(fresh_mod, b"fresh bytes"),
            ]),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        fresh.assert();
        // The file on disk no longer matches the hash the pack names.
        replaced.assert();
        let installed = read_manifest(&mc_folder, "alpha");
        let hashes: Vec<_> = installed
            .mods
            .iter()
            .map(|mod_| mod_.sha512.clone().unwrap())
            .collect();
        assert_eq!(
            hashes,
            [b"reused bytes".as_slice(), b"kept bytes", b"fresh bytes"]
                .map(crate::mc_mod::cache::sha512_hex)
        );
        assert_eq!(
            std::fs::read(modpack_path(&mc_folder, "alpha").join("kept.jar")).unwrap(),
            b"kept bytes"
        );
    }

    #[tokio::test]
    async fn install_modpack_removes_obsolete_files_named_under_an_older_url_policy() {
        let (_dir, mc_folder) = setup_mc_folder();
        let legacy = online_mod("legacy", "http://example.invalid/legacy.jar".to_string());
        seed_pack(&mc_folder, vec![legacy], &[("legacy.jar", "legacy")]);

        install_modpack(
            &mc_folder,
            incoming(Vec::new()),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        assert!(
            !modpack_path(&mc_folder, "alpha")
                .join("legacy.jar")
                .exists()
        );
        assert!(read_manifest(&mc_folder, "alpha").mods.is_empty());
    }

    #[tokio::test]
    async fn register_mod_records_the_hash_of_the_file_in_the_pack() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        std::fs::write(modpack_path(&mc_folder, "alpha").join("found.jar"), "found").unwrap();
        let identified = |id: &str, file: &str| InstalledMod {
            sha512: Some("sent along".to_string()),
            ..online_mod(id, format!("https://example.invalid/{file}"))
        };

        for (id, file) in [("found", "found.jar"), ("renamed", "gone.jar")] {
            register_mod(&mc_folder, "alpha", identified(id, file))
                .await
                .unwrap();
        }

        let mods = read_manifest(&mc_folder, "alpha").mods;
        assert_eq!(
            mods[0].sha512,
            Some(crate::mc_mod::cache::sha512_hex(b"found"))
        );
        assert_eq!(mods[1].sha512.as_deref(), Some("sent along"));
    }

    #[tokio::test]
    async fn register_mod_refuses_a_mod_the_pack_has_under_its_slug() {
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/v2/project/registered-slug");
            then.status(200).json_body(serde_json::json!({
                "id": "AANobbMI", "slug": "registered-slug", "title": "Sodium", "project_type": "mod"
            }));
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let by_slug = InstalledMod::minimal(
            "registered-slug".to_string(),
            ModSource::Modrinth,
            "https://cdn.modrinth.com/sodium.jar".to_string(),
        );
        seed_pack(&mc_folder, vec![by_slug.clone()], &[]);

        let error = register_mod(&mc_folder, "alpha", by_slug)
            .await
            .unwrap_err();

        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorModAlreadyRegistered"
        );
        assert_eq!(read_manifest(&mc_folder, "alpha").mods.len(), 1);
    }

    #[tokio::test]
    async fn backfill_records_missing_hashes_once_and_leaves_the_rest_alone() {
        let (_dir, mc_folder) = setup_mc_folder();
        let present = online_mod("present", "https://example.invalid/present.jar".to_string());
        let missing = online_mod("missing", "https://example.invalid/missing.jar".to_string());
        let known = InstalledMod {
            sha512: Some("already recorded".to_string()),
            ..online_mod("known", "https://example.invalid/known.jar".to_string())
        };
        seed_pack(
            &mc_folder,
            vec![present, missing, known],
            &[("present.jar", "present"), ("known.jar", "known")],
        );
        let broken = modpack_path(&mc_folder, "broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("modConfigV2.json"), "{not json").unwrap();
        std::fs::write(broken.join("mod.jar"), "jar").unwrap();
        std::fs::write(mc_folder.join("modpacks").join(".DS_Store"), "").unwrap();

        assert_eq!(backfill_mod_hashes(&mc_folder).await.unwrap(), 1);

        let mods = read_manifest(&mc_folder, "alpha").mods;
        assert_eq!(
            mods[0].sha512,
            Some(crate::mc_mod::cache::sha512_hex(b"present"))
        );
        assert_eq!(mods[1].sha512, None);
        assert_eq!(mods[2].sha512.as_deref(), Some("already recorded"));
        assert_eq!(
            std::fs::read_to_string(broken.join("modConfigV2.json")).unwrap(),
            "{not json"
        );

        let manifest = modpack_path(&mc_folder, "alpha").join("modConfigV2.json");
        let after_first = std::fs::read(&manifest).unwrap();
        let modified = std::fs::metadata(&manifest).unwrap().modified().unwrap();
        assert_eq!(backfill_mod_hashes(&mc_folder).await.unwrap(), 0);
        assert_eq!(std::fs::read(&manifest).unwrap(), after_first);
        assert_eq!(
            std::fs::metadata(&manifest).unwrap().modified().unwrap(),
            modified
        );
    }

    #[tokio::test]
    async fn backfill_without_a_modpacks_folder_does_nothing() {
        let dir = tempdir().unwrap();
        assert_eq!(backfill_mod_hashes(dir.path()).await.unwrap(), 0);
    }

    #[test]
    fn review_flags_only_new_or_changed_online_and_unhashed_entries() {
        let provider = |id: &str, url: &str| InstalledMod {
            sha512: Some("hash".to_string()),
            ..InstalledMod::minimal(id.to_string(), ModSource::Modrinth, url.to_string())
        };
        let unhashed = |id: &str, url: &str| InstalledMod {
            sha512: None,
            ..provider(id, url)
        };
        let online = |id: &str, url: &str| InstalledMod {
            sha512: Some("hash".to_string()),
            ..online_mod(id, url.to_string())
        };
        let current = vec![
            unhashed("kept", "https://cdn.modrinth.com/kept.jar"),
            online("link", "https://example.com/link-1.jar"),
            provider("bumped", "https://cdn.modrinth.com/bumped-1.jar"),
        ];

        let names =
            |mods: &[InstalledMod]| mods.iter().map(|mod_| mod_.id.clone()).collect::<Vec<_>>();
        // Unchanged entries need no review, even without a hash.
        let review = review_incoming_mods(&current, &current, &Default::default());
        assert!(review.online.is_empty() && review.unverified.is_empty());

        let incoming = vec![
            unhashed("kept", "https://cdn.modrinth.com/kept.jar"),
            online("link", "https://example.com/link-2.jar"),
            unhashed("bumped", "https://cdn.modrinth.com/bumped-2.jar"),
            provider("added", "https://cdn.modrinth.com/added.jar"),
            online_mod("new-link", "https://example.com/new.jar".to_string()),
        ];
        let review = review_incoming_mods(&current, &incoming, &Default::default());
        assert_eq!(names(&review.online), ["link", "new-link"]);
        assert_eq!(names(&review.unverified), ["bumped", "new-link"]);

        // A whole shared pack is reviewed against nothing.
        let review = review_incoming_mods(&[], &current, &Default::default());
        assert_eq!(names(&review.online), ["link"]);
        assert_eq!(names(&review.unverified), ["kept"]);
    }

    #[test]
    fn review_names_uploaded_files_unless_this_account_uploaded_them() {
        let uploaded = |sha512: &str| InstalledMod {
            sha512: Some(sha512.to_string()),
            ..InstalledMod::minimal(
                sha512.to_string(),
                ModSource::Quadrant,
                format!("https://api.example.test/files/{sha512}/mod.jar"),
            )
        };
        let disguised = InstalledMod {
            sha512: Some("theirs".to_string()),
            ..uploaded("mine")
        };
        let incoming = vec![uploaded("mine"), uploaded("theirs")];
        let ids = |review: IncomingModsReview| {
            review
                .uploaded_by_others
                .into_iter()
                .map(|mod_| mod_.id)
                .collect::<Vec<_>>()
        };

        let own = std::collections::HashSet::from(["mine".to_string()]);
        assert_eq!(ids(review_incoming_mods(&[], &incoming, &own)), ["theirs"]);
        // Someone else's file under the id of one of this account's uploads.
        assert_eq!(ids(review_incoming_mods(&[], &[disguised], &own)), ["mine"]);
        // Signed out, or the account's uploads could not be read.
        assert_eq!(
            ids(review_incoming_mods(&[], &incoming, &Default::default())),
            ["mine", "theirs"]
        );
    }

    /// Points the client at `base` until dropped, holding the lock every test
    /// that reads the API base takes.
    struct ApiBase(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

    impl ApiBase {
        fn set(base: &str) -> Self {
            let guard = crate::account::ACCOUNT_ENV_TEST_MUTEX
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::account::set_backend_base_url_override(Some(base)).unwrap();
            Self(guard)
        }
    }

    impl Drop for ApiBase {
        fn drop(&mut self) {
            crate::account::set_backend_base_url_override(None).unwrap();
        }
    }

    fn upload_file_name(base: &str, url: &str) -> Option<String> {
        let _base = ApiBase::set(base);
        safe_download_file_name(url, &ModSource::Quadrant).ok()
    }

    #[test]
    fn uploaded_entries_download_only_from_the_api_files_route() {
        let https = "https://api.example.test/api/v3";
        assert_eq!(
            upload_file_name(
                https,
                "https://api.example.test/api/v3/quadrant/uploads/files/abc/My%20Mod%20%C3%A7.jar"
            )
            .as_deref(),
            Some("My Mod ç.jar")
        );
        for refused in [
            "https://files.evil.example/api/v3/quadrant/uploads/files/abc/mod.jar",
            "https://cdn.modrinth.com/api/v3/quadrant/uploads/files/abc/mod.jar",
            "https://api.example.test:8443/api/v3/quadrant/uploads/files/abc/mod.jar",
            "http://api.example.test/api/v3/quadrant/uploads/files/abc/mod.jar",
            "https://api.example.test/quadrant/uploads/files/abc/mod.jar",
            "https://api.example.test/api/v3/quadrant/uploads/files-evil/abc/mod.jar",
            "https://api.example.test/api/v3/quadrant/uploads/files/../../../other/mod.jar",
            "https://api.example.test/api/v3/sync/abc/mod.jar",
        ] {
            assert_eq!(upload_file_name(https, refused), None, "{refused}");
        }

        for (base, other_host) in [
            ("http://localhost:4100", "127.0.0.1"),
            ("http://127.0.0.1:4100/api/v3/", "localhost"),
        ] {
            let host = reqwest::Url::parse(base)
                .unwrap()
                .host_str()
                .unwrap()
                .to_string();
            let files = format!("{}/quadrant/uploads/files", base.trim_end_matches('/'));
            assert_eq!(
                upload_file_name(base, &format!("{files}/abc/mod.jar")).as_deref(),
                Some("mod.jar"),
                "{base}"
            );
            for refused in [
                files.replace(":4100", ":4101"),
                files.replace("http:", "https:"),
                files.replace("/quadrant/uploads/files", "/elsewhere"),
                files.replace(&host, other_host),
            ] {
                assert_eq!(
                    upload_file_name(base, &format!("{refused}/abc/mod.jar")),
                    None,
                    "{refused}"
                );
            }
        }
    }

    #[test]
    fn provider_entries_download_only_from_their_cdn() {
        let trusted = [
            (ModSource::Modrinth, "cdn.modrinth.com"),
            (ModSource::CurseForge, "edge.forgecdn.net"),
            (ModSource::CurseForge, "mediafilez.forgecdn.net"),
            (ModSource::Online, "example.com"),
        ];
        let url = |host: &str| reqwest::Url::parse(&format!("https://{host}/mod.jar")).unwrap();
        for (source, host) in trusted {
            assert!(
                is_trusted_download_url(&source, &url(host)),
                "{source:?} {host}"
            );
        }
        let untrusted = [
            (ModSource::Modrinth, "evil.example"),
            (ModSource::Modrinth, "cdn.modrinth.com.evil.example"),
            (ModSource::Modrinth, "edge.forgecdn.net"),
            (ModSource::CurseForge, "evil.forgecdn.net"),
            (ModSource::CurseForge, "cdn.modrinth.com"),
        ];
        for (source, host) in untrusted {
            assert!(
                !is_trusted_download_url(&source, &url(host)),
                "{source:?} {host}"
            );
        }
        assert!(
            safe_download_file_name("https://evil.example/sodium.jar", &ModSource::Modrinth)
                .is_err()
        );
        assert!(
            safe_download_file_name("https://evil.example/sodium.jar", &ModSource::Online).is_ok()
        );
    }

    #[test]
    fn create_modpack_keeps_the_manifest_of_an_existing_pack() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        let manifest = modpack_path(&mc_folder, "alpha").join("modConfigV2.json");
        let original = std::fs::read(&manifest).unwrap();

        assert!(create_modpack(&mc_folder, "alpha", "1.21", ModLoader::Forge).is_err());
        assert_eq!(std::fs::read(&manifest).unwrap(), original);
    }

    #[test]
    fn update_modpack_rejects_existing_destination_before_changing_manifest() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        let original_path = modpack_path(&mc_folder, "alpha");
        let original = std::fs::read(original_path.join("modConfigV2.json")).unwrap();
        // Even an empty destination belongs to the user.
        std::fs::create_dir(modpack_path(&mc_folder, "beta")).unwrap();

        let change = PackChange {
            name: Some("beta".to_string()),
            ..to_version("1.21")
        };
        assert!(update_modpack(&mc_folder, None, "alpha", change).is_err());
        assert_eq!(
            std::fs::read(original_path.join("modConfigV2.json")).unwrap(),
            original
        );
        assert_eq!(
            std::fs::read_dir(modpack_path(&mc_folder, "beta"))
                .unwrap()
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn install_modpack_rejects_traversal_names_and_file_names() {
        let server = MockServer::start();
        let (_dir, mc_folder) = setup_mc_folder();
        let store = MemorySettings::default();
        let events = CollectingEvents::default();

        let unsafe_pack = InstalledModpack {
            mod_config_version: String::new(),
            quadrant_version: String::new(),
            name: "../escape".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: Vec::new(),
        };
        assert!(
            install_modpack(&mc_folder, unsafe_pack, &store, &events)
                .await
                .is_err()
        );
        assert!(!mc_folder.join("escape").exists());

        let unsafe_file = InstalledModpack {
            mod_config_version: String::new(),
            quadrant_version: String::new(),
            name: "alpha".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: vec![online_mod(
                "unsafe",
                format!("{}/..%2Fescape.jar", server.base_url()),
            )],
        };
        assert!(
            install_modpack(&mc_folder, unsafe_file, &store, &events)
                .await
                .is_err()
        );
        assert!(!mc_folder.join("escape.jar").exists());
    }

    #[tokio::test]
    async fn failed_install_preserves_existing_pack_and_metadata() {
        let server = MockServer::start();
        let failed_download = server.mock(|when, then| {
            when.method(GET).path("/new.jar");
            then.status(500).body("failed");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let pack_folder = modpack_path(&mc_folder, "alpha");
        std::fs::create_dir_all(&pack_folder).unwrap();
        let old_pack = InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: "old".to_string(),
            name: "alpha".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: vec![online_mod(
                "old",
                "https://example.invalid/old.jar".to_string(),
            )],
        };
        let old_manifest = serde_json::to_string_pretty(&old_pack).unwrap();
        std::fs::write(pack_folder.join("modConfigV2.json"), &old_manifest).unwrap();
        std::fs::write(pack_folder.join("old.jar"), "old").unwrap();
        std::fs::write(pack_folder.join("quadrantSync.json"), "sync").unwrap();
        std::fs::write(pack_folder.join("notes.txt"), "user file").unwrap();

        let new_pack = InstalledModpack {
            mods: vec![online_mod("new", format!("{}/new.jar", server.base_url()))],
            quadrant_version: String::new(),
            ..old_pack
        };
        assert!(
            install_modpack(
                &mc_folder,
                new_pack,
                &MemorySettings::default(),
                &CollectingEvents::default(),
            )
            .await
            .is_err()
        );

        failed_download.assert_calls(3);
        assert_eq!(
            std::fs::read_to_string(pack_folder.join("modConfigV2.json")).unwrap(),
            old_manifest
        );
        assert!(pack_folder.join("old.jar").exists());
        assert!(pack_folder.join("quadrantSync.json").exists());
        assert!(pack_folder.join("notes.txt").exists());
        assert!(!pack_folder.join("new.jar").exists());
        assert!(!has_staging_folder(&pack_folder));
    }

    fn has_staging_folder(pack_folder: &Path) -> bool {
        std::fs::read_dir(pack_folder).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".quadrant-install-")
        })
    }

    #[test]
    fn a_staging_folder_goes_once_a_cancelled_download_lets_go_of_its_file() {
        let dir = tempdir().unwrap();
        let staging = dir.path().join(".quadrant-install-1");
        std::fs::create_dir(&staging).unwrap();
        // Opened without sharing deletion, which std's own files allow.
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
        let file = options.open(staging.join("partial.jar")).unwrap();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            drop(file);
        });

        drop(StagingDir(staging.clone()));

        assert!(!staging.exists());
        writer.join().unwrap();
    }

    #[tokio::test]
    async fn a_failed_first_install_leaves_only_files_it_did_not_bring() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/good.jar");
            then.status(200).body("good");
        });
        let mut missing = server.mock(|when, then| {
            when.method(GET).path("/missing.jar");
            then.status(404);
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let pack_folder = modpack_path(&mc_folder, "alpha");
        let pack = incoming(
            ["good", "missing"]
                .map(|id| online_mod(id, server.url(format!("/{id}.jar"))))
                .to_vec(),
        );
        let store = MemorySettings::default();
        let events = CollectingEvents::default();

        assert!(
            install_modpack(&mc_folder, pack.clone(), &store, &events)
                .await
                .is_err()
        );
        assert!(!pack_folder.exists());
        assert!(get_modpacks(&mc_folder, false).await.unwrap().is_empty());

        // The folder was there before this attempt, even with no manifest.
        std::fs::create_dir(&pack_folder).unwrap();
        assert!(
            install_modpack(&mc_folder, pack.clone(), &store, &events)
                .await
                .is_err()
        );
        assert!(pack_folder.exists());
        std::fs::remove_dir(&pack_folder).unwrap();

        missing.delete();
        server.mock(|when, then| {
            when.method(GET).path("/missing.jar");
            then.status(200).body("found");
        });
        install_modpack(&mc_folder, pack, &store, &events)
            .await
            .unwrap();
        assert!(pack_folder.join("good.jar").exists());
        assert!(pack_folder.join("missing.jar").exists());
    }

    #[test]
    fn an_unfinished_new_pack_folder_removes_what_it_placed_and_nothing_else() {
        let (_dir, mc_folder) = setup_mc_folder();
        let folder = modpack_path(&mc_folder, "alpha");
        let mut new_folder = NewPackFolder::create(&folder).unwrap().unwrap();
        assert!(NewPackFolder::create(&folder).unwrap().is_none());
        std::fs::write(folder.join("placed.jar"), "jar").unwrap();
        new_folder.placed.push(folder.join("placed.jar"));
        std::fs::write(folder.join("notes.txt"), "user file").unwrap();
        drop(new_folder);

        assert!(!folder.join("placed.jar").exists());
        assert!(folder.join("notes.txt").exists());
    }

    #[test]
    fn a_sync_time_goes_to_the_named_pack_or_the_one_with_its_cloud_link() {
        let (_dir, mc_folder) = setup_mc_folder();
        for name in ["alpha", "beta"] {
            create_modpack(&mc_folder, name, "1.21", ModLoader::Fabric).unwrap();
        }
        set_modpack_sync_date(&mc_folder, 42, "alpha", Some("cloud-1")).unwrap();
        update_modpack(&mc_folder, None, "alpha", renamed_to("renamed")).unwrap();
        let time_of = |name: &str| {
            let pack = PackDir::open(&mc_folder, name).unwrap();
            pack.sync_info().map(|info| info.last_synced)
        };

        set_modpack_sync_date(&mc_folder, 43, "alpha", Some("cloud-1")).unwrap();
        assert_eq!(time_of("renamed"), Some(43));

        assert!(set_modpack_sync_date(&mc_folder, 44, "alpha", Some("cloud-2")).is_err());
        assert!(set_modpack_sync_date(&mc_folder, 44, "alpha", None).is_err());
        assert_eq!(time_of("renamed"), Some(43));
        assert_eq!(time_of("beta"), None);

        set_modpack_sync_date(&mc_folder, 45, "beta", Some("cloud-1")).unwrap();
        assert_eq!(time_of("renamed"), Some(43));
        assert_eq!(time_of("beta"), Some(45));
    }

    #[tokio::test]
    async fn replacing_a_synced_pack_drops_its_cloud_link() {
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, Vec::new(), &[]);
        set_modpack_sync_date(&mc_folder, 42, "alpha", Some("cloud-1")).unwrap();
        let linked_to = async || {
            let pack = get_modpack(&mc_folder, "alpha").await.unwrap().unwrap();
            (pack.modpack_id, pack.last_synced)
        };
        assert_eq!(linked_to().await, (Some("cloud-1".to_string()), 42_000));

        install_modpack(
            &mc_folder,
            incoming(Vec::new()),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();
        assert_eq!(linked_to().await, (None, 0));

        // What every install of a cloud pack does next.
        set_modpack_sync_date(&mc_folder, 43, "alpha", Some("cloud-1")).unwrap();
        assert_eq!(linked_to().await, (Some("cloud-1".to_string()), 43_000));
    }

    #[tokio::test]
    async fn dropped_install_removes_its_staging_folder() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/slow.jar");
            then.status(200)
                .delay(std::time::Duration::from_secs(10))
                .body("slow");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: "alpha".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: vec![online_mod(
                "slow",
                format!("{}/slow.jar", server.base_url()),
            )],
        };
        let store = MemorySettings::default();
        let events = CollectingEvents::default();
        let install = install_modpack(&mc_folder, pack, &store, &events);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(300), install)
                .await
                .is_err()
        );

        assert!(!modpack_path(&mc_folder, "alpha").exists());
    }

    #[tokio::test]
    async fn files_that_never_reach_the_modpack_do_not_count_as_usage() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/mod.jar");
            then.status(200).body("jar");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, Vec::new(), &[]);
        // Nothing can be moved over a folder that isn't empty.
        let in_the_way = modpack_path(&mc_folder, "alpha").join("mod.jar/kept");
        std::fs::create_dir_all(in_the_way).unwrap();
        let mod_ = InstalledMod {
            name: "Mod".to_string(),
            source: ModSource::Modrinth,
            ..online_mod("mod", server.url("/mod.jar"))
        };
        let store = MemorySettings::default();

        let installed = install_modpack(
            &mc_folder,
            incoming(vec![mod_]),
            &store,
            &CollectingEvents::default(),
        )
        .await;

        installed.unwrap_err();
        assert_eq!(store.get(&settings::MODRINTH_USAGE).unwrap(), 0);
    }

    #[tokio::test]
    async fn install_modpack_counts_provider_usage_once_per_install() {
        let server = MockServer::start();
        let jars = server.mock(|when, then| {
            when.method(GET).path_includes("/many-");
            then.status(200).body("jar");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let store = MemorySettings::default();
        store.set(&settings::MODRINTH_USAGE, 5).unwrap();
        let events = CollectingEvents::default();
        let mods = (0..(DOWNLOAD_CONCURRENCY * 2 + 1))
            .map(|index| {
                InstalledMod::minimal(
                    format!("mod-{index}"),
                    ModSource::Modrinth,
                    format!("{}/many-{index}.jar", server.base_url()),
                )
            })
            .map(|mod_| InstalledMod {
                name: mod_.id.clone(),
                ..mod_
            })
            .collect::<Vec<_>>();
        let total = mods.len();
        install_modpack(
            &mc_folder,
            InstalledModpack {
                mod_config_version: "2".to_string(),
                quadrant_version: String::new(),
                name: "many".to_string(),
                version: "1.20.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods,
            },
            &store,
            &events,
        )
        .await
        .unwrap();

        jars.assert_calls(total);
        assert_eq!(
            store.get(&settings::MODRINTH_USAGE).unwrap(),
            5 + total as i64
        );
        let progress: Vec<Progress> = events
            .events
            .borrow()
            .iter()
            .filter_map(|event| match event {
                HostEvent::ModpackDownloadProgress { modpack, progress } => {
                    assert_eq!(modpack, "many");
                    Some(*progress)
                }
                _ => None,
            })
            .collect();
        assert_eq!(progress.len(), total + 1);
        assert!(progress.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(progress.iter().filter(|value| value.is_done()).count(), 1);
        assert!(!has_staging_folder(&modpack_path(&mc_folder, "many")));
    }

    /// A pack of two files, the second of which turns out to be gone after
    /// `delay`.
    fn half_served_pack(server: &MockServer, delay: std::time::Duration) -> InstalledModpack {
        server.mock(|when, then| {
            when.method(GET).path("/here.jar");
            then.status(200).body("jar");
        });
        server.mock(|when, then| {
            when.method(GET).path("/gone.jar");
            then.status(404).delay(delay);
        });
        InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: "alpha".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: ["here", "gone"]
                .map(|id| online_mod(id, server.url(format!("/{id}.jar"))))
                .to_vec(),
        }
    }

    fn one_file_and_no_more() -> [HostEvent; 2] {
        let modpack = || "alpha".to_string();
        [
            HostEvent::ModpackDownloadProgress {
                modpack: modpack(),
                progress: Progress::of(1, 3),
            },
            HostEvent::ModpackDownloadFailed { modpack: modpack() },
        ]
    }

    #[tokio::test]
    async fn an_install_that_fails_halfway_says_that_no_more_progress_comes() {
        let server = MockServer::start();
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = half_served_pack(&server, std::time::Duration::from_millis(300));
        let events = CollectingEvents::default();

        install_modpack(&mc_folder, pack, &MemorySettings::default(), &events)
            .await
            .unwrap_err();

        assert_eq!(*events.events.borrow(), one_file_and_no_more());
    }

    #[tokio::test]
    async fn an_install_given_up_halfway_says_that_no_more_progress_comes() {
        let server = MockServer::start();
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = half_served_pack(&server, std::time::Duration::from_secs(60));
        let events = CollectingEvents::default();
        let settings = MemorySettings::default();
        let first_progress = async {
            while events.events.borrow().is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };

        tokio::select! {
            installed = install_modpack(&mc_folder, pack, &settings, &events) => {
                panic!("nothing gave it up: {installed:?}")
            }
            () = first_progress => {}
        }

        assert_eq!(*events.events.borrow(), one_file_and_no_more());
    }

    async fn install_cloud_copy(
        mc_folder: &Path,
        version: &str,
        events: &impl EventSink,
    ) -> Result<LocalModpack> {
        let pack = InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: "pack".to_string(),
            version: version.to_string(),
            mod_loader: ModLoader::Fabric,
            mods: Vec::new(),
        };
        let link = CloudLink {
            modpack_id: "cloud".to_string(),
            synced_at: chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
        };
        install_synced_modpack(mc_folder, pack, &link, &MemorySettings::default(), events).await?;
        Ok(get_modpack(mc_folder, "pack").await?.unwrap())
    }

    #[tokio::test]
    async fn a_cloud_pack_is_linked_as_it_is_installed() {
        let (_dir, mc_folder) = setup_mc_folder();
        let installed = install_cloud_copy(&mc_folder, "1.21.1", &CollectingEvents::default())
            .await
            .unwrap();
        assert_eq!(installed.modpack_id.as_deref(), Some("cloud"));
        assert_eq!(installed.last_synced, 1_700_000_000_000);
    }

    /// Puts a folder where the link goes once the pack's files are in place.
    struct BlocksTheLink(PathBuf);

    impl EventSink for BlocksTheLink {
        fn publish(&self, event: HostEvent) {
            if let HostEvent::ModpackDownloadProgress { progress, .. } = event
                && progress.is_done()
            {
                std::fs::create_dir(self.0.join(SYNC_INFO)).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn a_cloud_pack_that_cant_be_linked_is_an_unsynced_one() {
        let (_dir, mc_folder) = setup_mc_folder();
        install_cloud_copy(&mc_folder, "1.20.1", &CollectingEvents::default())
            .await
            .unwrap();

        let blocked = BlocksTheLink(modpack_path(&mc_folder, "pack"));
        let error = install_cloud_copy(&mc_folder, "1.21.1", &blocked)
            .await
            .unwrap_err();
        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorCloudLinkNotSaved"
        );
        let installed = get_modpack(&mc_folder, "pack").await.unwrap().unwrap();
        assert_eq!(installed.version, "1.21.1");
        assert_eq!((installed.modpack_id, installed.last_synced), (None, 0));
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn apply_modpack_creates_symlink() {
        let (_dir, mc_folder) = setup_mc_folder();
        std::fs::create_dir_all(modpack_path(&mc_folder, "alpha")).unwrap();
        apply_modpack(&mc_folder, "alpha").unwrap();
        assert!(mc_folder.join("mods").is_symlink());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn apply_modpack_replaces_dangling_symlink() {
        let (_dir, mc_folder) = setup_mc_folder();
        std::fs::create_dir_all(modpack_path(&mc_folder, "alpha")).unwrap();
        std::fs::create_dir_all(modpack_path(&mc_folder, "beta")).unwrap();

        apply_modpack(&mc_folder, "alpha").unwrap();

        // Simulate the modpack directory being deleted outside of Quadrant,
        // leaving `mods` as a dangling symlink.
        std::fs::remove_dir_all(modpack_path(&mc_folder, "alpha")).unwrap();
        let mods_path = mc_folder.join("mods");
        assert!(mods_path.is_symlink());
        assert!(!mods_path.exists());

        // Applying another modpack should remove the broken link and re-point it.
        apply_modpack(&mc_folder, "beta").unwrap();
        assert!(mods_path.is_symlink());
        assert_eq!(
            mods_path.read_link().unwrap(),
            modpack_path(&mc_folder, "beta")
        );
    }

    #[test]
    fn validate_modpack_name_accepts_single_normal_components() {
        for name in ["alpha", "My Pack 2", "пак", "パック", "pack.v2"] {
            assert!(validate_modpack_name(name).is_ok(), "{name:?}");
        }
    }

    #[test]
    fn validate_modpack_name_rejects_traversal_and_multi_component_paths() {
        for name in [
            "",
            ".",
            "..",
            "a/b",
            "/etc",
            "../escape",
            "a/..",
            "a/./b",
            "modpacks/../../x",
        ] {
            assert!(validate_modpack_name(name).is_err(), "{name:?}");
        }
    }

    #[test]
    fn safe_download_file_name_extracts_and_decodes_names() {
        assert_eq!(
            safe_download_file_name(
                "https://cdn.modrinth.com/data/AANobbMI/versions/mod.jar",
                &ModSource::Modrinth,
            )
            .unwrap(),
            "mod.jar"
        );
        assert_eq!(
            safe_download_file_name(
                "https://cdn.modrinth.com/data/my%20mod%20v1.2.jar",
                &ModSource::Modrinth,
            )
            .unwrap(),
            "my mod v1.2.jar"
        );
        assert_eq!(
            safe_download_file_name(
                "https://mediafilez.forgecdn.net/files/1/2/jei.jar",
                &ModSource::CurseForge,
            )
            .unwrap(),
            "jei.jar"
        );
        assert_eq!(
            safe_download_file_name("https://example.com/files/пак.jar", &ModSource::Online)
                .unwrap(),
            "пак.jar"
        );
        assert_eq!(
            safe_download_file_name("https://cdn.modrinth.com/mod.jar/", &ModSource::Modrinth)
                .unwrap(),
            "mod.jar"
        );
    }

    #[test]
    fn safe_download_file_name_restricts_schemes() {
        assert!(
            safe_download_file_name("http://127.0.0.1:8080/mod.jar", &ModSource::Modrinth).is_ok()
        );
        assert!(
            safe_download_file_name("http://localhost:8080/mod.jar", &ModSource::Modrinth).is_err()
        );
        assert!(safe_download_file_name("http://example.com/mod.jar", &ModSource::Online).is_err());
        assert!(
            safe_download_file_name("ftp://cdn.modrinth.com/mod.jar", &ModSource::Modrinth)
                .is_err()
        );
        assert!(safe_download_file_name("file:///etc/passwd", &ModSource::Online).is_err());
    }

    #[test]
    fn safe_download_file_name_rejects_traversal_and_empty_names() {
        for url in [
            "https://cdn.modrinth.com/..%2Fescape.jar",
            "https://cdn.modrinth.com/%2E%2E",
            "https://cdn.modrinth.com/a%2Fb.jar",
            "https://cdn.modrinth.com/%2Fetc%2Fpasswd",
            "https://cdn.modrinth.com",
            "https://cdn.modrinth.com/",
            "not a url",
        ] {
            assert!(
                safe_download_file_name(url, &ModSource::Modrinth).is_err(),
                "{url}"
            );
        }
    }

    #[tokio::test]
    async fn modpack_operations_reject_missing_targets_and_duplicates() {
        let (_dir, mc_folder) = setup_mc_folder();

        assert!(delete_modpack(&mc_folder, None, "ghost").is_err());
        assert!(apply_modpack(&mc_folder, "ghost").is_err());
        assert!(update_modpack(&mc_folder, None, "ghost", to_version("1.21")).is_err());
        assert!(delete_mod(&mc_folder, "ghost", "mod-1").is_err());

        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        assert!(create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).is_err());

        let mod_ = online_mod("mod-1", "https://example.invalid/mod.jar".to_string());
        register_mod(&mc_folder, "alpha", mod_.clone())
            .await
            .unwrap();
        assert!(register_mod(&mc_folder, "alpha", mod_).await.is_err());
        let error = delete_mod(&mc_folder, "alpha", "other-mod").unwrap_err();
        assert_eq!(error.to_string(), "errorModMissing");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn apply_modpack_backs_up_real_mods_directory() {
        let (_dir, mc_folder) = setup_mc_folder();
        std::fs::create_dir_all(modpack_path(&mc_folder, "alpha")).unwrap();
        std::fs::create_dir_all(mc_folder.join("mods")).unwrap();
        std::fs::write(mc_folder.join("mods").join("loose.jar"), "jar").unwrap();

        apply_modpack(&mc_folder, "alpha").unwrap();

        assert!(mc_folder.join("mods").is_symlink());
        let backup = std::fs::read_dir(mc_folder.join("modpacks"))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("mods-backup-")
            })
            .expect("backup folder should exist");
        assert!(backup.path().join("loose.jar").exists());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn apply_modpack_switches_between_applied_modpacks() {
        let (_dir, mc_folder) = setup_mc_folder();
        std::fs::create_dir_all(modpack_path(&mc_folder, "alpha")).unwrap();
        std::fs::create_dir_all(modpack_path(&mc_folder, "beta")).unwrap();

        apply_modpack(&mc_folder, "alpha").unwrap();
        apply_modpack(&mc_folder, "beta").unwrap();

        let mods_path = mc_folder.join("mods");
        assert_eq!(
            mods_path.read_link().unwrap(),
            modpack_path(&mc_folder, "beta")
        );
        // Switching must not delete the previously applied modpack's contents.
        assert!(modpack_path(&mc_folder, "alpha").exists());
    }

    /// The pack was applied, but `mods` is a real folder again.
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn renaming_or_deleting_a_pack_leaves_a_real_mods_folder_alone() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        apply_modpack(&mc_folder, "alpha").unwrap();
        let mods = mc_folder.join("mods");
        std::fs::remove_file(&mods).unwrap();
        std::fs::create_dir(&mods).unwrap();
        std::fs::write(mods.join("own.jar"), b"jar").unwrap();

        update_modpack(&mc_folder, None, "alpha", renamed_to("beta")).unwrap();
        assert!(mods.join("own.jar").is_file());

        delete_modpack(&mc_folder, None, "beta").unwrap();
        assert!(mods.join("own.jar").is_file());
        assert!(!modpack_path(&mc_folder, "beta").exists());
    }

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn delete_applied_modpack_removes_mods_link() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        apply_modpack(&mc_folder, "alpha").unwrap();
        let listed = get_modpacks(&mc_folder, false).await.unwrap();
        assert!(listed[0].is_applied);

        delete_modpack(&mc_folder, None, "alpha").unwrap();
        assert!(!mc_folder.join("mods").is_symlink());
        assert!(!modpack_path(&mc_folder, "alpha").exists());
    }

    #[tokio::test]
    async fn an_unreadable_manifest_is_listed_as_broken_and_never_rewritten() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        let folder = modpack_path(&mc_folder, "alpha");
        let manifest = folder.join("modConfigV2.json");
        // A loader label from a newer Quadrant is as unreadable as a typo.
        let damaged = r#"{"name":"alpha","version":"1.21","modLoader":"Paper","mods":[]}"#;
        std::fs::write(&manifest, damaged).unwrap();
        set_modpack_sync_date(&mc_folder, 42, "alpha", Some("modpack-1")).unwrap();

        let listed = get_modpacks(&mc_folder, false).await.unwrap();
        let broken = &listed[0];
        assert!(broken.manifest_error.is_some());
        assert!(broken.mods.is_empty());
        assert_eq!(broken.modpack_id.as_deref(), Some("modpack-1"));

        let refused = |result: Result<()>| {
            let error = result.unwrap_err().to_string();
            assert!(error.contains("can't read"), "{error}");
        };
        refused(update_modpack(
            &mc_folder,
            None,
            "alpha",
            to_version("1.21"),
        ));
        refused(update_modpack(
            &mc_folder,
            None,
            "alpha",
            renamed_to("beta"),
        ));
        refused(
            register_mod(
                &mc_folder,
                "alpha",
                online_mod("mod", "https://example.invalid/mod.jar".to_string()),
            )
            .await,
        );
        refused(delete_mod(&mc_folder, "alpha", "mod"));
        refused(check_manifest_readable(&mc_folder, "alpha"));
        refused(
            install_modpack(
                &mc_folder,
                InstalledModpack {
                    mod_config_version: "2".to_string(),
                    quadrant_version: String::new(),
                    name: "alpha".to_string(),
                    version: "1.21".to_string(),
                    mod_loader: ModLoader::Fabric,
                    mods: Vec::new(),
                },
                &MemorySettings::default(),
                &CollectingEvents::default(),
            )
            .await,
        );
        assert_eq!(std::fs::read_to_string(&manifest).unwrap(), damaged);
    }

    #[tokio::test]
    async fn get_modpacks_tolerates_damaged_sync_metadata() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        create_modpack(&mc_folder, "beta", "1.20.1", ModLoader::Fabric).unwrap();
        std::fs::write(
            modpack_path(&mc_folder, "alpha").join("quadrantSync.json"),
            "{not json",
        )
        .unwrap();

        let mut listed = get_modpacks(&mc_folder, false).await.unwrap();
        listed.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(
            listed
                .iter()
                .map(|pack| pack.name.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "beta"]
        );
        assert_eq!(listed[0].last_synced, 0);
        assert_eq!(listed[0].version, "1.20.1");
    }

    #[test]
    fn export_modpack_skips_directories_and_leaves_no_partial_archive_on_failure() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        let folder = modpack_path(&mc_folder, "alpha");
        std::fs::write(folder.join("sample.jar"), "jar").unwrap();
        std::fs::create_dir(folder.join(".quadrant-install-1")).unwrap();
        std::fs::write(folder.join(".quadrant-install-1").join("partial.jar"), "x").unwrap();
        std::fs::write(folder.join("quadrantSync.json"), "{}").unwrap();
        std::fs::write(folder.join(".modConfigV2.json.1.0.tmp"), "{").unwrap();

        let destination = mc_folder.join("alpha.quadrantExport.zip");
        export_modpack_to(
            &mc_folder,
            "alpha",
            &destination,
            &CollectingEvents::default(),
        )
        .unwrap();
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&destination).unwrap()).unwrap();
        let mut names = Vec::new();
        for index in 0..archive.len() {
            names.push(
                archive
                    .by_index(index)
                    .unwrap()
                    .name()
                    .unwrap()
                    .into_owned(),
            );
        }
        assert_eq!(names, ["modConfigV2.json", "sample.jar"]);
        assert!(!mc_folder.join("alpha.quadrantExport.zip.part").exists());

        let missing_parent = mc_folder.join("missing").join("alpha.quadrantExport.zip");
        assert!(
            export_modpack_to(
                &mc_folder,
                "alpha",
                &missing_parent,
                &CollectingEvents::default(),
            )
            .is_err()
        );
        assert!(!missing_parent.exists());
        assert!(!mc_folder.join("missing").exists());
    }

    #[test]
    fn delete_mod_removes_manifest_entry_even_when_download_url_fails_policy() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        let folder = modpack_path(&mc_folder, "alpha");
        write_manifest(
            &mc_folder,
            &incoming(vec![online_mod(
                "legacy",
                "http://example.invalid/legacy.jar".to_string(),
            )]),
        );
        std::fs::write(folder.join("legacy.jar"), "bytes").unwrap();

        delete_mod(&mc_folder, "alpha", "legacy").unwrap();
        assert!(read_manifest(&mc_folder, "alpha").mods.is_empty());
        // The file stays because its name could not be validated.
        assert!(folder.join("legacy.jar").exists());
    }

    #[test]
    fn write_file_atomically_replaces_contents_and_cleans_temp_files() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("modConfigV2.json");
        write_file_atomically(&path, b"first").unwrap();
        write_file_atomically(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(write_file_atomically(dir.path().join("missing").join("x.json"), b"x").is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_typed_name_loses_what_no_folder_can_have() {
        assert_eq!(
            clean_name("  My<Pack>: \"1/2\" \\ | ? *\n").unwrap(),
            "MyPack 12"
        );
        assert_eq!(clean_name("<> "), None);
        assert_eq!(strip_refused_characters("My: "), "My ");
    }

    #[test]
    fn the_applied_pack_lists_first_then_the_newest_sync_then_by_name() {
        let pack = |name: &str, last_synced, is_applied| LocalModpack {
            name: name.to_string(),
            version: "1.21.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: Vec::new(),
            unknown_mods: false,
            is_applied,
            last_synced,
            modpack_id: None,
            manifest_error: None,
        };
        let mut packs = [
            pack("beta", 0, false),
            pack("Alpha", 0, false),
            pack("old", 10, false),
            pack("new", 30, false),
            pack("zeta", 0, true),
        ];
        packs.sort_by(listing_order);
        let names: Vec<_> = packs.iter().map(|pack| pack.name.as_str()).collect();
        assert_eq!(names, ["zeta", "new", "old", "Alpha", "beta"]);
    }

    #[test]
    fn an_install_says_whose_pack_it_replaces() {
        let (_dir, mc_folder) = setup_mc_folder();
        let replaced = |cloud_id| replaced_by_install(&mc_folder, "pack", cloud_id).unwrap();
        assert_eq!(replaced(None), Replaced::Nothing);

        std::fs::create_dir(mc_folder.join("modpacks/pack")).unwrap();
        assert_eq!(replaced(None), Replaced::AnotherPack);
        assert_eq!(replaced(Some("one")), Replaced::OwnCopy);

        set_modpack_sync_date(&mc_folder, 1, "pack", Some("one")).unwrap();
        assert_eq!(replaced(Some("one")), Replaced::OwnCopy);
        assert_eq!(replaced(Some("two")), Replaced::AnotherPack);
        assert_eq!(replaced(None), Replaced::AnotherPack);
        assert!(replaced_by_install(&mc_folder, "../pack", None).is_err());
    }
}
