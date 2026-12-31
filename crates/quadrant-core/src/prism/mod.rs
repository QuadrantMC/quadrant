//! Prism Launcher instance discovery, modpack application, and component sync.
//!
//! Which modpack an instance uses is derived from the target of its
//! `<game dir>/mods` symlink, the same way [`crate::modpacks::get_modpacks`]
//! derives `is_applied` for the Minecraft folder. Nothing about the pairing is
//! persisted, so a link changed outside Quadrant is read correctly.

pub mod components;
pub(crate) mod config;

use crate::config::data_dir;
#[cfg(not(target_os = "macos"))]
use crate::config::home_dir;
use crate::{
    Result,
    error::ErrorCode,
    fs::{is_single_path_component, write_file_atomically},
    game_dir::GameDir,
    models::{InstalledModpack, ModLoader},
    pack_dir::{PackDir, PacksLock, lock_packs},
};
use components::{
    MINECRAFT_UID, loader_for_component_uid, plan_sync, resolve_loader_version, sync_components,
    validated_components,
};
use config::{ini_value, literal_value};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The instance manifest Prism reads, and every component Quadrant syncs.
const PACK_MANIFEST: &str = "mmc-pack.json";

/// The manifest an instance had before Quadrant first rewrote it, kept beside
/// it so unlinking can give the instance its own components back.
pub const PACK_MANIFEST_BACKUP: &str = "mmc-pack.quadrant-backup.json";

/// What applying a modpack would change about one instance's components, as the
/// frontend sees it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PrismSyncPlan {
    pub instance_id: String,
    /// The Minecraft version the instance would be moved to, if any.
    pub minecraft_version: Option<String>,
    /// The loader the instance's components would be moved to, if any.
    pub mod_loader: Option<ModLoader>,
}

/// A Prism Launcher instance as Quadrant sees it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PrismInstance {
    /// Instance folder name, which is also its stable identifier.
    pub id: String,
    /// Display name from `instance.cfg`, falling back to the folder name.
    pub name: String,
    /// Version of the `net.minecraft` component, if the instance declares one.
    pub minecraft_version: Option<String>,
    /// Loader derived from the instance's loader component.
    pub mod_loader: ModLoader,
    /// Version of that loader component.
    pub mod_loader_version: Option<String>,
    /// Modpack the instance's `mods` folder currently links to.
    pub applied_modpack: Option<String>,
}

fn read_ini_value(path: &Path, key: &str) -> Option<String> {
    ini_value(&std::fs::read_to_string(path).ok()?, key)
}

/// Well-known Prism Launcher data directories for the current platform.
pub fn default_data_dirs() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(data_dir) = data_dir() {
        candidates.push(data_dir.join("PrismLauncher"));
    }
    #[cfg(target_os = "windows")]
    if let Some(home) = home_dir() {
        candidates.push(home.join("scoop").join("persist").join("prismlauncher"));
    }
    #[cfg(target_os = "linux")]
    if let Some(home) = home_dir() {
        candidates.push(
            home.join(".var")
                .join("app")
                .join("org.prismlauncher.PrismLauncher")
                .join("data")
                .join("PrismLauncher"),
        );
    }
    candidates
}

/// Resolves the Prism data directory, preferring an explicit override.
///
/// An override that does not exist resolves to `None` rather than silently
/// falling back, so a mistyped path is visible as "Prism not found".
pub fn find_data_dir(override_dir: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(override_dir) = override_dir {
        return override_dir.is_dir().then_some(override_dir);
    }
    default_data_dirs()
        .into_iter()
        .find(|dir| dir.join("prismlauncher.cfg").is_file() || dir.join("instances").is_dir())
}

/// Resolves the instances folder of a Prism data directory.
pub fn instances_dir(data_dir: &Path) -> PathBuf {
    let config = std::fs::read_to_string(data_dir.join("prismlauncher.cfg")).unwrap_or_default();
    // An absolute one stays as it is.
    let folder = |value: Option<String>| {
        let value = value.filter(|value| !value.is_empty())?;
        Some(data_dir.join(value))
    };
    let Some(meant) = folder(ini_value(&config, "InstanceDir")) else {
        return data_dir.join("instances");
    };
    if meant.is_dir() {
        return meant;
    }
    let literal = folder(literal_value(&config, "InstanceDir"));
    literal.filter(|dir| dir.is_dir()).unwrap_or(meant)
}

/// Resolves an existing instance's folder, rejecting an id that is not a single
/// path component. Everything else here takes the folder this returns, so an
/// id is checked once.
pub fn resolve_instance_dir(instances_dir: &Path, instance_id: &str) -> Result<PathBuf> {
    if !is_single_path_component(instance_id) {
        return Err(anyhow::Error::from(ErrorCode::InvalidRequest));
    }
    let dir = instances_dir.join(instance_id);
    if !dir.join(PACK_MANIFEST).is_file() {
        return Err(anyhow::Error::from(ErrorCode::PrismInstanceMissing));
    }
    Ok(dir)
}

