//! The modpacks there are, what is in them, and which one is applied.

use crate::{
    Result,
    game_dir::GameDir,
    models::{
        ContentKind, InstalledMod, LocalModpack, ModLoader, ModSource, NO_VERSION, PackServer,
        UnlistedFile, UnreadableManifest, pack_matches,
    },
    modpacks::{
        enrich::{enrich_unnamed_mods, record_names},
        jars::{mod_states, unlisted},
    },
    pack_dir::{
        PackDir,
        files::{FileThere, pack_files},
        validate_modpack_name,
    },
};
use std::{cmp::Ordering, path::Path};

pub mod diff;
pub mod duplicate;
pub mod edit;
pub(crate) mod enrich;
pub mod export;
pub mod history;
pub mod items;
pub(crate) mod jars;
pub mod needs;
pub mod notes;
pub mod review;

/// The empty pack that is applied so that no mods are.
pub const FREE_MODPACK: &str = "free";

/// The order of a list of packs: the applied one first, then the most
/// recently synced, then by name.
pub fn listing_order(a: &LocalModpack, b: &LocalModpack) -> Ordering {
    b.is_applied
        .cmp(&a.is_applied)
        .then(b.last_synced.cmp(&a.last_synced))
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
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

/// What a pack's manifest says of it at a glance.
#[derive(Clone, Debug, PartialEq)]
pub struct PackSummary {
    pub name: String,
    /// [`NO_VERSION`] when there is no manifest, or none that can be read.
    pub version: String,
    pub mod_loader: ModLoader,
    pub is_applied: bool,
}

impl PackSummary {
    /// See [`LocalModpack::matches`].
    pub fn matches(&self, query: &str) -> bool {
        pack_matches(query, &self.name, &self.version, self.mod_loader)
    }
}

/// The packs the user made, the applied one first and then by name, for a
/// caller that answers as someone types: unlike [`get_modpacks`] it never asks
/// the network, writes a manifest or looks at the mods.
pub fn summarize_modpacks(mc_folder: &Path) -> Result<Vec<PackSummary>> {
    let game = GameDir::minecraft(mc_folder);
    let mut packs: Vec<_> = PackDir::all(mc_folder)?
        .iter()
        .filter(|pack| pack.name() != FREE_MODPACK)
        .map(|pack| {
            let (version, mod_loader) = match pack.manifest() {
                Ok(Some(manifest)) => (manifest.version, manifest.mod_loader),
                Ok(None) | Err(_) => (NO_VERSION.to_string(), ModLoader::Unknown),
            };
            PackSummary {
                name: pack.name().to_string(),
                version,
                mod_loader,
                is_applied: game.runs(pack),
            }
        })
        .collect();
    packs.sort_by_cached_key(|pack| (!pack.is_applied, pack.name.to_lowercase()));
    Ok(packs)
}

/// The one pack `name` as [`get_modpacks`] lists it, without reading every
/// other pack.
pub async fn get_modpack(mc_folder: &Path, name: &str) -> Result<Option<LocalModpack>> {
    validate_modpack_name(name)?;
    if name.starts_with(crate::pack_dir::MODS_BACKUP) {
        return Ok(None);
    }
    let pack = PackDir::at(mc_folder, name);
    if !pack.path().is_dir() {
        return Ok(None);
    }
    list_modpack(&pack).await
}

/// Says which server a modpack is for, or that it is for none.
pub fn set_server(mc_folder: &Path, modpack: &str, server: Option<PackServer>) -> Result<()> {
    PackDir::open(mc_folder, modpack)?.edit_or_create(|manifest| {
        manifest.server = server;
        Ok(())
    })
}

/// What a frontend shows of a pack. Names the manifest lacks are fetched and
/// written back to it, so this can wait for the network: a change to a pack
/// reads its [`PackDir`] instead.
async fn list_modpack(pack: &PackDir) -> Result<Option<LocalModpack>> {
    let folder = pack.path();
    // One unreadable pack must not blank the whole listing.
    let files = match pack_files(&folder) {
        Ok(files) => files,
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
        version: NO_VERSION.to_string(),
        mods: Vec::new(),
        mod_loader: ModLoader::Unknown,
        is_applied: GameDir::minecraft(pack.mc_folder()).runs(pack),
        last_synced: 0,
        modpack_id: None,
        unknown_mods: !files.is_empty(),
        unlisted: Vec::new(),
        manifest_error: None,
        mod_states: Vec::new(),
        server: None,
        notes: pack.notes(),
    };
    let Some(manifest) = pack.manifest().transpose() else {
        listed.unlisted = unlisted_files(pack, files, &[]).await?;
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

    listed.unlisted = unlisted_files(pack, files, &manifest.mods).await?;
    listed.unknown_mods = !listed.unlisted.is_empty();
    listed.mod_states = mod_states(pack, &manifest.mods);
    listed.notes.keep_only(&manifest.mods);
    listed.version = manifest.version;
    listed.mod_loader = manifest.mod_loader;
    listed.mods = manifest.mods;
    listed.server = manifest.server;
    Ok(Some(listed))
}

/// The unknown mods among `files`, by name, and after them the resource packs
/// and shaders. Uploaded jars are hashed for it, on a blocking thread.
async fn unlisted_files(
    pack: &PackDir,
    files: Vec<FileThere>,
    mods: &[InstalledMod],
) -> Result<Vec<UnlistedFile>> {
    let folder = pack.path();
    let mut found = if mods.iter().all(|mod_| mod_.source != ModSource::Quadrant) {
        unlisted(&folder, files, mods)
    } else {
        let mods = mods.to_vec();
        tokio::task::spawn_blocking(move || unlisted(&folder, files, &mods)).await?
    };
    let place = |kind| ContentKind::ALL.iter().position(|it| Some(*it) == kind);
    found.sort_by_cached_key(|there| (place(there.file.kind), there.file.key()));
    let named = found.into_iter().map(|there| UnlistedFile {
        name: there.file.to_string(),
        mod_type: there.file.mod_type(),
        is_off: !there.is_on,
    });
    Ok(named.collect())
}

/// Applies the named modpack by making `<mcFolder>/mods` point at it.
pub fn apply_modpack(mc_folder: &Path, name: &str) -> Result<()> {
    let pack = PackDir::open(mc_folder, name)?;
    log::info!("Applying modpack \"{name}\"");
    GameDir::minecraft(mc_folder).link(&pack.lock()?, &pack)
}

/// Stops applying a modpack to the Minecraft folder and puts back the `mods`
/// folder that applying set aside, or an empty one if there was none.
pub fn clear_applied(mc_folder: &Path) -> Result<()> {
    let lock = crate::pack_dir::lock_packs(mc_folder)?;
    let game = GameDir::minecraft(mc_folder);
    if game.is_linked() {
        game.unlink(&lock)?;
    }
    game.restore_mods(&lock)?;
    Ok(())
}

/// Fails when the named pack has a manifest that does not parse, so a caller
/// holding a listing from elsewhere cannot push it over the real one.
pub fn check_manifest_readable(mc_folder: &Path, name: &str) -> Result<()> {
    validate_modpack_name(name)?;
    PackDir::at(mc_folder, name).manifest().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::{InstalledModpack, modpack_path},
        modpacks::edit::create_modpack,
        test_support::{ProviderServer, online_mod, seed_pack, setup_mc_folder},
    };

    #[test]
    fn a_summary_needs_only_the_folder() {
        let (_dir, mc_folder) = setup_mc_folder();
        for name in ["beta", "Alpha", "zeta", FREE_MODPACK] {
            create_modpack(&mc_folder, name, "1.21.1", ModLoader::Fabric).unwrap();
        }
        let broken = modpack_path(&mc_folder, "broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("modConfigV2.json"), "{").unwrap();
        apply_modpack(&mc_folder, "zeta").unwrap();

        let packs = summarize_modpacks(&mc_folder).unwrap();
        let names: Vec<_> = packs.iter().map(|pack| pack.name.as_str()).collect();
        assert_eq!(names, ["zeta", "Alpha", "beta", "broken"]);
        assert!(packs[0].is_applied && !packs[1].is_applied);
        assert_eq!(packs[1].version, "1.21.1");
        assert_eq!(packs[1].mod_loader, ModLoader::Fabric);
        assert_eq!(packs[3].version, NO_VERSION);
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
                server: None,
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
        let listed = summarize_modpacks(&mc_folder).unwrap();
        assert!(
            listed
                .iter()
                .all(|pack| !pack.name.starts_with("mods-backup-")),
            "{listed:?}"
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn deleting_the_applied_pack_puts_the_mods_folder_back() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.21.1", ModLoader::Fabric).unwrap();
        std::fs::create_dir_all(mc_folder.join("mods")).unwrap();
        std::fs::write(mc_folder.join("mods").join("loose.jar"), "jar").unwrap();

        apply_modpack(&mc_folder, "alpha").unwrap();
        crate::modpacks::edit::delete_modpack(&mc_folder, None, "alpha", Default::default())
            .unwrap();

        assert!(!mc_folder.join("mods").is_symlink());
        assert!(mc_folder.join("mods").join("loose.jar").is_file());
        assert!(
            summarize_modpacks(&mc_folder)
                .unwrap()
                .iter()
                .all(|pack| !pack.name.starts_with("mods-backup-"))
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn clearing_puts_the_mods_folder_back() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.21.1", ModLoader::Fabric).unwrap();
        std::fs::create_dir_all(mc_folder.join("mods")).unwrap();
        std::fs::write(mc_folder.join("mods").join("loose.jar"), "jar").unwrap();

        apply_modpack(&mc_folder, "alpha").unwrap();
        clear_applied(&mc_folder).unwrap();

        assert!(!mc_folder.join("mods").is_symlink());
        assert!(mc_folder.join("mods").join("loose.jar").is_file());
        assert!(mc_folder.join("modpacks").join("alpha").is_dir());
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
    fn the_applied_pack_lists_first_then_the_newest_sync_then_by_name() {
        let pack = |name: &str, last_synced, is_applied| LocalModpack {
            name: name.to_string(),
            version: "1.21.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: Vec::new(),
            unknown_mods: false,
            unlisted: Vec::new(),
            is_applied,
            last_synced,
            modpack_id: None,
            manifest_error: None,
            mod_states: Vec::new(),
            server: None,
            notes: Default::default(),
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
}
