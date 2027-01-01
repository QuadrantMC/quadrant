//! Packs from CurseForge.

use super::*;
use crate::identify::CURSEFORGE_MANIFEST;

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

    assert_eq!(
        names(&mc_folder.join("modpacks")),
        [".modpacks.lock", "Big"]
    );
    let pack = mc_folder.join("modpacks/Big");
    assert_eq!(
        names(&pack),
        [
            crate::pack_dir::MISSING_FILES,
            "Extra.jar.disabled",
            "Needed.jar",
            "Own.jar",
            "modConfigV2.json",
            "resourcepacks"
        ]
    );
    assert_eq!(std::fs::read(pack.join("Needed.jar")).unwrap(), b"needed");
    assert_eq!(names(&game), ["config", "options.txt"]);
    assert_eq!(names(&pack.join("resourcepacks")), ["Look.zip"]);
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
    assert_eq!(listed, ["Needed", "Extra", "Look"]);
    assert_eq!(manifest.mods[2].content_type(), ModType::ResourcePack);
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
    assert_eq!(names(&mc_folder.join("modpacks")), [".modpacks.lock"]);
    assert_eq!(
        events.all().last(),
        Some(&HostEvent::ModpackDownloadFailed {
            modpack: "Big".to_string()
        })
    );
}

#[tokio::test]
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
    // The settings and the options have no game to go to.
    assert_eq!(imported.left_out, 2);
    let manifest = read_manifest(&mc_folder, "Big");
    let barred = manifest.mods.iter().find(|it| it.id == "ABCD").unwrap();
    assert_eq!(barred.source, ModSource::Modrinth);
    assert_eq!(barred.name, "Barred on Modrinth");
}
