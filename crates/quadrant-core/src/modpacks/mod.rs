//! The modpacks there are, what is in them, and which one is applied.

use crate::{
    Result,
    download::download_file_name,
    fs::hash_file,
    game_dir::GameDir,
    jar::has_jar_extension,
    models::{
        InstalledMod, LocalModpack, ModLoader, ModSource, NO_VERSION, UnreadableManifest,
        pack_matches,
    },
    modpacks::enrich::{enrich_unnamed_mods, record_names},
    pack_dir::{PackDir, validate_modpack_name},
};
use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
};

pub mod edit;
pub(crate) mod enrich;
pub mod export;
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
    let jars = match jar_names(&folder) {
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
        version: NO_VERSION.to_string(),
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
        return Ok(!unlisted(folder, jars, mods).is_empty());
    }
    let (folder, mods) = (folder.to_path_buf(), mods.to_vec());
    let check = move || !unlisted(&folder, jars, &mods).is_empty();
    Ok(tokio::task::spawn_blocking(check).await?)
}

/// Applies the named modpack by making `<mcFolder>/mods` point at it.
pub fn apply_modpack(mc_folder: &Path, name: &str) -> Result<()> {
    let pack = PackDir::open(mc_folder, name)?;
    log::info!("Applying modpack \"{name}\"");
    GameDir::minecraft(mc_folder).link(&pack.lock()?, &pack)
}

/// Fails when the named pack has a manifest that does not parse, so a caller
/// holding a listing from elsewhere cannot push it over the real one.
pub fn check_manifest_readable(mc_folder: &Path, name: &str) -> Result<()> {
    validate_modpack_name(name)?;
    PackDir::at(mc_folder, name).manifest().map(drop)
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
}
