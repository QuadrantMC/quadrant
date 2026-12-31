use httpmock::{
    Method::{GET, POST},
    MockServer,
};
use serde_json::{Value, json};

use super::*;
use crate::{
    fs::{Hashes, sha512_hex},
    identify::{CURSEFORGE_MANIFEST, MODRINTH_INDEX},
    test_support::{
        CollectingEvents, MemorySettings, ProviderServer, read_manifest, seed_pack, set_cache_dir,
        setup_mc_folder, zip_of,
    },
};

fn import_of(file: &Path, name: &str) -> PackImport {
    PackImport {
        pack: PackFile::read(file).unwrap(),
        name: name.to_string(),
        turn_on_optional: false,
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

fn numbered(project: u64, file: u64, name: &str, bytes: &[u8], url: Option<String>) -> Value {
    json!({
        "id": file, "modId": project, "isAvailable": true, "fileName": name,
        "hashes": [{"value": Hashes::of(bytes).sha1, "algo": 1}],
        "fileDate": "2026-01-01T00:00:00Z", "fileLength": bytes.len(), "downloadUrl": url
    })
}

fn project(id: u64, name: &str, class: u64) -> Value {
    json!({
        "id": id, "name": name, "slug": name.to_lowercase(), "classId": class,
        "links": {"websiteUrl": format!("https://www.curseforge.com/minecraft/mc-mods/{id}")}
    })
}

/// A CurseForge pack of a mod, an optional mod, a resource pack and a mod whose
/// author bars other apps, with overrides that try things.
fn curseforge_pack(dir: &Path, server: &MockServer) -> PathBuf {
    server.mock(|when, then| {
        when.method(POST).path("/v1/mods/files");
        then.status(200).json_body(json!({"data": [
            numbered(4, 40, "Barred.jar", b"barred", None),
            numbered(1, 10, "Needed.jar", b"needed", Some(server.url("/f/Needed.jar"))),
            numbered(2, 20, "Extra.jar", b"extra", Some(server.url("/f/Extra.jar"))),
            numbered(3, 30, "Look.zip", b"look", Some(server.url("/f/Look.zip"))),
        ]}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/mods");
        then.status(200).json_body(json!({"data": [
            project(1, "Needed", 6), project(2, "Extra", 6),
            project(3, "Look", 12), project(4, "Barred", 6),
        ]}));
    });
    for (name, bytes) in [("Extra.jar", "extra"), ("Look.zip", "look")] {
        server.mock(|when, then| {
            when.method(GET).path(format!("/f/{name}"));
            then.status(200).body(bytes);
        });
    }
    let manifest = json!({
        "minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.2.0", "primary": true}]},
        "manifestType": "minecraftModpack", "manifestVersion": 1, "name": "Big", "version": "3",
        "files": [
            {"projectID": 1, "fileID": 10, "required": true},
            {"projectID": 2, "fileID": 20, "required": false},
            {"projectID": 3, "fileID": 30, "required": true},
            {"projectID": 4, "fileID": 40, "required": true}
        ],
        "overrides": "overrides"
    });
    write_zip(
        dir,
        &[
            (CURSEFORGE_MANIFEST, manifest.to_string().as_bytes()),
            ("overrides/config/a.toml", b"a = 1"),
            ("overrides/options.txt", b"fov:1"),
            ("overrides/mods/Own.jar", b"own"),
            ("overrides/mods/needed.jar", b"evil"),
            ("overrides/mods/modConfigV2.json", b"{}"),
            ("overrides/mods/.hidden", b"x"),
        ],
    )
}

fn serve_needed(server: &MockServer, status: u16) {
    server.mock(|when, then| {
        when.method(GET).path("/f/Needed.jar");
        then.status(status).body("needed");
    });
}

#[tokio::test]
#[cfg(feature = "curseforge")]
async fn a_curseforge_pack_becomes_a_modpack_and_fills_a_game() {
    let _cache = set_cache_dir();
    let server = modrinth(json!({})).await;
    let (dir, mc_folder) = setup_mc_folder();
    let file = curseforge_pack(dir.path(), &server);
    serve_needed(&server, 200);
    let game = dir.path().join("game");
    std::fs::create_dir(&game).unwrap();
    let events = CollectingEvents::default();

    let imported = import_modpack(
        &mc_folder,
        import_of(&file, "Big"),
        Some(&game),
        &MemorySettings::default(),
        &events,
    )
    .await
    .unwrap();

    let pack = mc_folder.join("modpacks/Big");
    assert_eq!(
        names(&pack),
        [
            missing_files::FILE,
            "Extra.jar.disabled",
            "Needed.jar",
            "Own.jar",
            "modConfigV2.json"
        ]
    );
    assert_eq!(std::fs::read(pack.join("Needed.jar")).unwrap(), b"needed");
    assert_eq!(names(&game), ["config", "options.txt", "resourcepacks"]);
    assert_eq!(names(&game.join("resourcepacks")), ["Look.zip"]);
    assert_eq!(imported.turned_off, ["Extra"]);
    assert_eq!(imported.left_out, 0);
    let [missing] = &imported.missing[..] else {
        panic!("{imported:?}")
    };
    assert_eq!((missing.name.as_str(), missing.size), ("Barred", 6));
    assert_eq!(missing.sha1, Some(Hashes::of(b"barred").sha1));
    assert_eq!(
        missing.page.as_deref(),
        Some("https://www.curseforge.com/minecraft/mc-mods/4/files/40")
    );
    let manifest = read_manifest(&mc_folder, "Big");
    assert_eq!(manifest.version, "1.20.1");
    let listed: Vec<_> = manifest.mods.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(listed, ["Needed", "Extra"]);
    assert_eq!(manifest.mods[0].sha512, Some(sha512_hex(b"needed")));
    let all = events.all();
    assert_eq!(
        all.last(),
        Some(&HostEvent::ModpackDownloadProgress {
            modpack: "Big".to_string(),
            progress: Progress::DONE
        })
    );
    let progress: Vec<_> = all
        .iter()
        .filter_map(|event| match event {
            HostEvent::ModpackDownloadProgress { progress, .. } => Some(progress.fraction()),
            _ => None,
        })
        .collect();
    assert!(progress.is_sorted(), "{progress:?}");
}

#[tokio::test]
#[cfg(feature = "curseforge")]
async fn a_pack_with_a_file_that_fails_leaves_nothing() {
    let _cache = set_cache_dir();
    let server = modrinth(json!({})).await;
    let (dir, mc_folder) = setup_mc_folder();
    let file = curseforge_pack(dir.path(), &server);
    serve_needed(&server, 404);
    let events = CollectingEvents::default();
    let settings = MemorySettings::default();
    let imported = import_modpack(
        &mc_folder,
        import_of(&file, "Big"),
        None,
        &settings,
        &events,
    )
    .await;
    imported.unwrap_err();
    assert!(!mc_folder.join("modpacks/Big").exists());
    assert_eq!(
        events.all().last(),
        Some(&HostEvent::ModpackDownloadFailed {
            modpack: "Big".to_string()
        })
    );
}

#[tokio::test]
#[cfg(feature = "curseforge")]
async fn a_barred_file_is_taken_from_modrinth_when_that_has_the_same() {
    let _cache = set_cache_dir();
    let server = ProviderServer::start().await;
    let (dir, mc_folder) = setup_mc_folder();
    let file = curseforge_pack(dir.path(), &server);
    serve_needed(&server, 200);
    let hashes = Hashes::of(b"barred");
    let barred = server.url("/m/Barred.jar");
    server.mock(|when, then| {
        when.method(POST)
            .path("/v2/version_files")
            .json_body(json!({"hashes": [hashes.sha1], "algorithm": "sha1"}));
        then.status(200).json_body(json!({hashes.sha1.clone(): {
            "id": "v1", "project_id": "ABCD", "name": "1", "version_number": "1",
            "date_published": "2026-01-01T00:00:00Z", "downloads": 1, "version_type": "release",
            "loaders": ["forge"], "game_versions": ["1.20.1"],
            "files": [{
                "hashes": {"sha1": hashes.sha1, "sha512": hashes.sha512},
                "url": barred, "filename": "Barred.jar", "primary": true, "size": 6
            }]
        }}));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v2/projects");
        then.status(200).json_body(json!([{
            "id": "ABCD", "slug": "barred", "title": "Barred on Modrinth", "project_type": "mod",
            "description": "", "status": "approved", "downloads": 1, "updated": "2026-01-01T00:00:00Z"
        }]));
    });
    server.mock(|when, then| {
        when.method(GET).path("/m/Barred.jar");
        then.status(200).body("barred");
    });

    let imported = import_modpack(
        &mc_folder,
        import_of(&file, "Big"),
        None,
        &MemorySettings::default(),
        &CollectingEvents::default(),
    )
    .await
    .unwrap();
    assert_eq!(imported.missing, []);
    // The settings, the options and the resource pack have no game to go to.
    assert_eq!(imported.left_out, 3);
    let manifest = read_manifest(&mc_folder, "Big");
    let barred = manifest.mods.iter().find(|it| it.id == "ABCD").unwrap();
    assert_eq!(barred.source, ModSource::Modrinth);
    assert_eq!(barred.name, "Barred on Modrinth");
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
    assert_eq!(missing_files::count(&mc_folder, "Fast").unwrap(), 1);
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
    let server = modrinth(json!({})).await;
    server.mock(|when, then| {
        when.method(POST).path("/v1/fingerprints/432");
        then.status(200)
            .json_body(json!({"data": {"exactMatches": []}}));
    });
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
    let manifest = json!({
        "modConfigVersion": "2", "name": "Mine", "version": "1.21.1", "modLoader": "Fabric",
        "mods": [gone, faked]
    });
    let file = write_zip(
        dir.path(),
        &[
            ("modConfigV2.json", manifest.to_string().as_bytes()),
            ("link.jar", b"link"),
            ("faked.jar", b"not what Modrinth has"),
            ("own.jar", b"own"),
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
        ["faked.jar", "link.jar", "modConfigV2.json", "own.jar"]
    );
    let listed = read_manifest(&mc_folder, "Mine").mods;
    let listed: Vec<_> = listed.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(listed, ["Gone"], "the file isn't the one of that project");
}

#[test]
fn files_of_the_mods_folder_go_to_the_pack() {
    let pack = |path: &str| Place::Pack(path.to_string());
    let game = |path: &str| Place::Game(path.to_string());
    assert_eq!(Place::of("mods/a.jar"), pack("a.jar"));
    assert_eq!(Place::of("Mods/a/b.txt"), pack("a/b.txt"));
    assert_eq!(Place::of("config/mods/a.txt"), game("config/mods/a.txt"));
    assert_eq!(Place::of("options.txt"), game("options.txt"));
    for nowhere in [
        "mods",
        "mods/.quadrantMissing.json",
        "mods/MODCONFIGV2.json",
    ] {
        assert_eq!(Place::of(nowhere), Place::Nowhere, "{nowhere}");
    }
}
