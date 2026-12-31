use std::io::Read as _;

use httpmock::Method::{GET, POST};
use serde_json::{Value, json};

use super::*;
use crate::{
    fs::{Hashes, sha512_hex},
    test_support::{CollectingEvents, ProviderServer, online_mod, seed_pack, setup_mc_folder},
};

const ALL: ExportOptions = ExportOptions {
    name: String::new(),
    version: String::new(),
    with_settings: true,
    with_content: true,
    with_off: true,
    with_blocked: true,
};

/// Modrinth has `sodium.jar` and CurseForge has `sodium.jar` and `map.jar`,
/// whose author bars other apps from it.
async fn sites() -> ProviderServer {
    let server = ProviderServer::start().await;
    let sodium = Hashes::of(b"sodium");
    server.mock(|when, then| {
        when.method(POST).path("/v2/version_files");
        then.status(200).json_body(json!({sodium.sha1.clone(): {
            "id": "v1", "project_id": "AANobbMI", "name": "1", "version_number": "1",
            "date_published": "2026-01-01T00:00:00Z", "downloads": 1, "version_type": "release",
            "loaders": ["fabric"], "game_versions": ["1.20.1"],
            "files": [{
                "hashes": {"sha1": sodium.sha1, "sha512": sodium.sha512},
                "url": "https://cdn.modrinth.com/data/AANobbMI/versions/v1/sodium.jar",
                "filename": "sodium.jar", "primary": true, "size": 6
            }]
        }}));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v2/projects");
        then.status(200)
            .json_body(json!([{"id": "AANobbMI", "status": "approved"}]));
    });
    let file = |project: u64, file: u64, bytes: &[u8]| {
        json!({"id": project, "file": {
            "id": file, "modId": project, "isAvailable": true, "fileName": "x.jar",
            "hashes": [{"value": Hashes::of(bytes).sha1, "algo": 1}],
            "fileDate": "2026-01-01T00:00:00Z", "fileLength": bytes.len(), "downloadUrl": null
        }})
    };
    let matches = json!({"data": {
        "exactMatches": [file(1, 10, b"sodium"), file(2, 20, b"map")]
    }});
    server.mock(|when, then| {
        when.method(POST).path("/v1/fingerprints/432");
        then.status(200).json_body(matches);
    });
    let project = |id: u64| json!({"id": id, "name": "P", "slug": "p", "classId": 6, "isAvailable": true, "status": 4});
    server.mock(|when, then| {
        when.method(POST).path("/v1/mods");
        then.status(200)
            .json_body(json!({"data": [project(1), project(2)]}));
    });
    server
}

/// A pack with a mod on both sites, one on CurseForge only, one that is off and
/// one that nobody else has, played in the Minecraft folder.
fn seed(mc_folder: &Path) -> PackDir {
    let link = InstalledMod {
        sha512: Some(sha512_hex(b"link")),
        name: "Link".to_string(),
        ..online_mod(
            "link",
            "https://github.com/a/b/releases/download/1/link.jar".to_string(),
        )
    };
    seed_pack(
        mc_folder,
        vec![link],
        &[
            ("sodium.jar", "sodium"),
            ("map.jar", "map"),
            ("own.jar.disabled", "own"),
            ("link.jar", "link"),
            ("notes.txt", "x"),
        ],
    );
    std::fs::create_dir_all(mc_folder.join("config/deep")).unwrap();
    std::fs::write(mc_folder.join("config/deep/a.toml"), "a = 1").unwrap();
    // Whoever gets the export must not get to sign in as the player.
    std::fs::write(mc_folder.join("config/ias.json"), "token").unwrap();
    std::fs::create_dir_all(mc_folder.join("resourcepacks")).unwrap();
    std::fs::write(mc_folder.join("resourcepacks/Look.zip"), "look").unwrap();
    PackDir::open(mc_folder, "alpha").unwrap()
}