/// Reads an instance's `mmc-pack.json` as raw JSON.
pub fn read_pack_manifest(instance_dir: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&std::fs::read(
        instance_dir.join(PACK_MANIFEST),
    )?)?)
}

/// Lists the Prism instances under `instances_dir`, sorted by display name.
pub fn list_instances(instances_dir: &Path, mc_folder: &Path) -> Result<Vec<PrismInstance>> {
    let mut instances = Vec::new();
    for dir in instance_dirs(instances_dir)? {
        let id = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        // One garbled instance must not blank the listing; the user's other
        // instances stay selectable.
        match read_instance(&dir, id.clone(), mc_folder) {
            Ok(instance) => instances.push(instance),
            Err(error) => log::warn!("Skipping Prism instance \"{id}\": {error}"),
        }
    }

    instances.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(instances)
}

pub(crate) fn instance_dirs(instances_dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    if !instances_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut dirs = Vec::new();
    for entry in std::fs::read_dir(instances_dir)? {
        let dir = entry?.path();
        if dir.join("instance.cfg").is_file() && dir.join(PACK_MANIFEST).is_file() {
            dirs.push(dir);
        }
    }
    Ok(dirs)
}

pub(crate) fn read_instance(dir: &Path, id: String, mc_folder: &Path) -> Result<PrismInstance> {
    let pack = read_pack_manifest(dir)?;
    let components = validated_components(&pack)?;

    let minecraft_version = components
        .iter()
        .find(|component| component["uid"] == MINECRAFT_UID)
        .and_then(|component| component["version"].as_str())
        .map(ToOwned::to_owned);

    let (mod_loader, mod_loader_version) = components
        .iter()
        .find_map(|component| {
            let loader = loader_for_component_uid(component["uid"].as_str()?)?;
            Some((loader, component["version"].as_str().map(ToOwned::to_owned)))
        })
        .unwrap_or((ModLoader::Unknown, None));

    Ok(PrismInstance {
        name: read_ini_value(&dir.join("instance.cfg"), "name")
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| id.clone()),
        id,
        minecraft_version,
        mod_loader,
        mod_loader_version,
        applied_modpack: GameDir::prism(dir).applied_pack(mc_folder),
    })
}

/// Points an instance's `mods` folder at a modpack and syncs the instance's
/// Minecraft version and mod loader to match it. It asks Prism's server for a
/// loader build only when the instance needs another one.
pub async fn apply_modpack_to_instance(pack: &PackDir, instance_dir: &Path) -> Result<()> {
    let modpack = pack.manifest_or_empty()?;
    let plan = plan_sync(
        &read_pack_manifest(instance_dir)?,
        &modpack.version,
        modpack.mod_loader,
    )?;
    let loader_version = if plan.needs_loader_version {
        Some(resolve_loader_version(modpack.mod_loader, &modpack.version).await?)
    } else {
        None
    };
    link_and_sync(pack, &modpack, instance_dir, loader_version.as_deref())
}

fn link_and_sync(
    pack: &PackDir,
    modpack: &InstalledModpack,
    instance_dir: &Path,
    loader_version: Option<&str>,
) -> Result<()> {
    log::info!(
        "Applying modpack \"{}\" to Prism instance \"{}\"",
        pack.name(),
        instance_dir.display()
    );
    let lock = pack.lock()?;
    // Compute the new manifest before touching the filesystem, so a rejected
    // manifest or a missing loader version leaves the instance untouched rather
    // than linked but out of sync.
    let mut components = read_pack_manifest(instance_dir)?;
    let components_changed = sync_components(
        &mut components,
        &modpack.version,
        modpack.mod_loader,
        loader_version,
    )?;

    let game_dir = GameDir::prism(instance_dir);
    // Read before linking: an instance that is not linked yet still has the
    // components it came with, and this is the last moment they are on disk.
    let was_linked = game_dir.is_linked();
    game_dir.link(&lock, pack)?;

    if components_changed {
        if !was_linked {
            back_up_pack_manifest(instance_dir)?;
        }
        write_file_atomically(
            instance_dir.join(PACK_MANIFEST),
            serde_json::to_string_pretty(&components)?,
        )?;
    }
    Ok(())
}

/// Saves the manifest an instance came with, so unlinking can restore it.
///
/// An existing backup is kept, so an instance moved from one modpack to another
/// still goes back to the components it had before Quadrant touched it.
fn back_up_pack_manifest(instance_dir: &Path) -> Result<()> {
    let backup = instance_dir.join(PACK_MANIFEST_BACKUP);
    if backup.exists() {
        return Ok(());
    }
    write_file_atomically(backup, std::fs::read(instance_dir.join(PACK_MANIFEST))?)?;
    Ok(())
}

