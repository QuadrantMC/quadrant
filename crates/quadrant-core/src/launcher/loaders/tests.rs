use std::path::Path;

use serde_json::{Value, json};

use super::{
    test_support::{Servers, jar, sha1},
    *,
};
use crate::error::user_facing;

fn latest(kind: ModLoader) -> InstanceLoader {
    InstanceLoader {
        kind,
        version: LoaderVersion::Latest,
    }
}

fn exactly(kind: ModLoader, version: &str) -> InstanceLoader {
    let version = version.to_string();
    InstanceLoader {
        kind,
        version: LoaderVersion::Exact { version },
    }
}

async fn get(shared: &Shared, minecraft: &str, wanted: &InstanceLoader) -> Result<InstalledGame> {
    install(shared, minecraft, Some(wanted), Check::Quick, &|_| {}).await
}

async fn code(shared: &Shared, minecraft: &str, wanted: &InstanceLoader) -> String {
    let error = get(shared, minecraft, wanted).await.unwrap_err();
    user_facing(error).to_string()
}

fn listed(version: &str, stable: bool, recommended: bool) -> ListedLoader {
    ListedLoader {
        version: version.to_string(),
        stable,
        recommended,
        published_as: version.to_string(),
    }
}

#[test]
fn a_choice_prefers_what_is_meant_for_everybody() {
    let chosen = |listed: &[ListedLoader], wanted: &LoaderVersion| {
        choose(listed, wanted).map(|loader| loader.version.clone())
    };
    let exact = |version: &str| LoaderVersion::Exact {
        version: version.to_string(),
    };
    let all = [
        listed("4-beta", false, false),
        listed("3", true, false),
        listed("2", true, true),
    ];
    let some = |version: &str| Some(version.to_string());
    assert_eq!(chosen(&all, &LoaderVersion::Latest), some("3"));
    assert_eq!(chosen(&all, &LoaderVersion::Recommended), some("2"));
    assert_eq!(chosen(&all, &exact("4-beta")), some("4-beta"));
    assert_eq!(chosen(&all, &exact("5")), None);
    assert_eq!(chosen(&all[..2], &LoaderVersion::Recommended), some("3"));
    assert_eq!(chosen(&all[..1], &LoaderVersion::Latest), some("4-beta"));
    assert_eq!(chosen(&[], &LoaderVersion::Latest), None);
}

#[tokio::test]
async fn a_version_that_is_listed_but_missing_makes_room_for_the_one_before() {
    let servers = Servers::new();
    servers.has_fabric(&["0.30.1", "0.30.2", "0.31.0-beta.1"]);
    servers.has_fabric_profile("0.30.1");
    let shared = servers.shared();
    let installed = get(&shared, "1.12.2", &latest(ModLoader::Fabric)).await;
    let installed = installed.unwrap();
    let loader = installed.loader.unwrap();
    assert_eq!(loader.version, "0.30.1");
    assert!(loader.stable && !loader.is_fallback);
    let version = installed.game.version;
    assert_eq!(version.id, "fabric-0.30.1-1.12.2");
    assert_eq!(
        (&*version.minecraft, &*version.main_class),
        ("1.12.2", "Knot")
    );

    let missing = exactly(ModLoader::Fabric, "0.30.2");
    assert_eq!(code(&shared, "1.12.2", &missing).await, "errorNotFound");
    let unlisted = exactly(ModLoader::Fabric, "1");
    let unavailable = "errorLoaderUnavailable";
    assert_eq!(code(&shared, "1.12.2", &unlisted).await, unavailable);
    let fabric = latest(ModLoader::Fabric);
    assert_eq!(code(&shared, "1.5.2", &fabric).await, unavailable);
    let rift = latest(ModLoader::Rift);
    assert_eq!(code(&shared, "1.12.2", &rift).await, unavailable);
}

