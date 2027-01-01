use std::path::PathBuf;

use httpmock::{
    Method::{GET, POST},
    MockServer,
};
use serde_json::{Value, json};

use super::*;
use crate::{
    fs::{Hashes, sha512_hex},
    identify::MODRINTH_INDEX,
    install::modpack::install_modpack,
    models::{ModLoader, ModType},
    modpacks::{
        duplicate::duplicate_modpack,
        edit::{PackChange, create_modpack, delete_modpack, restore_modpack, update_modpack},
        export::{Extras, export_modpack_to},
    },
    test_support::{
        CollectingEvents, MemorySettings, ProviderServer, content, hashed, online_mod,
        read_manifest, seed_pack, set_cache_dir, setup_mc_folder, zip_of,
    },
};

#[cfg(feature = "curseforge")]
mod curseforge;

fn import_of(file: &Path, name: &str) -> PackImport {
    PackImport {
        pack: PackFile::read(file).unwrap(),
        name: name.to_string(),
        turn_on_optional: false,
        icon: None,
    }
}

/// The names in a folder, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// A Modrinth server without any project, which has the files at `/data/…`.
async fn modrinth(known: Value) -> ProviderServer {
    let server = ProviderServer::start().await;
    server.mock(|when, then| {
        when.method(POST).path("/v2/version_files");
        then.status(200).json_body(known);
    });
    server
}

fn write_zip(dir: &Path, files: &[(&str, &[u8])]) -> PathBuf {
    let path = dir.join("pack.zip");
    std::fs::write(&path, zip_of(files)).unwrap();
    path
}

/// A `.mrpack` of one mod, whose overrides have a folder of their own for the
/// player's computer.
fn modrinth_pack(dir: &Path, server: &MockServer, sha512: &str) -> PathBuf {
    server.mock(|when, then| {
        when.method(GET).path("/v2/projects");
        then.status(200).json_body(json!([]));
    });
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Fast",
        "files": [{
            "path": "mods/nowhere.jar",
            "hashes": {"sha1": Hashes::of(b"nowhere").sha1, "sha512": sha512},
            "downloads": ["https://evil.example/nowhere.jar"], "fileSize": 7
        }, {
            "path": "resourcepacks/Look.zip",
            "hashes": {"sha1": Hashes::of(b"look").sha1, "sha512": sha512_hex(b"look")},
            "downloads": ["https://evil.example/Look.zip"], "fileSize": 4
        }],
        "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.0"}
    });
    write_zip(
        dir,
        &[
            (MODRINTH_INDEX, index.to_string().as_bytes()),
            ("overrides/config/a.toml", b"server"),
            ("client-overrides/config/a.toml", b"client"),
            ("overrides/mods/own.jar", b"own"),
            ("overrides/shaderpacks/Glow.zip", b"glow"),
            ("server-overrides/server.properties", b"x"),
        ],
    )
}

#[tokio::test]
async fn a_modrinth_pack_takes_the_overrides_of_the_player_last() {
    let _cache = set_cache_dir();
    let server = modrinth(json!({})).await;
    let (dir, mc_folder) = setup_mc_folder();
    let file = modrinth_pack(dir.path(), &server, "00");
    let game = dir.path().join("game");
    std::fs::create_dir(&game).unwrap();
    let imported = import_modpack(
        &mc_folder,
        import_of(&file, "Fast"),
        Some(&game),
        &MemorySettings::default(),
        &CollectingEvents::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read(game.join("config/a.toml")).unwrap(),
        b"client"
    );
    assert_eq!(names(&game), ["config"]);
    // Nobody vouches for the site, so the file is the player's to find.
    assert_eq!(imported.missing[0].file_name, "nowhere.jar");
    assert_eq!(imported.missing[0].page, None);
    assert_eq!(imported.missing[1].file_name, "Look.zip");
    assert_eq!(missing_files::count(&mc_folder, "Fast").unwrap(), 2);
    let pack = mc_folder.join("modpacks/Fast");
    assert_eq!(names(&pack.join("shaderpacks")), ["Glow.zip"]);
}

/// The user agreed to what the first file had.
#[tokio::test]
async fn a_file_that_changed_since_it_was_read_is_not_imported() {
    let server = modrinth(json!({})).await;
    let (dir, mc_folder) = setup_mc_folder();
    let file = modrinth_pack(dir.path(), &server, "00");
    let import = import_of(&file, "Fast");
    write_zip(
        dir.path(),
        &[("overrides/mods/other.jar", b"nobody was asked about it")],
    );
    let error = import_modpack(
        &mc_folder,
        import,
        None,
        &MemorySettings::default(),
        &CollectingEvents::default(),
    )
    .await
    .unwrap_err();
    let code = ErrorCode::classify(&error);
    assert_eq!(code, Some(ErrorCode::LocalFileChanged));
    assert_eq!(names(&mc_folder.join("modpacks")), [".modpacks.lock"]);
}