/// Puts back the manifest applying saved, if it saved one.
fn restore_pack_manifest(instance_dir: &Path) -> Result<()> {
    let backup = instance_dir.join(PACK_MANIFEST_BACKUP);
    if !backup.is_file() {
        return Ok(());
    }
    std::fs::rename(backup, instance_dir.join(PACK_MANIFEST))?;
    Ok(())
}

/// Unlinks an instance from its modpack and gives it back the `mods` folder and
/// the components that applying set aside, or an empty `mods` folder if there
/// was none. A no-op when the instance has nothing of Quadrant's to undo.
pub fn detach_instance(mc_folder: &Path, instance_dir: &Path) -> Result<()> {
    detach(&lock_packs(mc_folder)?, instance_dir)
}

/// [`detach_instance`] for a caller that is changing the modpack itself.
pub(crate) fn detach(lock: &PacksLock, instance_dir: &Path) -> Result<()> {
    log::info!(
        "Detaching Prism instance \"{}\" from its modpack",
        instance_dir.display()
    );
    let game_dir = GameDir::prism(instance_dir);
    game_dir.unlink(lock)?;
    // A `mods` that was missing already is where a failed link creation left
    // the instance, and its backup is owed back just the way a linked one's is.
    if game_dir.restore_mods(lock)? {
        restore_pack_manifest(instance_dir)?;
    }
    Ok(())
}

/// The folders of the instances a modpack is applied to. One whose components
/// can't be read is among them: its link still has to follow the modpack.
pub(crate) fn instances_running(instances_dir: Option<&Path>, pack: &PackDir) -> Vec<PathBuf> {
    let Some(instances_dir) = instances_dir else {
        return Vec::new();
    };
    let mut dirs = instance_dirs(instances_dir).unwrap_or_else(|error| {
        log::warn!(
            "Ignoring Prism instances linked to \"{}\": {error}",
            pack.name()
        );
        Vec::new()
    });
    dirs.retain(|dir| GameDir::prism(dir).runs(pack));
    dirs.sort();
    dirs
}

/// Every game folder the modpack is applied to, the Minecraft folder first.
pub fn game_dirs_of(mc_folder: &Path, instances_dir: Option<&Path>, modpack: &str) -> Vec<GameDir> {
    let pack = PackDir::at(mc_folder, modpack);
    let mut dirs: Vec<_> = instances_running(instances_dir, &pack)
        .iter()
        .map(|dir| GameDir::prism(dir))
        .collect();
    let minecraft = GameDir::minecraft(mc_folder);
    if minecraft.runs(&pack) {
        dirs.insert(0, minecraft);
    }
    dirs
}