#[tokio::test]
async fn an_installed_version_does_while_a_newer_one_can_not_be_fetched() {
    let servers = Servers::new();
    servers.has_fabric(&["0.30.1"]);
    servers.has_fabric_profile("0.30.1");
    let fabric = latest(ModLoader::Fabric);
    // Nothing is there yet.
    assert_eq!(
        code(&servers.offline(), "1.12.2", &fabric).await,
        "errorNetwork"
    );
    get(&servers.shared(), "1.12.2", &fabric).await.unwrap();

    let offline = servers.offline();
    let loader = async |shared: &Shared, wanted: &InstanceLoader| {
        let installed = get(shared, "1.12.2", wanted).await.unwrap();
        let loader = installed.loader.unwrap();
        (loader.version, loader.is_fallback)
    };
    let same = |is_fallback| ("0.30.1".to_string(), is_fallback);
    assert_eq!(loader(&offline, &fabric).await, same(false));
    servers.forget_lists();
    assert_eq!(loader(&offline, &fabric).await, same(true));
    let exact = exactly(ModLoader::Fabric, "0.30.1");
    assert_eq!(loader(&offline, &exact).await, same(false));
    let other = exactly(ModLoader::Fabric, "0.30.0");
    assert_eq!(code(&offline, "1.12.2", &other).await, "errorNetwork");
    let quilt = latest(ModLoader::Quilt);
    assert_eq!(code(&offline, "1.12.2", &quilt).await, "errorNetwork");
}