#[tokio::test]
async fn an_import_never_touches_a_pack_that_is_there() {
    let server = modrinth(json!({})).await;
    let (dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, vec![], &[("own.jar", "mine")]);
    let file = modrinth_pack(dir.path(), &server, "00");
    let error = import_modpack(
        &mc_folder,
        import_of(&file, "alpha"),
        None,
        &MemorySettings::default(),
        &CollectingEvents::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(ErrorCode::classify(&error), Some(ErrorCode::ModpackExists));
    let own = mc_folder.join("modpacks/alpha/own.jar");
    assert_eq!(std::fs::read(own).unwrap(), b"mine");
    assert_eq!(free_pack_name(&mc_folder, "ALPHA").unwrap(), "ALPHA 2");
    assert_eq!(free_pack_name(&mc_folder, " a/b: ").unwrap(), "ab");
    assert_eq!(free_pack_name(&mc_folder, "...").unwrap(), "Modpack");
    assert_eq!(free_pack_name(&mc_folder, "NUL").unwrap(), "Modpack");
}

/// One that found another at the end would have been for nothing.
#[tokio::test]
async fn an_import_has_its_name_from_the_start() {
    let server = modrinth(json!({})).await;
    let (dir, mc_folder) = setup_mc_folder();
    let file = modrinth_pack(dir.path(), &server, "00");
    let (settings, events) = (MemorySettings::default(), CollectingEvents::default());
    let import = |name: &str| {
        let import = import_of(&file, name);
        import_modpack(&mc_folder, import, None, &settings, &events)
    };
    let code = |result: Result<()>| ErrorCode::classify(&result.unwrap_err());
    let create = |name: &str| create_modpack(&mc_folder, name, "1.21.1", ModLoader::Fabric);
    create("Fast").unwrap();
    let deleted = delete_modpack(&mc_folder, None, "Fast", Default::default()).unwrap();
    create("Other").unwrap();

    let mut first = Box::pin(import("Fast"));
    assert!(futures::poll!(first.as_mut()).is_pending());
    assert_eq!(free_pack_name(&mc_folder, "fast").unwrap(), "fast 2");
    import("Fast 2").await.unwrap();
    let taken = Some(ErrorCode::ModpackExists);
    assert_eq!(code(import("Fast").await.map(drop)), taken);
    assert_eq!(code(create("fast")), taken);
    assert_eq!(code(duplicate_modpack(&mc_folder, "Other", "Fast")), taken);
    let renamed = PackChange {
        name: Some("Fast".to_string()),
        ..Default::default()
    };
    let renamed = update_modpack(&mc_folder, None, "Other", renamed);
    assert_eq!(code(renamed), taken);
    let shared = PackDir::at(&mc_folder, "Fast").empty_manifest();
    let installed = install_modpack(&mc_folder, shared, &settings, &events).await;
    assert_eq!(code(installed), taken);
    let restored = restore_modpack(&mc_folder, &deleted.id).unwrap();
    assert_eq!(restored.name, "Fast (2)");
    assert_eq!(first.await.unwrap().name, "Fast");

    let mut given_up = Box::pin(import("Slow"));
    assert!(futures::poll!(given_up.as_mut()).is_pending());
    drop(given_up);
    create("Slow").unwrap();
}

#[tokio::test]
async fn an_archive_that_leaves_its_folder_is_refused_as_a_whole() {
    let server = modrinth(json!({})).await;
    let (dir, mc_folder) = setup_mc_folder();
    server.mock(|when, then| {
        when.method(GET).path("/v2/projects");
        then.status(200).json_body(json!([]));
    });
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Evil",
        "files": [], "dependencies": {"minecraft": "1.21.1"}
    });
    let file = write_zip(
        dir.path(),
        &[
            (MODRINTH_INDEX, index.to_string().as_bytes()),
            ("overrides/mods/own.jar", b"own"),
            ("overrides/../../../../evil.txt", b"evil"),
        ],
    );
    let game = dir.path().join("a/b/c/game");
    std::fs::create_dir_all(&game).unwrap();
    let error = import_modpack(
        &mc_folder,
        import_of(&file, "Evil"),
        Some(&game),
        &MemorySettings::default(),
        &CollectingEvents::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(ErrorCode::classify(&error), Some(ErrorCode::UnsafeArchive));
    assert!(!mc_folder.join("modpacks/Evil").exists());
}

