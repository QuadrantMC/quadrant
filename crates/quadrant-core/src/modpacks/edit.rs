//! Making, changing and deleting a modpack, and the entries of its manifest.

use crate::{
    Result,
    error::ErrorCode,
    fs::{
        folders::{free_path, numbered},
        sha512_of,
    },
    game_dir::GameDir,
    models::{InstalledMod, InstalledModpack, LocalModpack, ModLoader, ModSource, SyncInfo},
    modpacks::{
        enrich::enrich_installed_mod,
        items::{PackItem, delete_mods},
    },
    on_off::{entry_file, file_of},
    pack_dir::{
        PackDir, PacksLock,
        history::{Changing, Reason, is_unfinished},
        lock_packs, validate_modpack_name, validate_new_modpack_name,
    },
    prism,
    recently_deleted::{DeletedItem, DeletedKind, Deletion, ModpackPlaces, RecentlyDeleted},
};
use chrono::{DateTime, Utc};
use std::path::{Path, PathBuf};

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
    if pack.is_taken()? {
        return Err(anyhow::Error::from(ErrorCode::ModpackExists));
    }
    std::fs::create_dir(pack.path())?;
    let manifest = InstalledModpack {
        version: version.to_string(),
        mod_loader,
        ..pack.manifest_or_empty()?
    };
    pack.write_manifest(&Changing::nothing(&lock), manifest)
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
    // It takes its new name when it is back.
    if is_unfinished(&pack) && pack.is_for(change.version.as_deref(), change.mod_loader)? {
        return Ok(());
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
    let lock = pack.lock_as_it_is()?;
    // A broken manifest can't take the new name, so it refuses the rename too.
    pack.manifest()?;
    // A case-only rename on a case-insensitive file system finds the pack
    // itself at the destination.
    let is_same_folder = matches!(
        (new_folder.canonicalize(), old_folder.canonicalize()),
        (Ok(new_folder), Ok(old_folder)) if new_folder == old_folder
    );
    if !is_same_folder && renamed.is_taken()? {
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

/// Moves a modpack to what was [recently deleted](crate::recently_deleted), and
/// removes every link to it. The Prism instances that ran it get their own
/// `mods` folder and components back; one whose link can't be changed is only
/// logged. `places` are those the caller knows and unlinks itself.
pub fn delete_modpack(
    mc_folder: &Path,
    prism_instances: Option<&Path>,
    name: &str,
    places: ModpackPlaces,
) -> Result<DeletedItem> {
    let pack = PackDir::open(mc_folder, name)?;
    log::info!("Deleting modpack \"{name}\"");
    let lock = pack.lock_as_it_is()?;
    // Asked before it moves, which leaves every link to it dangling.
    let runs_it = RunningGames::of(&pack, prism_instances);
    let deleted = RecentlyDeleted::of(mc_folder).put(Deletion {
        kind: DeletedKind::Modpack,
        path: &pack.path(),
        name,
        from: None,
        inside: None,
        places: Some(ModpackPlaces {
            minecraft: runs_it.minecraft,
            ..places
        }),
    })?;
    // Only now: a modpack that something else has open stays, and stays applied.
    if let Err(error) = runs_it.unlink(&lock, mc_folder) {
        log::warn!("The Minecraft folder keeps a link to \"{name}\": {error:#}");
    }
    Ok(deleted)
}

/// [`delete_modpack`] for good, for one that Quadrant made for itself.
pub fn erase_modpack(mc_folder: &Path, prism_instances: Option<&Path>, name: &str) -> Result<()> {
    let pack = PackDir::open(mc_folder, name)?;
    let lock = pack.lock_as_it_is()?;
    RunningGames::of(&pack, prism_instances).unlink(&lock, mc_folder)?;
    Ok(std::fs::remove_dir_all(pack.path())?)
}

/// The games that a modpack is applied to.
struct RunningGames {
    minecraft: bool,
    /// Folders of Prism's.
    instances: Vec<PathBuf>,
}

impl RunningGames {
    fn of(pack: &PackDir, prism_instances: Option<&Path>) -> Self {
        Self {
            minecraft: GameDir::minecraft(pack.mc_folder()).runs(pack),
            instances: prism::instances_running(prism_instances, pack),
        }
    }

    fn unlink(&self, lock: &PacksLock, mc_folder: &Path) -> Result<()> {
        for instance_dir in &self.instances {
            if let Err(error) = prism::detach(lock, instance_dir) {
                log::warn!(
                    "Failed to unlink Prism instance \"{}\": {error}",
                    instance_dir.display()
                );
            }
        }
        if self.minecraft {
            let game = GameDir::minecraft(mc_folder);
            game.unlink(lock)?;
            game.restore_mods(lock)?;
        }
        Ok(())
    }
}

/// A modpack that is back.
#[derive(Debug)]
pub struct RestoredModpack {
    /// It may have got a number.
    pub name: String,
    /// Where the caller applies it to again.
    pub places: ModpackPlaces,
    pub deleted: DateTime<Utc>,
    /// Why the Minecraft folder, which had it, doesn't run it now.
    pub not_applied: Option<anyhow::Error>,
}

/// Puts a deleted modpack back. The Minecraft folder runs it again unless it has
/// other mods by now.
pub fn restore_modpack(mc_folder: &Path, id: &str) -> Result<RestoredModpack> {
    let lock = lock_packs(mc_folder)?;
    let restored = RecentlyDeleted::of(mc_folder).restore(id)?;
    let name = restored.path.file_name().unwrap_or_default();
    let mut pack = PackDir::at(mc_folder, &name.to_string_lossy());
    if pack.is_importing()? {
        let free = free_path(&mc_folder.join("modpacks"), pack.name(), numbered);
        std::fs::rename(pack.path(), &free)?;
        let name = free.file_name().unwrap_or_default();
        pack = PackDir::at(mc_folder, &name.to_string_lossy());
    }
    // It is back from here on, whatever else fails.
    if let Err(error) = keep_one_cloud_copy(mc_folder, &lock, &pack) {
        log::warn!(
            "Couldn't unlink {:?} from the cloud: {error:#}",
            pack.name()
        );
    }
    let places = restored.places.unwrap_or_default();
    let minecraft = GameDir::minecraft(mc_folder);
    let not_applied = (places.minecraft && !minecraft.has_mods())
        .then(|| minecraft.link(&lock, &pack))
        .and_then(Result::err);
    if let Some(error) = &not_applied {
        log::warn!("Couldn't apply {:?} again: {error:#}", pack.name());
    }
    Ok(RestoredModpack {
        name: pack.name().to_string(),
        places,
        deleted: restored.deleted,
        not_applied,
    })
}

/// Unlinks a modpack from the cloud if it was downloaded again meanwhile: two
/// can't sync with one.
fn keep_one_cloud_copy(mc_folder: &Path, lock: &PacksLock, pack: &PackDir) -> Result<()> {
    let cloud_copy = |pack: &PackDir| pack.sync_info().and_then(|info| info.modpack_id);
    let Some(id) = cloud_copy(pack) else {
        return Ok(());
    };
    let is_linked =
        |other: &PackDir| other.name() != pack.name() && cloud_copy(other).as_ref() == Some(&id);
    if PackDir::all(mc_folder)?.iter().any(is_linked) {
        pack.forget_sync_info(lock)?;
    }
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
    let file = file_of(&mod_);
    let installed_file = entry_file(&pack.path(), &mod_)
        .map(|file| file.path)
        .filter(|path| path.is_file());
    let mut installed_sha512 = None;
    if let Some(path) = installed_file {
        let sha512 = tokio::task::spawn_blocking(move || sha512_of(&path)).await??;
        // An uploaded file is named by its hash, so an entry whose file no
        // longer hashes to its id would install something else than the jar
        // the server keeps.
        if mod_.source == ModSource::Quadrant && sha512 != mod_.id {
            return Err(anyhow::Error::from(ErrorCode::UploadFileChanged));
        }
        installed_sha512 = Some(sha512.clone());
        mod_.sha512 = Some(sha512);
    }

    pack.as_one(Reason::Listed).edit_or_create(|manifest| {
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
                    || file_of(existing) != file
            });
        }
        manifest.mods.push(mod_);
        Ok(())
    })
}