fn read(file: &Path) -> (Vec<String>, HashMap<String, String>) {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(file).unwrap()).unwrap();
    let mut names = Vec::new();
    let mut texts = HashMap::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).unwrap();
        assert_eq!(entry.unix_mode().unwrap() & 0o777, 0o644);
        let name = entry.name().unwrap().into_owned();
        let mut text = String::new();
        entry.read_to_string(&mut text).unwrap();
        names.push(name.clone());
        texts.insert(name, text);
    }
    (names, texts)
}

fn ways(plan: &ExportPlan) -> Vec<(&str, Way, bool)> {
    let files = plan.files.iter();
    files
        .map(|file| (file.file_name.as_str(), file.way, file.is_on))
        .collect()
}

fn export(
    plan: &ExportPlan,
    options: &ExportOptions,
    to: &Path,
) -> (Vec<String>, HashMap<String, String>) {
    write(
        plan,
        options,
        to,
        &GiveUp::default(),
        &CollectingEvents::default(),
    )
    .unwrap();
    read(to)
}

#[tokio::test]
async fn a_mrpack_links_what_it_may_and_says_what_it_can_not() {
    let _server = sites().await;
    let (dir, mc_folder) = setup_mc_folder();
    let pack = seed(&mc_folder);
    let game = GameDir::minecraft(&mc_folder);
    let loader = Some("0.16.0".to_string());
    let plan = plan(&pack, ExportFormat::Modrinth, Some(&game), loader)
        .await
        .unwrap();
    assert_eq!(
        ways(&plan),
        [
            ("link.jar", Way::Link, true),
            ("map.jar", Way::Blocked, true),
            ("own.jar", Way::Inside, false),
            ("sodium.jar", Way::Link, true),
            ("Look.zip", Way::Inside, true),
        ]
    );
    assert_eq!(plan.settings, 1);

    let options = ExportOptions {
        name: "Alpha".to_string(),
        version: "1.0".to_string(),
        ..ALL
    };
    let to = dir.path().join("a.mrpack");
    let (names, texts) = export(&plan, &options, &to);
    assert_eq!(
        names,
        [
            "modrinth.index.json",
            "overrides/mods/map.jar",
            "overrides/mods/own.jar.disabled",
            "overrides/resourcepacks/Look.zip",
            "overrides/config/deep/a.toml",
        ]
    );
    let index: Value = serde_json::from_str(&texts["modrinth.index.json"]).unwrap();
    assert_eq!(index["name"], "Alpha");
    assert_eq!(
        index["dependencies"],
        json!({"minecraft": "1.20.1", "fabric-loader": "0.16.0"})
    );
    let sodium = Hashes::of(b"sodium");
    assert_eq!(
        index["files"][1],
        json!({
            "path": "mods/sodium.jar",
            "hashes": {"sha1": sodium.sha1, "sha512": sodium.sha512},
            "downloads": ["https://cdn.modrinth.com/data/AANobbMI/versions/v1/sodium.jar"],
            "fileSize": 6
        })
    );
    let again = dir.path().join("b.mrpack");
    export(&plan, &options, &again);
    assert_eq!(std::fs::read(&to).unwrap(), std::fs::read(&again).unwrap());
    let read_back = crate::pack_file::PackFile::read(&to).unwrap();
    assert_eq!(read_back.loader_version.as_deref(), Some("0.16.0"));

    let options = ExportOptions {
        with_settings: false,
        with_content: false,
        with_off: false,
        with_blocked: false,
        ..options
    };
    assert_eq!(export(&plan, &options, &to).0, ["modrinth.index.json"]);
    let kept_back = plan.files.iter().filter(|file| options.keeps_back(file));
    let kept_back: Vec<_> = kept_back.map(|file| file.file_name.as_str()).collect();
    assert_eq!(kept_back, ["map.jar"]);
}

