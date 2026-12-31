use std::{fs, io::Write as _, path::Path};

use quadrant_core::{entries::icons::Icons, identify::FileKind, models::ModLoader};
use zip::{ZipWriter, write::SimpleFileOptions};

use super::*;
use crate::testing::{Folders, PACK};

fn zip_file(path: PathBuf, files: &[(&str, &str)]) -> PathBuf {
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    for (name, text) in files {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    path
}

/// A `.mrpack` that brings its only mod and a setting along, so that no
/// provider is asked.
fn write_pack(folder: &Path) -> PathBuf {
    let index = serde_json::json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1.3", "name": "Big pack",
        "files": [], "dependencies": { "minecraft": "1.20.1", "fabric-loader": "0.16.10" },
    });
    let files = [
        ("modrinth.index.json", index.to_string()),
        ("overrides/mods/own.jar", "own".to_string()),
        ("overrides/config/own.toml", "a = 1".to_string()),
    ];
    let files: Vec<_> = files
        .iter()
        .map(|(name, text)| (*name, text.as_str()))
        .collect();
    zip_file(folder.join("big.mrpack"), &files)
}

async fn import(host: &QuadrantHost, folder: &Path) -> MadePack {
    let pack = host.read_pack_file(write_pack(folder)).await.unwrap();
    let import = PackImport {
        name: host.free_pack_name(&pack.name).unwrap(),
        pack,
        turn_on_optional: false,
        icon: Some("https://cdn.modrinth.com/big.png".into()),
    };
    host.import_modpack(import, Some(1024)).await.unwrap()
}

#[tokio::test]
async fn without_the_launcher_an_import_is_a_modpack_alone() {
    let folders = Folders::new();
    let host = folders.host_with(&[]);
    let made = import(&host, folders.path()).await;
    assert_eq!(made.instance, None);
    assert_eq!(
        (made.pack.name.as_str(), made.pack.left_out),
        ("Big pack", 1)
    );
    let packs = host.get_modpacks(true).await.unwrap();
    let pack = packs.iter().find(|pack| pack.name == "Big pack").unwrap();
    assert_eq!(
        (pack.version.as_str(), pack.mod_loader),
        ("1.20.1", ModLoader::Fabric)
    );
    assert!(pack.unknown_mods, "own.jar is there");
    let icons = Icons::read(&host.config_values().unwrap());
    let icon = icons.of(&EntryKey::pack("Big pack"));
    assert_eq!(
        icon.website.as_deref(),
        Some("https://cdn.modrinth.com/big.png")
    );
}

/// A modpack is everybody's, an instance needs somebody signed in.
#[cfg(feature = "launcher")]
#[tokio::test]
async fn without_a_quadrant_id_an_import_is_a_modpack_alone() {
    use crate::launcher::gate::FeaturesOf;

    let folders = Folders::new();
    let host = folders.host_with(&[]);
    let all = ["launcher".to_string()];
    host.launcher()
        .keep_answer(FeaturesOf::All, None, 0, &all, || true)
        .unwrap();
    let host = folders.host_with(&[]);
    assert_eq!(host.launcher().access(), LauncherAccess::NeedsQuadrantId);
    let made = import(&host, folders.path()).await;
    assert_eq!((made.instance, made.pack.left_out), (None, 1));
}

#[cfg(feature = "launcher")]
#[tokio::test]
async fn an_import_gets_an_instance_with_its_version_loader_and_settings() {
    use quadrant_core::launcher::instance::LoaderVersion;

    let folders = Folders::new();
    let host = folders.host();
    let made = import(&host, folders.path()).await;
    let id = made.instance.unwrap();
    assert_eq!(made.pack.left_out, 0);
    let info = host.launcher().get(&id).unwrap();
    assert_eq!(info.modpack.as_deref(), Some("Big pack"));
    assert_eq!(info.instance.minecraft_version, "1.20.1");
    assert_eq!(info.instance.options.max_memory, Some(1024));
    let loader = info.instance.loader.as_ref().unwrap();
    assert_eq!(loader.kind, ModLoader::Fabric);
    let version = "0.16.10".to_string();
    assert_eq!(loader.version, LoaderVersion::Exact { version });

    let (game, version) = host.launcher().game_to_export("Big pack").unwrap().unwrap();
    assert_eq!(version.as_deref(), Some("0.16.10"));
    let setting = game.root().join("config/own.toml");
    assert_eq!(fs::read_to_string(setting).unwrap(), "a = 1");
}

/// The second import finds its name taken, after its instance was prepared.
#[cfg(feature = "launcher")]
#[tokio::test]
async fn a_failed_import_leaves_no_instance() {
    let folders = Folders::new();
    let host = folders.host();
    let pack = host
        .read_pack_file(write_pack(folders.path()))
        .await
        .unwrap();
    let import = PackImport {
        pack,
        name: PACK.to_string(),
        turn_on_optional: false,
        icon: Some("https://cdn.modrinth.com/big.png".into()),
    };
    assert!(host.import_modpack(import, None).await.is_err());
    assert!(host.launcher().list().unwrap().instances.is_empty());
}

#[tokio::test]
async fn resource_packs_go_into_the_modpack_and_other_files_nowhere() {
    let folders = Folders::new();
    let host = folders.host_with(&[]);
    let files = [("pack.mcmeta", "{}"), ("assets/minecraft/a.png", "")];
    let look = zip_file(folders.path().join("Look.zip"), &files);
    let notes = folders.path().join("notes.txt");
    fs::write(&notes, "text").unwrap();

    // Nobody is asked, since no provider is on.
    folders.set(&quadrant_core::settings::CURSEFORGE, false);
    folders.set(&quadrant_core::settings::MODRINTH, false);
    let paths = vec![look, notes];
    let found = host.look_at_files(paths, Some(PACK), None).await.unwrap();
    let kinds: Vec<_> = found.iter().map(|file| file.kind).collect();
    assert_eq!(kinds, [FileKind::ResourcePack, FileKind::Unknown]);
    let added = host.add_files(found, Some(PACK), None).await.unwrap();
    assert_eq!(
        added[0].result.as_ref().unwrap().file_name,
        "resourcepacks/Look.zip"
    );
    assert!(added[1].result.is_err());
    assert!(
        folders
            .mc_folder
            .join("modpacks/pack/resourcepacks/Look.zip")
            .is_file()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn an_export_has_nothing_of_a_game_that_does_not_play_the_modpack() {
    let folders = Folders::new();
    folders.write_pack(&[]);
    // Its export asks nobody for the version of a loader.
    let manifest = folders.pack_file("modConfigV2.json");
    let vanilla = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, vanilla.replace("Fabric", "Unknown")).unwrap();
    let game = &folders.mc_folder;
    fs::create_dir_all(game.join("config")).unwrap();
    fs::write(game.join("config/other.toml"), "token = 1").unwrap();
    for features in [&["launcher"][..], &[]] {
        let host = folders.host_with(features);
        let other = host.create_modpack("other".into(), "1.21.1".into(), ModLoader::Fabric);
        let _ = other.await;
        let settings = async || {
            let plan = host.plan_export(PACK, ExportFormat::Modrinth).await;
            plan.unwrap().settings
        };
        host.frontend_apply_modpack("other".into()).unwrap();
        assert_eq!(settings().await, 0);
        host.frontend_apply_modpack(PACK.into()).unwrap();
        assert_eq!(settings().await, 1);
    }
}