/// Has the Minecraft folder and every instance hold the resource packs and
/// shaders of the modpack applied there, and none of one that left it. That can
/// be otherwise when a file couldn't be taken back, or when two games have the
/// same folder and one of them took its files from the other.
pub fn settle_content(mc_folder: &Path, instances_dir: Option<&Path>) -> Result<()> {
    let instances = instances_dir.map_or(Ok(Vec::new()), instance_dirs)?;
    let instances = instances.iter().map(|dir| GameDir::prism(dir));
    for game in std::iter::once(GameDir::minecraft(mc_folder)).chain(instances) {
        if game.has_content_to_refresh(mc_folder)
            && let Err(error) = game.refresh_content(mc_folder)
        {
            let folder = game.root().display();
            log::warn!("{folder} doesn't have what its modpack says: {error:#}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{components::tests::pack_with, *};
    use crate::models::modpack_path;
    use serde_json::json;
    use tempfile::{TempDir, tempdir};
    #[cfg(not(target_os = "windows"))]
    use {
        super::components::tests::{component, uids},
        crate::{
            modpacks::edit::{PackChange, create_modpack, delete_modpack, update_modpack},
            test_support::{ProviderServer, game_with_packs, seed_pack_named, without_its_modpack},
        },
        httpmock::Method::GET,
    };

    fn write_instance(instances_dir: &Path, id: &str, name: &str, pack: &Value) -> PathBuf {
        let dir = instances_dir.join(id);
        std::fs::create_dir_all(dir.join("minecraft")).unwrap();
        std::fs::write(
            dir.join("instance.cfg"),
            format!("InstanceType=OneSix\nname={name}\n"),
        )
        .unwrap();
        std::fs::write(
            dir.join("mmc-pack.json"),
            serde_json::to_string_pretty(pack).unwrap(),
        )
        .unwrap();
        dir
    }

    fn setup_dirs() -> (TempDir, PathBuf, PathBuf) {
        let dir = tempdir().unwrap();
        let mc_folder = dir.path().join(".minecraft");
        let instances_dir = dir.path().join("instances");
        std::fs::create_dir_all(mc_folder.join("modpacks")).unwrap();
        std::fs::create_dir_all(&instances_dir).unwrap();
        (dir, mc_folder, instances_dir)
    }

    /// Applies a modpack of this version and loader with a loader build that is
    /// already resolved.
    fn apply(
        mc_folder: &Path,
        instance_dir: &Path,
        (name, version, mod_loader): (&str, &str, ModLoader),
        loader_version: Option<&str>,
    ) -> Result<()> {
        let pack = PackDir::open(mc_folder, name)?;
        let modpack = InstalledModpack {
            version: version.to_string(),
            mod_loader,
            ..pack.manifest_or_empty()?
        };
        link_and_sync(&pack, &modpack, instance_dir, loader_version)
    }

    #[test]
    fn instances_dir_honours_the_configured_override() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path();
        assert_eq!(instances_dir(data_dir), data_dir.join("instances"));

        std::fs::write(
            data_dir.join("prismlauncher.cfg"),
            "[General]\nApplicationTheme=dark\nInstanceDir=my instances\n",
        )
        .unwrap();
        assert_eq!(instances_dir(data_dir), data_dir.join("my instances"));

        let absolute = dir.path().join("elsewhere");
        std::fs::write(
            data_dir.join("prismlauncher.cfg"),
            // Qt escapes the backslashes of a path on Windows.
            format!("InstanceDir={}\n", absolute.display()).replace('\\', r"\\"),
        )
        .unwrap();
        assert_eq!(instances_dir(data_dir), absolute);
    }

    #[test]
    fn instances_dir_finds_a_folder_whose_backslashes_nobody_escaped() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path();
        // Only on Windows these are folders in each other.
        let by_hand = dir.path().join(r"my\games\new");
        for quote in ["", "\""] {
            let config = format!("InstanceDir={quote}{}{quote}\n", by_hand.display());
            std::fs::write(data_dir.join("prismlauncher.cfg"), config).unwrap();
            assert_ne!(instances_dir(data_dir), by_hand, "it isn't there");
            std::fs::create_dir_all(&by_hand).unwrap();
            assert_eq!(instances_dir(data_dir), by_hand);
            std::fs::remove_dir_all(&by_hand).unwrap();
        }

        // What the value means goes first.
        std::fs::create_dir_all(&by_hand).unwrap();
        let meant = dir.path().join("my games");
        std::fs::create_dir_all(&meant).unwrap();
        let config = format!("InstanceDir={}\n", meant.display()).replace('\\', r"\\");
        std::fs::write(data_dir.join("prismlauncher.cfg"), config).unwrap();
        assert_eq!(instances_dir(data_dir), meant);
    }

    #[test]
    fn list_instances_reads_names_versions_and_skips_broken_entries() {
        let (_dir, mc_folder, instances_dir) = setup_dirs();
        write_instance(
            &instances_dir,
            "zulu",
            "Anvil",
            &pack_with(json!([
                { "uid": MINECRAFT_UID, "version": "1.21.1" },
                { "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" }
            ])),
        );
        write_instance(
            &instances_dir,
            "alpha",
            "Zephyr",
            &pack_with(json!([{ "uid": MINECRAFT_UID, "version": "1.20.1" }])),
        );
        let broken = instances_dir.join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("instance.cfg"), "name=Broken\n").unwrap();
        std::fs::write(broken.join("mmc-pack.json"), "{not json").unwrap();
        write_instance(
            &instances_dir,
            "future",
            "Future",
            &json!({ "formatVersion": 2, "components": [] }),
        );
        // A folder that is not an instance at all.
        std::fs::create_dir_all(instances_dir.join("_MMC_TEMP")).unwrap();

        let instances = list_instances(&instances_dir, &mc_folder).unwrap();

        assert_eq!(
            instances
                .iter()
                .map(|instance| (instance.id.as_str(), instance.name.as_str()))
                .collect::<Vec<_>>(),
            [("zulu", "Anvil"), ("alpha", "Zephyr")]
        );
        assert_eq!(instances[0].mod_loader, ModLoader::Fabric);
        assert_eq!(instances[0].mod_loader_version.as_deref(), Some("0.16.9"));
        assert_eq!(instances[0].minecraft_version.as_deref(), Some("1.21.1"));
        assert_eq!(instances[1].mod_loader, ModLoader::Unknown);
        assert!(instances[0].applied_modpack.is_none());
    }

    #[test]
    fn list_instances_falls_back_to_the_folder_name() {
        let (_dir, mc_folder, instances_dir) = setup_dirs();
        let dir = instances_dir.join("nameless");
        std::fs::create_dir_all(dir.join("minecraft")).unwrap();
        std::fs::write(dir.join("instance.cfg"), "InstanceType=OneSix\n").unwrap();
        std::fs::write(dir.join("mmc-pack.json"), pack_with(json!([])).to_string()).unwrap();

        let instances = list_instances(&instances_dir, &mc_folder).unwrap();
        assert_eq!(instances[0].name, "nameless");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn list_instances_reads_the_applied_modpack_from_a_legacy_game_dir() {
        let (_dir, mc_folder, instances_dir) = setup_dirs();
        let instance = instances_dir.join("legacy");
        std::fs::create_dir_all(instance.join(".minecraft")).unwrap();
        std::fs::write(instance.join("instance.cfg"), "name=Legacy\n").unwrap();
        std::fs::write(
            instance.join("mmc-pack.json"),
            pack_with(json!([{ "uid": MINECRAFT_UID, "version": "1.20.1" }])).to_string(),
        )
        .unwrap();
        let modpack_dir = modpack_path(&mc_folder, "alpha");
        std::fs::create_dir_all(&modpack_dir).unwrap();
        std::os::unix::fs::symlink(&modpack_dir, instance.join(".minecraft").join("mods")).unwrap();

        let instances = list_instances(&instances_dir, &mc_folder).unwrap();
        assert_eq!(instances[0].applied_modpack.as_deref(), Some("alpha"));
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn apply_and_detach_link_and_restore_the_instance_mods_folder() {
        let (_dir, mc_folder, instances_dir) = setup_dirs();
        let instance = write_instance(
            &instances_dir,
            "alpha",
            "Alpha",
            &pack_with(json!([
                { "uid": MINECRAFT_UID, "version": "1.20.1" },
                { "uid": "org.lwjgl3", "version": "3.3.2", "dependencyOnly": true }
            ])),
        );
        let modpack_dir = modpack_path(&mc_folder, "pack");
        std::fs::create_dir_all(&modpack_dir).unwrap();
        let mods_path = instance.join("minecraft").join("mods");
        std::fs::create_dir_all(&mods_path).unwrap();
        std::fs::write(mods_path.join("loose.jar"), "jar").unwrap();

        apply(
            &mc_folder,
            &instances_dir.join("alpha"),
            ("pack", "1.21.1", ModLoader::Fabric),
            Some("0.16.9"),
        )
        .unwrap();

        assert!(mods_path.is_symlink());
        assert_eq!(mods_path.read_link().unwrap(), modpack_dir);
        let backup = std::fs::read_dir(instance.join("minecraft"))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("mods-backup-")
            })
            .expect("the real mods folder should be backed up");
        assert!(backup.path().join("loose.jar").exists());

        let pack: Value =
            serde_json::from_slice(&std::fs::read(instance.join("mmc-pack.json")).unwrap())
                .unwrap();
        assert_eq!(uids(&pack), [MINECRAFT_UID, "net.fabricmc.fabric-loader"]);
        assert_eq!(component(&pack, MINECRAFT_UID)["version"], "1.21.1");
        assert_eq!(
            list_instances(&instances_dir, &mc_folder).unwrap()[0]
                .applied_modpack
                .as_deref(),
            Some("pack")
        );

        detach_instance(&mc_folder, &instance).unwrap();
        assert!(!mods_path.is_symlink());
        assert!(mods_path.join("loose.jar").exists());
        assert!(!backup.path().exists());
        assert!(modpack_dir.is_dir());
        // Detaching twice must converge on the same state.
        detach_instance(&mc_folder, &instance).unwrap();
        assert!(mods_path.is_dir());
    }

    #[test]
    fn a_failed_apply_leaves_the_instance_untouched() {
        let (_dir, mc_folder, instances_dir) = setup_dirs();
        let instance = write_instance(
            &instances_dir,
            "alpha",
            "Alpha",
            &pack_with(json!([
                { "uid": MINECRAFT_UID, "version": "1.20.1", "important": true }
            ])),
        );
        std::fs::create_dir_all(modpack_path(&mc_folder, "pack")).unwrap();
        let manifest_before = std::fs::read(instance.join("mmc-pack.json")).unwrap();

        // Forge needs a build for the new Minecraft version and none was resolved.
        assert!(
            apply(
                &mc_folder,
                &instances_dir.join("alpha"),
                ("pack", "1.21.1", ModLoader::Forge),
                None,
            )
            .is_err()
        );

        assert_eq!(
            std::fs::read(instance.join("mmc-pack.json")).unwrap(),
            manifest_before
        );
        assert!(!instance.join("minecraft").join("mods").exists());
    }

    #[test]
    fn the_manifest_an_instance_came_with_is_saved_once_and_restored() {
        let (_dir, _mc_folder, instances_dir) = setup_dirs();
        let instance = write_instance(
            &instances_dir,
            "alpha",
            "Alpha",
            &pack_with(json!([{ "uid": MINECRAFT_UID, "version": "1.20.1" }])),
        );
        let manifest = instance.join(PACK_MANIFEST);
        let original = std::fs::read(&manifest).unwrap();

        back_up_pack_manifest(&instance).unwrap();
        std::fs::write(&manifest, pack_with(json!([])).to_string()).unwrap();
        // Moving to a second modpack must not overwrite the instance's own.
        back_up_pack_manifest(&instance).unwrap();
        assert_eq!(
            std::fs::read(instance.join(PACK_MANIFEST_BACKUP)).unwrap(),
            original
        );

        restore_pack_manifest(&instance).unwrap();
        assert_eq!(std::fs::read(&manifest).unwrap(), original);
        assert!(!instance.join(PACK_MANIFEST_BACKUP).exists());

        // Nothing was saved, so the manifest on disk is the instance's own.
        std::fs::write(&manifest, pack_with(json!([])).to_string()).unwrap();
        restore_pack_manifest(&instance).unwrap();
        assert_ne!(std::fs::read(&manifest).unwrap(), original);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn unlinking_restores_the_components_the_instance_came_with() {
        let (_dir, mc_folder, instances_dir) = setup_dirs();
        let instance = write_instance(
            &instances_dir,
            "alpha",
            "Alpha",
            &pack_with(json!([
                { "uid": MINECRAFT_UID, "version": "1.20.1", "important": true },
                { "uid": "net.minecraftforge", "version": "47.2.0" }
            ])),
        );
        std::fs::create_dir_all(modpack_path(&mc_folder, "pack")).unwrap();
        std::fs::create_dir_all(modpack_path(&mc_folder, "other")).unwrap();
        let manifest = instance.join(PACK_MANIFEST);
        let original = std::fs::read(&manifest).unwrap();

        apply(
            &mc_folder,
            &instances_dir.join("alpha"),
            ("pack", "1.21.1", ModLoader::Fabric),
            Some("0.16.9"),
        )
        .unwrap();
        assert!(instance.join(PACK_MANIFEST_BACKUP).is_file());
        apply(
            &mc_folder,
            &instances_dir.join("alpha"),
            ("other", "1.20.1", ModLoader::NeoForge),
            Some("47.1.0"),
        )
        .unwrap();

        detach_instance(&mc_folder, &instance).unwrap();

        assert_eq!(std::fs::read(&manifest).unwrap(), original);
        assert!(!instance.join(PACK_MANIFEST_BACKUP).exists());
    }

    /// Something is in the way of its shaders.
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_modpack_whose_files_cant_be_put_there_is_applied_all_the_same() {
        let (_dir, mc_folder, instances_dir) = setup_dirs();
        let own = pack_with(json!([
            { "uid": MINECRAFT_UID, "version": "1.20.1", "important": true },
            { "uid": "net.minecraftforge", "version": "47.2.0" }
        ]));
        let instance = write_instance(&instances_dir, "alpha", "Alpha", &own);
        let game = GameDir::prism(&instance);
        std::fs::write(game.root().join("shaderpacks"), "").unwrap();
        let shader = [("shaderpacks/Glow.zip", "glow")];
        seed_pack_named(&mc_folder, "pack", Vec::new(), &shader);
        let manifest = instance.join(PACK_MANIFEST);
        let original = std::fs::read(&manifest).unwrap();

        let pack = ("pack", "1.21.1", ModLoader::Fabric);
        apply(&mc_folder, &instance, pack, Some("0.16.9")).unwrap();
        let version = || {
            let instances = list_instances(&instances_dir, &mc_folder).unwrap();
            instances[0].minecraft_version.clone().unwrap()
        };
        assert_eq!(version(), "1.21.1");
        let missing = || game.absent_content(&mc_folder).unwrap().missing;
        assert_eq!(missing()[0].to_string(), "shaderpacks/Glow.zip");

        let change = PackChange {
            name: Some("renamed".to_string()),
            version: Some("1.21.4".to_string()),
            ..Default::default()
        };
        update_modpack(&mc_folder, Some(&instances_dir), "pack", change).unwrap();
        let of_minecraft = || GameDir::minecraft(&mc_folder).applied_pack(&mc_folder);
        assert_eq!(of_minecraft(), None);
        assert_eq!(game.applied_pack(&mc_folder).as_deref(), Some("renamed"));

        detach_instance(&mc_folder, &instance).unwrap();
        assert_eq!(std::fs::read(&manifest).unwrap(), original);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn games_with_the_same_folder_all_have_what_is_applied_to_them() {
        let (dir, mc_folder, instances_dir) = setup_dirs();
        let shared = dir.path().join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        let components = pack_with(json!([{ "uid": MINECRAFT_UID, "version": "1.21.1" }]));
        let instance = write_instance(&instances_dir, "alpha", "Alpha", &components);
        for root in [&mc_folder, &instance.join("minecraft")] {
            std::os::unix::fs::symlink(&shared, root.join("resourcepacks")).unwrap();
        }
        game_with_packs(&mc_folder, &[("Look.zip", "look")]);
        let pack = ("of-game", "1.21.1", ModLoader::Unknown);
        apply(&mc_folder, &instance, pack, None).unwrap();

        // The first one's, which it takes along.
        assert!(without_its_modpack(&mc_folder).is_empty());
        settle_content(&mc_folder, Some(&instances_dir)).unwrap();
        assert!(shared.join("Look.zip").exists());
        detach_instance(&mc_folder, &instance).unwrap();
        assert!(!shared.join("Look.zip").exists());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn an_apply_that_changes_no_components_saves_no_manifest() {
        let (_dir, mc_folder, instances_dir) = setup_dirs();
        let instance = write_instance(
            &instances_dir,
            "alpha",
            "Alpha",
            &pack_with(json!([
                { "uid": MINECRAFT_UID, "version": "1.21.1", "important": true },
                { "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" }
            ])),
        );
        std::fs::create_dir_all(modpack_path(&mc_folder, "pack")).unwrap();

        apply(
            &mc_folder,
            &instances_dir.join("alpha"),
            ("pack", "1.21.1", ModLoader::Fabric),
            None,
        )
        .unwrap();

        assert!(!instance.join(PACK_MANIFEST_BACKUP).exists());
        assert!(instance.join("minecraft").join("mods").is_symlink());
    }

    #[test]
    fn detaching_gives_back_a_backup_a_failed_link_left_behind() {
        let (_dir, mc_folder, instances_dir) = setup_dirs();
        let instance = write_instance(
            &instances_dir,
            "alpha",
            "Alpha",
            &pack_with(json!([{ "uid": MINECRAFT_UID, "version": "1.21.1" }])),
        );
        let game_folder = instance.join("minecraft");
        let backup = game_folder.join("mods-backup-20260101-000000");
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::write(backup.join("loose.jar"), "jar").unwrap();

        detach_instance(&mc_folder, &instance).unwrap();

        let mods_path = game_folder.join("mods");
        assert!(mods_path.join("loose.jar").exists());
        assert!(!backup.exists());

        // A real `mods` folder is the instance's own and is left as it is.
        std::fs::write(mods_path.join("second.jar"), "jar").unwrap();
        detach_instance(&mc_folder, &instance).unwrap();
        assert!(mods_path.join("second.jar").exists());
    }

    #[test]
    fn detaching_an_instance_that_was_never_launched_does_nothing() {
        let (_dir, mc_folder, instances_dir) = setup_dirs();
        let instance = write_instance(
            &instances_dir,
            "alpha",
            "Alpha",
            &pack_with(json!([{ "uid": MINECRAFT_UID, "version": "1.21.1" }])),
        );
        std::fs::remove_dir_all(instance.join("minecraft")).unwrap();

        detach_instance(&mc_folder, &instance).unwrap();

        assert!(!instance.join("minecraft").exists());
    }

    /// An instance that "pack" is applied to.
    #[cfg(not(target_os = "windows"))]
    fn setup_applied_pack() -> (TempDir, PathBuf, PathBuf, PathBuf) {
        let (dir, mc_folder, instances_dir) = setup_dirs();
        std::fs::create_dir_all(modpack_path(&mc_folder, "pack")).unwrap();
        let components = pack_with(json!([{ "uid": MINECRAFT_UID, "version": "1.21.1" }]));
        let instance = write_instance(&instances_dir, "alpha", "Alpha", &components);
        let pack = ("pack", "1.21.1", ModLoader::Unknown);
        apply(&mc_folder, &instance, pack, None).unwrap();
        (dir, mc_folder, instances_dir, instance)
    }

    #[cfg(not(target_os = "windows"))]
    fn rename_pack(mc_folder: &Path, instances_dir: &Path) -> Result<()> {
        let change = PackChange {
            name: Some("renamed".to_string()),
            ..Default::default()
        };
        update_modpack(mc_folder, Some(instances_dir), "pack", change)
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_renamed_modpack_keeps_its_instances_and_their_components() {
        let (_dir, mc_folder, instances_dir, instance) = setup_applied_pack();
        let components = std::fs::read(instance.join(PACK_MANIFEST)).unwrap();

        rename_pack(&mc_folder, &instances_dir).unwrap();

        assert_eq!(
            list_instances(&instances_dir, &mc_folder).unwrap()[0]
                .applied_modpack
                .as_deref(),
            Some("renamed")
        );
        assert_eq!(
            std::fs::read(instance.join(PACK_MANIFEST)).unwrap(),
            components
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_renamed_or_deleted_modpack_takes_an_instance_with_damaged_components_along() {
        let (_dir, mc_folder, instances_dir, instance) = setup_applied_pack();
        std::fs::write(instance.join(PACK_MANIFEST), "{not json").unwrap();
        let mods = instance.join("minecraft").join("mods");

        rename_pack(&mc_folder, &instances_dir).unwrap();
        assert_eq!(
            mods.read_link().unwrap(),
            modpack_path(&mc_folder, "renamed")
        );

        delete_modpack(
            &mc_folder,
            Some(&instances_dir),
            "renamed",
            Default::default(),
        )
        .unwrap();
        assert!(mods.is_dir() && !mods.is_symlink());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn an_instance_that_cannot_be_changed_stops_neither_a_rename_nor_a_delete() {
        use std::os::unix::fs::PermissionsExt;

        let delete_pack = |mc_folder: &Path, dir: &Path| {
            delete_modpack(mc_folder, Some(dir), "pack", Default::default()).map(|_| ())
        };
        for change in [rename_pack, delete_pack] {
            let (_dir, mc_folder, instances_dir, instance) = setup_applied_pack();
            let set_mode = |mode| {
                let permissions = std::fs::Permissions::from_mode(mode);
                std::fs::set_permissions(instance.join("minecraft"), permissions).unwrap();
            };

            set_mode(0o555);
            let changed = change(&mc_folder, &instances_dir);
            set_mode(0o755);

            changed.unwrap();
            assert!(!modpack_path(&mc_folder, "pack").exists());
            assert!(instance.join("minecraft").join("mods").is_symlink());
        }
    }

    #[test]
    fn resolving_an_instance_rejects_unknown_and_unsafe_ids() {
        let (_dir, _mc_folder, instances_dir) = setup_dirs();
        write_instance(
            &instances_dir,
            "alpha",
            "Alpha",
            &pack_with(json!([{ "uid": MINECRAFT_UID, "version": "1.21.1" }])),
        );

        assert_eq!(
            resolve_instance_dir(&instances_dir, "alpha").unwrap(),
            instances_dir.join("alpha")
        );
        for id in ["ghost", "../escape", "", "a/b"] {
            assert!(resolve_instance_dir(&instances_dir, id).is_err(), "{id:?}");
        }
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_modpacks_game_dirs_are_every_place_it_is_applied() {
        let (_dir, mc_folder, instances_dir) = setup_dirs();
        std::fs::create_dir_all(modpack_path(&mc_folder, "pack")).unwrap();
        for (id, name) in [("alpha", "Alpha"), ("beta", "Beta")] {
            write_instance(
                &instances_dir,
                id,
                name,
                &pack_with(json!([{ "uid": MINECRAFT_UID, "version": "1.21.1" }])),
            );
        }
        let minecraft = GameDir::minecraft(&mc_folder);
        let alpha = GameDir::prism(&instances_dir.join("alpha"));
        let dirs_of = |modpack| game_dirs_of(&mc_folder, Some(&instances_dir), modpack);

        assert_eq!(dirs_of("pack"), []);

        apply(
            &mc_folder,
            &instances_dir.join("alpha"),
            ("pack", "1.21.1", ModLoader::Fabric),
            Some("0.16.9"),
        )
        .unwrap();
        assert_eq!(dirs_of("pack"), [alpha.clone()]);

        crate::modpacks::apply_modpack(&mc_folder, "pack").unwrap();
        assert_eq!(dirs_of("pack"), [minecraft.clone(), alpha]);
        assert_eq!(dirs_of("other"), []);
        assert_eq!(game_dirs_of(&mc_folder, None, "pack"), [minecraft]);
    }

    #[test]
    fn find_data_dir_prefers_an_existing_override() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("Prism");
        std::fs::create_dir_all(data_dir.join("instances")).unwrap();

        assert_eq!(find_data_dir(Some(data_dir.clone())), Some(data_dir));
        assert_eq!(find_data_dir(Some(dir.path().join("missing"))), None);
    }

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn applying_moves_an_instance_to_the_version_and_loader_the_modpack_has_now() {
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.method(GET).path("/v1/net.neoforged/index.json");
            then.status(200).json_body(json!({
                "versions": [{
                    "version": "21.1.251",
                    "releaseTime": "2026-09-18T16:17:21+00:00",
                    "requires": [{ "uid": MINECRAFT_UID, "equals": "1.21.1" }]
                }]
            }));
        });
        let (_dir, mc_folder, instances_dir) = setup_dirs();
        let components = pack_with(json!([
            { "uid": MINECRAFT_UID, "version": "1.20.1" },
            { "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" }
        ]));
        let instance = write_instance(&instances_dir, "alpha", "Alpha", &components);
        create_modpack(&mc_folder, "pack", "1.21.1", ModLoader::NeoForge).unwrap();
        let pack = PackDir::open(&mc_folder, "pack").unwrap();

        apply_modpack_to_instance(&pack, &instance).await.unwrap();

        let instances = list_instances(&instances_dir, &mc_folder).unwrap();
        assert_eq!(instances[0].applied_modpack.as_deref(), Some("pack"));
        assert_eq!(instances[0].minecraft_version.as_deref(), Some("1.21.1"));
        assert_eq!(instances[0].mod_loader, ModLoader::NeoForge);
        assert_eq!(instances[0].mod_loader_version.as_deref(), Some("21.1.251"));
    }
}