#[tokio::test]
async fn a_curseforge_zip_names_its_files_by_number() {
    let _server = sites().await;
    let (dir, mc_folder) = setup_mc_folder();
    let pack = seed(&mc_folder);
    std::fs::rename(
        pack.path().join("map.jar"),
        pack.path().join("map.jar.disabled"),
    )
    .unwrap();
    let loader = Some("0.16.0".to_string());
    let plan = plan(&pack, ExportFormat::CurseForge, None, loader)
        .await
        .unwrap();
    assert_eq!(
        ways(&plan),
        [
            ("link.jar", Way::Inside, true),
            ("map.jar", Way::Link, false),
            ("own.jar", Way::Inside, false),
            ("sodium.jar", Way::Link, true),
        ]
    );
    let to = dir.path().join("a.zip");
    let (names, texts) = export(&plan, &ALL, &to);
    assert_eq!(
        names,
        [
            "manifest.json",
            "modlist.html",
            "overrides/mods/link.jar",
            "overrides/mods/own.jar.disabled"
        ]
    );
    let manifest: Value = serde_json::from_str(&texts["manifest.json"]).unwrap();
    assert_eq!(
        manifest["files"],
        json!([
            {"projectID": 2, "fileID": 20, "required": false},
            {"projectID": 1, "fileID": 10, "required": true}
        ])
    );
    assert_eq!(
        manifest["minecraft"]["modLoaders"],
        json!([{"id": "fabric-0.16.0", "primary": true}])
    );
}

#[tokio::test]
async fn an_export_that_fails_leaves_the_old_file() {
    let server = ProviderServer::start().await;
    server.mock(|when, then| {
        when.method(POST).path("/v2/version_files");
        then.status(200).json_body(json!({}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/fingerprints/432");
        then.status(200)
            .json_body(json!({"data": {"exactMatches": []}}));
    });
    let (dir, mc_folder) = setup_mc_folder();
    let pack = seed(&mc_folder);
    let loader = Some("0.16.0".to_string());
    let plan = plan(&pack, ExportFormat::Modrinth, None, loader)
        .await
        .unwrap();
    std::fs::write(pack.path().join("sodium.jar"), "another").unwrap();
    let to = dir.path().join("a.mrpack");
    std::fs::write(&to, "old").unwrap();
    let error = write(
        &plan,
        &ALL,
        &to,
        &GiveUp::default(),
        &CollectingEvents::default(),
    );
    assert_eq!(
        ErrorCode::classify(&error.unwrap_err()),
        Some(ErrorCode::LocalFileChanged)
    );
    assert_eq!(std::fs::read(&to).unwrap(), b"old");
    assert!(!dir.path().join("a.mrpack.part").exists());
}

#[tokio::test]
async fn the_resource_packs_of_a_modpack_are_in_its_export_once() {
    let _server = sites().await;
    let (dir, mc_folder) = setup_mc_folder();
    let pack = seed(&mc_folder);
    for (file, text) in [
        ("resourcepacks/Own.zip", "own look"),
        ("resourcepacks/Look.zip", "the modpack's"),
        ("shaderpacks/Off.zip.disabled", "off"),
    ] {
        let file = pack.path().join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    crate::modpacks::apply_modpack(&mc_folder, "alpha").unwrap();
    std::fs::write(mc_folder.join("resourcepacks/Mine.zip"), "mine").unwrap();
    let game = GameDir::minecraft(&mc_folder);
    let loader = Some("0.16.0".to_string());
    let plan = plan(&pack, ExportFormat::Modrinth, Some(&game), loader)
        .await
        .unwrap();
    let content: Vec<_> = plan.files.iter().filter(|file| !file.is_mod).collect();
    let content: Vec<_> = content
        .iter()
        .map(|file| (file.target.as_str(), file.is_on))
        .collect();
    assert_eq!(
        content,
        [
            ("resourcepacks/Look.zip", true),
            ("resourcepacks/Mine.zip", true),
            ("resourcepacks/Own.zip", true),
            ("shaderpacks/Off.zip", false),
        ]
    );
    let (names, texts) = export(&plan, &ALL, &dir.path().join("a.mrpack"));
    assert_eq!(texts["overrides/resourcepacks/Look.zip"], "the modpack's");
    assert!(names.contains(&"overrides/shaderpacks/Off.zip.disabled".to_string()));
    assert!(names.iter().all(|name| !name.contains("quadrantContent")));
}