/// Removes the entries with this id and their files from a modpack.
pub fn delete_mod(mc_folder: &Path, modpack: &str, mod_id: &str) -> Result<()> {
    let pack = PackDir::open(mc_folder, modpack)?;
    let mods = pack.manifest()?.ok_or(ErrorCode::ModpackMissing)?.mods;
    let named = mods.iter().filter(|entry| entry.id == mod_id);
    let items: Vec<_> = named.map(PackItem::of).collect();
    if items.is_empty() {
        return Err(ErrorCode::ModMissing.into());
    }
    delete_mods(&pack, &items)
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
            let file = entry_file(&folder, &mod_)?;
            let hash = sha512_of(&file.path).ok()?;
            Some((mod_.download_url, hash))
        })
        .collect();
    if hashes.is_empty() {
        return Ok(0);
    }

    // Hashing took a while, so only entries that still name the same download
    // take a hash.
    pack.note(|manifest| {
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

/// Persists the sync metadata for a modpack that is what its cloud copy is.
/// See [`record_push`] for one that was renamed meanwhile.
pub fn set_modpack_sync_date(
    mc_folder: &Path,
    time: u64,
    modpack: &str,
    modpack_id: Option<&str>,
) -> Result<()> {
    record_sync(mc_folder, time, modpack, modpack_id, None)
}

/// Persists the sync metadata for a modpack that was just pushed as `pushed`,
/// which it may no longer be. One that was renamed while it synced is found by
/// the cloud modpack it is linked to: without the new time its next push would
/// look like one from an old copy.
pub fn record_push(
    mc_folder: &Path,
    time: u64,
    modpack: &str,
    modpack_id: Option<&str>,
    pushed: &LocalModpack,
) -> Result<()> {
    record_sync(
        mc_folder,
        time,
        modpack,
        modpack_id,
        Some(pushed.contents()),
    )
}

fn record_sync(
    mc_folder: &Path,
    time: u64,
    modpack: &str,
    modpack_id: Option<&str>,
    contents: Option<String>,
) -> Result<()> {
    validate_modpack_name(modpack)?;
    let mut info = SyncInfo {
        last_synced: time as i64,
        modpack_id: modpack_id.map(ToOwned::to_owned),
        contents,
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
    if info.contents.is_none() {
        // A manifest that can't be read is no reason to lose the link.
        info.contents = pack.contents().ok();
    }
    pack.set_sync_info(&lock, &info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fs::{is_portable_file_name, lock_file, sha512_hex},
        install::modpack::install_modpack,
        models::modpack_path,
        modpacks::{apply_modpack, check_manifest_readable, get_modpacks},
        test_support::{
            CollectingEvents, MemorySettings, ProviderServer, incoming, online_mod, read_manifest,
            seed_pack, setup_mc_folder, write_manifest,
        },
    };
    use tempfile::tempdir;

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
        let _providers = ProviderServer::start().await;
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

        delete_modpack(&mc_folder, None, "beta", Default::default()).unwrap();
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
        assert_waits_for_other_apps(&mc_folder, move || {
            delete_modpack(&folder, None, "beta", Default::default()).map(|_| ())
        });
        assert!(get_modpacks(&mc_folder, false).await.unwrap().is_empty());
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
            server: None,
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
        assert_eq!(mods[0].sha512, Some(sha512_hex(b"found")));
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
        let off = online_mod("off", "https://example.invalid/off.jar".to_string());
        let known = InstalledMod {
            sha512: Some("already recorded".to_string()),
            ..online_mod("known", "https://example.invalid/known.jar".to_string())
        };
        seed_pack(
            &mc_folder,
            vec![present, missing, known, off],
            &[
                ("present.jar", "present"),
                ("known.jar", "known"),
                ("off.jar.disabled", "off"),
            ],
        );
        let broken = modpack_path(&mc_folder, "broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("modConfigV2.json"), "{not json").unwrap();
        std::fs::write(broken.join("mod.jar"), "jar").unwrap();
        std::fs::write(mc_folder.join("modpacks").join(".DS_Store"), "").unwrap();

        assert_eq!(backfill_mod_hashes(&mc_folder).await.unwrap(), 2);

        let mods = read_manifest(&mc_folder, "alpha").mods;
        assert_eq!(mods[0].sha512, Some(sha512_hex(b"present")));
        assert_eq!(mods[1].sha512, None);
        assert_eq!(mods[2].sha512.as_deref(), Some("already recorded"));
        assert_eq!(mods[3].sha512, Some(sha512_hex(b"off")));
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
    async fn modpack_operations_reject_missing_targets_and_duplicates() {
        let (_dir, mc_folder) = setup_mc_folder();

        assert!(delete_modpack(&mc_folder, None, "ghost", Default::default()).is_err());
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

        delete_modpack(&mc_folder, None, "beta", Default::default()).unwrap();
        assert!(mods.join("own.jar").is_file());
        assert!(!modpack_path(&mc_folder, "beta").exists());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_deleted_modpack_comes_back_applied_and_with_its_places() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        set_modpack_sync_date(&mc_folder, 42, "alpha", Some("cloud")).unwrap();
        apply_modpack(&mc_folder, "alpha").unwrap();
        let places = ModpackPlaces {
            instances: vec!["one".into()],
            ..Default::default()
        };
        let delete = || delete_modpack(&mc_folder, None, "alpha", places.clone()).unwrap();
        let runs = |name| GameDir::minecraft(&mc_folder).runs(&PackDir::at(&mc_folder, name));
        let cloud_copy = |name| PackDir::at(&mc_folder, name).sync_info();

        let deleted = delete();
        assert!(PackDir::all(&mc_folder).unwrap().is_empty());
        let back = restore_modpack(&mc_folder, &deleted.id).unwrap();
        assert_eq!(back.name, "alpha");
        assert_eq!(back.places.instances, places.instances);
        assert!(back.not_applied.is_none());
        assert!(runs("alpha"));
        assert!(cloud_copy("alpha").is_some());

        let deleted = delete();
        create_modpack(&mc_folder, "alpha", "1.21", ModLoader::Fabric).unwrap();
        set_modpack_sync_date(&mc_folder, 43, "alpha", Some("cloud")).unwrap();
        apply_modpack(&mc_folder, "alpha").unwrap();
        let back = restore_modpack(&mc_folder, &deleted.id).unwrap();
        assert_eq!(back.name, "alpha (2)");
        assert!(runs("alpha"), "another one took its place");
        assert!(cloud_copy("alpha (2)").is_none());
        assert!(cloud_copy("alpha").is_some());

        erase_modpack(&mc_folder, None, "alpha").unwrap();
        assert!(RecentlyDeleted::of(&mc_folder).list().is_empty());
        assert!(!mc_folder.join("mods").is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn a_modpack_is_back_even_if_the_minecraft_folder_cannot_have_it() {
        use std::os::unix::fs::PermissionsExt as _;

        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        apply_modpack(&mc_folder, "alpha").unwrap();
        let deleted = delete_modpack(&mc_folder, None, "alpha", Default::default()).unwrap();
        let allow = |mode| {
            std::fs::set_permissions(&mc_folder, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        allow(0o500);
        let back = restore_modpack(&mc_folder, &deleted.id);
        allow(0o700);

        let back = back.unwrap();
        assert_eq!(back.name, "alpha");
        assert!(back.not_applied.is_some());
        assert!(PackDir::open(&mc_folder, "alpha").is_ok());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_modpack_that_cannot_be_deleted_stays_applied() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        apply_modpack(&mc_folder, "alpha").unwrap();
        // Nothing can be kept there.
        std::fs::write(mc_folder.join(".quadrant-deleted"), "").unwrap();
        delete_modpack(&mc_folder, None, "alpha", ModpackPlaces::default()).unwrap_err();
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        assert!(GameDir::minecraft(&mc_folder).runs(&pack));
    }

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn delete_applied_modpack_removes_mods_link() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        apply_modpack(&mc_folder, "alpha").unwrap();
        let listed = get_modpacks(&mc_folder, false).await.unwrap();
        assert!(listed[0].is_applied);

        delete_modpack(&mc_folder, None, "alpha", Default::default()).unwrap();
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
                    server: None,
                },
                &MemorySettings::default(),
                &CollectingEvents::default(),
            )
            .await,
        );
        assert_eq!(std::fs::read_to_string(&manifest).unwrap(), damaged);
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
}
