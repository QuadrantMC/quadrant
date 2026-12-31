use serde_json::{Value, json};

use super::super::{test_support::*, *};
use crate::error::user_facing;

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

    // What is damaged is put back, the game's copy included.
    for damaged in [&servers.library(FORGE), &game.client_jar] {
        std::fs::remove_file(damaged).unwrap();
        let again = get(&shared, "1.5.2", &forge).await.unwrap().game;
        assert!(damaged.is_file());
        assert_eq!(again.client_jar, game.client_jar);
    }
    let copy = std::fs::read(&game.client_jar).unwrap();
    std::fs::write(&game.client_jar, vec![0; copy.len()]).unwrap();
    install(&shared, "1.5.2", Some(&forge), None, Check::Full, &|_| {})
        .await
        .unwrap();
    assert!(std::fs::read(&game.client_jar).unwrap() == copy);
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
    installer_with(b"patch", processors, data)
}

fn installer_with(patch: &[u8], processors: Value, data: Value) -> Vec<u8> {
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
        ("data/client.lzma", patch),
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
echo run >> "$0.runs"
sleep 0.1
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

/// Installers of two versions that make the same file without saying what has
/// to come out, and get something else.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn alike() -> [Vec<u8>; 2] {
    [&b"one"[..], b"another"].map(|patch| {
        let processors = json!([{
            "jar": "tools:copy:1",
            "args": ["--in", "{BINPATCH}", "--out", "{MAPPED}"],
        }]);
        let data = json!({
            "BINPATCH": {"client": "/data/client.lzma"},
            "MAPPED": {"client": "[net.minecraft:client:1.12.2:srg]"},
        });
        installer_with(patch, processors, data)
    })
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[tokio::test]
async fn two_versions_share_what_both_make() {
    let servers = Servers::new();
    let [first, second] = alike();
    servers.has_forges(
        "1.12.2",
        &[("14.23.5.2859", &first), ("14.23.5.2860", &second)],
    );
    offer_java(&servers);
    let shared = servers.shared();
    let both = ["14.23.5.2859", "14.23.5.2860"].map(|version| exactly(ModLoader::Forge, version));
    for forge in &both {
        get(&shared, "1.12.2", forge).await.unwrap();
    }
    // Either still starts without a network.
    for forge in &both {
        get(&servers.offline(), "1.12.2", forge).await.unwrap();
    }
    // Also after one of them had to make it again.
    let made = servers.library("net/minecraft/client/1.12.2/client-1.12.2-srg.jar");
    std::fs::write(&made, "damaged").unwrap();
    get(&shared, "1.12.2", &both[1]).await.unwrap();
    for forge in &both {
        get(&servers.offline(), "1.12.2", forge).await.unwrap();
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[tokio::test]
async fn instances_that_start_together_run_one_installer() {
    let servers = Servers::new();
    let [installer, _] = alike();
    servers.has_forge("1.12.2", "14.23.5.2860", &installer);
    offer_java(&servers);
    let (shared, forge) = (servers.shared(), latest(ModLoader::Forge));
    let later = async {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        get(&shared, "1.12.2", &forge).await
    };
    let (first, second) = tokio::join!(get(&shared, "1.12.2", &forge), later);
    first.unwrap();
    second.unwrap();
    let java = shared.runtimes().join("jre-legacy-linux-x64/8u202/bin");
    let runs = std::fs::read_to_string(java.join("java.runs")).unwrap();
    assert_eq!(runs.lines().count(), 1);
}

#[tokio::test]
async fn the_recommended_version_stays_beside_the_latest() {
    let servers = Servers::new();
    let installer = current_installer(json!([]), json!({}));
    let (recommended, newer) = ("14.23.5.2859", "14.23.5.2860");
    servers.has_forges("1.12.2", &[(recommended, &installer), (newer, &installer)]);
    let shared = servers.shared();
    let follows = InstanceLoader {
        kind: ModLoader::Forge,
        version: LoaderVersion::Recommended,
    };
    for forge in [&latest(ModLoader::Forge), &follows] {
        get(&shared, "1.12.2", forge).await.unwrap();
    }
    assert_eq!(delete_replaced(&shared, &[("1.12.2", &follows)]), 0);
    let game = get(&servers.offline(), "1.12.2", &follows).await.unwrap();
    assert_eq!(game.loader.unwrap().version, recommended);
    assert_eq!(delete_replaced(&shared, &[]), 1);
}