#[tokio::test]
async fn a_version_file_for_another_minecraft_is_refused() {
    let servers = Servers::new();
    servers.has_fabric(&["1"]);
    let path = "/fabric/versions/loader/1.12.2/1/profile/json";
    servers.has(path, r#"{"id": "x", "inheritsFrom": "1.5.2"}"#);
    let shared = servers.shared();
    let fabric = latest(ModLoader::Fabric);
    assert_eq!(code(&shared, "1.12.2", &fabric).await, "errorBadResponse");
    assert!(Record::all(&shared).is_empty());
}

fn old_installer(minecraft: &str, file_path: &str) -> Vec<u8> {
    let profile = json!({
        "install": {
            "path": "net.minecraftforge:forge:1.5.2-7.8.1.738",
            "filePath": file_path,
            "minecraft": minecraft,
            "stripMeta": true,
        },
        "versionInfo": {
            "id": "1.5.2-Forge7.8.1.738",
            "mainClass": "Launch",
            "libraries": [
                {"name": "net.minecraftforge:forge:1.5.2-7.8.1.738", "url": "http://files.example/"},
                {"name": "only:server:1", "clientreq": false},
            ],
        },
    });
    jar(&[
        ("install_profile.json", profile.to_string().as_bytes()),
        ("forge-universal.zip", b"forge"),
    ])
}

const FORGE: &str = "net/minecraftforge/forge/1.5.2-7.8.1.738/forge-1.5.2-7.8.1.738.jar";

#[tokio::test]
async fn an_old_installer_holds_the_loader_itself() {
    let servers = Servers::new();
    let installer = old_installer("1.5.2", "forge-universal.zip");
    servers.has_forge("1.5.2", "7.8.1.738", &installer);
    let forge = InstanceLoader {
        kind: ModLoader::Forge,
        version: LoaderVersion::Recommended,
    };
    let shared = servers.shared();
    let installed = get(&shared, "1.5.2", &forge).await.unwrap();
    assert!(installed.loader.unwrap().recommended);
    let game = installed.game;
    let libraries = game.libraries.iter().map(|library| &library.job.path);
    assert_eq!(libraries.collect::<Vec<_>>(), [&servers.library(FORGE)]);
    assert_eq!(std::fs::read(servers.library(FORGE)).unwrap(), b"forge");
    // The game has a copy without its signature.
    assert_eq!(
        game.client_jar,
        shared.client_jar(&game.version.id).unwrap()
    );
    let copy = zip::ZipArchive::new(std::fs::File::open(&game.client_jar).unwrap()).unwrap();
    let names: Vec<_> = copy.file_names().map(|name| name.unwrap()).collect();
    assert_eq!(names, ["a.class"]);
    let installers = shared.loaders().join("installers");
    assert_eq!(std::fs::read_dir(installers).unwrap().count(), 0);

    // What is damaged is put back.
    std::fs::remove_file(servers.library(FORGE)).unwrap();
    get(&shared, "1.5.2", &forge).await.unwrap();
    assert!(servers.library(FORGE).is_file());
}

#[tokio::test]
async fn an_installer_is_not_trusted() {
    for installer in [
        old_installer("1.12.2", "forge-universal.zip"),
        old_installer("1.5.2", "missing.zip"),
        jar(&[("other", b"")]),
        jar(&[("install_profile.json", b"{}")]),
        b"no archive".to_vec(),
    ] {
        let servers = Servers::new();
        servers.has_forge("1.5.2", "7.8.1.738", &installer);
        let shared = servers.shared();
        let forge = latest(ModLoader::Forge);
        assert_eq!(code(&shared, "1.5.2", &forge).await, "errorBadResponse");
        assert!(!servers.library(FORGE).exists());
    }
}

/// An installer since 1.12.2, whose processor copies a file.
fn current_installer(processors: Value, data: Value) -> Vec<u8> {
    let artifact = |path: &str, contents: &[u8]| json!({"artifact": {"path": path, "sha1": sha1(contents), "size": contents.len(), "url": ""}});
    let tool = tool();
    let profile = json!({
        "spec": 1,
        "minecraft": "1.12.2",
        "json": "/version.json",
        "data": data,
        "processors": processors,
        "libraries": [{"name": "tools:copy:1", "downloads": artifact("tools/copy/1/copy-1.jar", &tool)}],
    });
    let version = json!({
        "id": "1.12.2-forge",
        "mainClass": "Bootstrap",
        "libraries": [
            {"name": "net.minecraftforge:forge:1", "downloads": artifact("net/minecraftforge/forge/1/forge-1.jar", b"forge")},
        ],
    });
    jar(&[
        ("install_profile.json", profile.to_string().as_bytes()),
        ("version.json", version.to_string().as_bytes()),
        ("data/client.lzma", b"patch"),
        ("maven/tools/copy/1/copy-1.jar", &tool),
        ("maven/net/minecraftforge/forge/1/forge-1.jar", b"forge"),
    ])
}

fn tool() -> Vec<u8> {
    jar(&[(
        "META-INF/MANIFEST.MF",
        b"Manifest-Version: 1.0\r\nMain-Class: tools.a.very.long.\r\n name.Copy\r\n",
    )])
}

#[tokio::test]
async fn a_current_installer_brings_its_libraries() {
    let servers = Servers::new();
    // One that only a server needs doesn't need Java.
    let server_only = json!([{"sides": ["server"], "jar": "no:where:1"}]);
    let installer = current_installer(server_only, json!({}));
    servers.has_forge("1.12.2", "14.23.5.2860", &installer);
    let shared = servers.shared();
    let forge = latest(ModLoader::Forge);
    let game = get(&shared, "1.12.2", &forge).await.unwrap().game;
    assert_eq!(game.version.main_class, "Bootstrap");
    assert_eq!(game.client_jar, shared.client_jar("1.12.2").unwrap());
    for path in [
        "tools/copy/1/copy-1.jar",
        "net/minecraftforge/forge/1/forge-1.jar",
    ] {
        assert!(servers.library(path).is_file());
    }
    let record = &Record::all(&shared)[0];
    assert!(record.complete && record.files.len() == 2);
    get(&servers.offline(), "1.12.2", &forge).await.unwrap();
}

/// A Java that does what the processors of these tests want: it writes the
/// file after `--in` to the one after `--out`.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn offer_java(servers: &Servers) {
    let script = r#"#!/bin/sh
[ "$3" = tools.a.very.long.name.Copy ] || exit 3
[ "$4 $6" = "--in --out" ] || exit 4
cat "$5" "$PWD/libraries/../data/data/client.lzma" > "$7"
"#;
    let manifest = json!({"files": {"bin/java": {
        "type": "file",
        "executable": true,
        "downloads": {"raw": {"sha1": sha1(script), "size": script.len(), "url": servers.server.url("/java")}},
    }}});
    let manifest = manifest.to_string();
    servers.has("/java", script);
    servers.has("/java.json", &manifest);
    let build = json!([{
        "availability": {"group": 1, "progress": 100},
        "manifest": {"sha1": sha1(&manifest), "size": manifest.len(), "url": servers.server.url("/java.json")},
        "version": {"name": "8u202", "released": "2024-01-01T00:00:00+00:00"},
    }]);
    let list = json!({"linux": {"jre-legacy": build}});
    servers.has("/java/all.json", list.to_string());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[tokio::test]
async fn processors_make_the_patched_game() {
    let made = "net/minecraft/client/1.12.2/client-1.12.2-patched.jar";
    let install = async |hash: &str| {
        let servers = Servers::new();
        let processors = json!([{
            "jar": "tools:copy:1",
            "args": ["--in", "{BINPATCH}", "--out", "{PATCHED}"],
            "outputs": {"{PATCHED}": "{PATCHED_SHA}"},
        }]);
        let data = json!({
            "BINPATCH": {"client": "/data/client.lzma"},
            "PATCHED": {"client": "[net.minecraft:client:1.12.2:patched]"},
            "PATCHED_SHA": {"client": format!("'{hash}'")},
        });
        let installer = current_installer(processors, data);
        servers.has_forge("1.12.2", "14.23.5.2860", &installer);
        let shared = servers.shared();
        offer_java(&servers);
        let result = get(&shared, "1.12.2", &latest(ModLoader::Forge)).await;
        let left = std::fs::read_dir(shared.loaders()).unwrap().flatten();
        let left = left.filter(|entry| entry.file_name().to_string_lossy().contains("processors"));
        assert_eq!(left.count(), 0);
        (servers, result)
    };
    let (servers, result) = install(&sha1("patchpatch")).await;
    result.unwrap();
    assert_eq!(std::fs::read(servers.library(made)).unwrap(), b"patchpatch");
    let record = &Record::all(&servers.shared())[0];
    assert!(
        record
            .files
            .iter()
            .any(|file| file.path == made && file.made)
    );

    // Nothing that came out wrong gets to the libraries.
    let (servers, result) = install(&sha1("something else")).await;
    assert_eq!(
        user_facing(result.unwrap_err()).to_string(),
        "errorLoaderInstallFailed"
    );
    assert!(!servers.library(made).exists());
}

#[tokio::test]
async fn replaced_versions_go_unless_an_instance_wants_them() {
    let servers = Servers::new();
    servers.has_fabric(&["1", "2", "3"]);
    let shared = servers.shared();
    for version in ["1", "2", "3"] {
        servers.has_fabric_profile(version);
        let fabric = exactly(ModLoader::Fabric, version);
        get(&shared, "1.12.2", &fabric).await.unwrap();
    }
    let used = |_, minecraft: &str, version: &str| (minecraft, version) == ("1.12.2", "1");
    assert_eq!(delete_replaced(&shared, used), 1);
    let left: Vec<_> = Record::all(&shared)
        .into_iter()
        .map(|record| record.version)
        .collect();
    assert_eq!(left, ["3", "1"]);
    let is_there = |id: &str| Path::new(&shared.version_file(id).unwrap()).exists();
    assert!(is_there("fabric-1-1.12.2") && !is_there("fabric-2-1.12.2"));
    assert!(is_there("1.12.2"));
}

#[tokio::test]
async fn forge_is_a_beta_until_a_version_is_recommended() {
    let servers = Servers::new();
    let list = "<version>1.12.2-14.23.5.2864</version><version>1.5.2-7.8.1.738</version>";
    let path = "/forge/net/minecraftforge/forge/maven-metadata.xml";
    servers.has(path, list);
    let marks =
        r#"{"promos": {"1.12.2-recommended": "14.23.5.2859", "1.5.2-latest": "7.8.1.738"}}"#;
    servers.has("/forge-marks.json", marks);
    let shared = servers.shared();
    for (minecraft, stable) in [("1.12.2", true), ("1.5.2", false)] {
        let listed = versions(&shared, ModLoader::Forge, minecraft, AT_START).await;
        let listed = listed.unwrap();
        assert_eq!((listed[0].stable, listed[0].recommended), (stable, false));
    }
}