#[tokio::test]
async fn an_export_of_quadrant_comes_back_with_what_is_what_it_says() {
    let _cache = set_cache_dir();
    let (dir, mc_folder) = setup_mc_folder();
    // CurseForge doesn't answer, and none of the mods is from there.
    let _server = modrinth(json!({})).await;
    let gone = InstalledMod {
        name: "Gone".to_string(),
        sha512: Some(sha512_hex(b"link")),
        ..InstalledMod::minimal(
            "link".to_string(),
            ModSource::Online,
            "https://a.example/link.jar".to_string(),
        )
    };
    let faked = InstalledMod {
        name: "Faked".to_string(),
        ..InstalledMod::minimal(
            "ABCD".to_string(),
            ModSource::Modrinth,
            "https://cdn.modrinth.com/data/ABCD/versions/1/faked.jar".to_string(),
        )
    };
    let brought = |mod_type, file: &str, bytes: &[u8]| InstalledMod {
        sha512: Some(sha512_hex(bytes)),
        ..content(mod_type, file)
    };
    let manifest = json!({
        "modConfigVersion": "2", "name": "Mine", "version": "1.21.1", "modLoader": "Fabric",
        "mods": [
            gone,
            faked,
            brought(ModType::ResourcePack, "Look.zip", b"look"),
            brought(ModType::ShaderPack, "Glow.zip", b"glow")
        ]
    });
    let file = write_zip(
        dir.path(),
        &[
            ("modConfigV2.json", manifest.to_string().as_bytes()),
            ("link.jar", b"link"),
            ("faked.jar", b"not what Modrinth has"),
            ("own.jar", b"own"),
            // As an older version put it into the archive.
            ("Look.zip", b"look"),
            ("shaderpacks/Glow.zip", b"glow"),
            ("shaderpacks/Own.zip", b"own"),
            ("shaderpacks/notes.txt", b"notes"),
            ("config/a.toml", b"a"),
        ],
    );
    import_modpack(
        &mc_folder,
        import_of(&file, "Mine"),
        None,
        &MemorySettings::default(),
        &CollectingEvents::default(),
    )
    .await
    .unwrap();
    let pack = mc_folder.join("modpacks/Mine");
    assert_eq!(
        names(&pack),
        [
            "faked.jar",
            "link.jar",
            "modConfigV2.json",
            "own.jar",
            "resourcepacks",
            "shaderpacks"
        ]
    );
    assert_eq!(names(&pack.join("resourcepacks")), ["Look.zip"]);
    assert_eq!(names(&pack.join("shaderpacks")), ["Glow.zip", "Own.zip"]);
    let listed = read_manifest(&mc_folder, "Mine").mods;
    let listed: Vec<_> = listed.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(
        listed,
        ["Gone", "Look.zip", "Glow.zip"],
        "the file isn't the one of that project"
    );
}

#[tokio::test]
async fn a_mod_that_was_off_in_an_export_comes_back_off_without_a_download() {
    let (dir, mc_folder) = setup_mc_folder();
    let _server = modrinth(json!({})).await;
    // Nothing answers there.
    let entry = |name: &str| {
        let url = format!("http://127.0.0.1:9/{name}.jar");
        hashed(online_mod(name, url), name.as_bytes())
    };
    seed_pack(
        &mc_folder,
        vec![entry("on"), entry("off")],
        &[("on.jar", "on"), ("off.jar.disabled", "off")],
    );
    let file = dir.path().join("alpha.zip");
    let events = CollectingEvents::default();
    export_modpack_to(
        &mc_folder,
        "alpha",
        &file,
        Extras {
            off: true,
            server: true,
        },
        &GiveUp::default(),
        &events,
    )
    .unwrap();

    import_modpack(
        &mc_folder,
        import_of(&file, "Again"),
        None,
        &MemorySettings::default(),
        &events,
    )
    .await
    .unwrap();

    assert_eq!(
        names(&mc_folder.join("modpacks/Again")),
        ["modConfigV2.json", "off.jar.disabled", "on.jar"]
    );
    let listed = read_manifest(&mc_folder, "Again").mods;
    let listed: Vec<_> = listed.iter().map(|it| it.id.as_str()).collect();
    assert_eq!(listed, ["on", "off"]);
}
