use std::io::Read as _;

use serde_json::json;
use tempfile::tempdir;

use super::{
    super::test_support::{Servers, jar, sha1},
    *,
};
use crate::error::user_facing;

fn pinned(kind: ModLoader, version: &str) -> PinnedLoader {
    PinnedLoader {
        kind,
        version: version.to_string(),
    }
}

async fn put(servers: &Servers, loader: &PinnedLoader, folder: &Path) -> Result<ServerStart> {
    let shared = servers.shared();
    let game = Version::load(&shared, "1.12.2").await.unwrap();
    put_server(&shared, &game, loader, folder, &|_| {}).await
}

fn read(jar: &Path, name: &str) -> String {
    let mut jar = zip::ZipArchive::new(std::fs::File::open(jar).unwrap()).unwrap();
    let mut text = String::new();
    jar.by_name(name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

#[tokio::test]
async fn fabrics_server_is_started_by_a_jar_that_names_its_libraries() {
    let servers = Servers::new();
    servers.has_fabric_server("0.20.1");
    let folder = tempdir().unwrap();
    let fabric = pinned(ModLoader::Fabric, "0.20.1");
    let start = put(&servers, &fabric, folder.path());
    let starter = "fabric-server-launch.jar";
    assert_eq!(start.await.unwrap(), ServerStart::Jar(starter.into()));
    let server = std::fs::read(folder.path().join("server.jar")).unwrap();
    assert_eq!(server, b"server");
    let library = "libraries/net/fabricmc/fabric-loader/0.20.1/fabric-loader-0.20.1.jar";
    assert!(folder.path().join(library).is_file());

    let starter = folder.path().join(starter);
    let manifest = read(&starter, "META-INF/MANIFEST.MF");
    assert!(manifest.lines().all(|line| line.len() <= 72), "{manifest}");
    assert_eq!(
        manifest.replace("\r\n ", ""),
        format!(
            "Manifest-Version: 1.0\r\n\
             Main-Class: net.fabricmc.loader.impl.launch.server.FabricServerLauncher\r\n\
             Class-Path: {library}\r\n"
        )
    );
    let launches = read(&starter, "fabric-server-launch.properties");
    assert_eq!(launches, "launch.mainClass=KnotServer\n");
}

#[tokio::test]
async fn a_library_that_is_something_else_is_refused() {
    let servers = Servers::new();
    servers.has("/maven/a/b/1/b-1.jar", "another one");
    let server = json!({
        "mainClass": "KnotServer",
        "libraries": [{
            "name": "a:b:1", "url": servers.server.url("/maven/"), "sha1": sha1("the real one"),
        }],
    });
    let path = "/fabric/versions/loader/1.12.2/0.20.1/server/json";
    servers.has(path, server.to_string());
    let folder = tempdir().unwrap();
    let fabric = pinned(ModLoader::Fabric, "0.20.1");
    let put = put(&servers, &fabric, folder.path());
    let error = user_facing(put.await.unwrap_err()).to_string();
    assert_eq!(error, "errorChecksum");
    assert!(!folder.path().join("fabric-server-launch.jar").exists());
}

#[tokio::test]
async fn other_loaders_have_no_server() {
    let (servers, folder) = (Servers::new(), tempdir().unwrap());
    let babric = pinned(ModLoader::Babric, "0.1");
    let put = put(&servers, &babric, folder.path());
    let error = user_facing(put.await.unwrap_err()).to_string();
    assert_eq!(error, "errorServerLoaderUnsupported");
}

/// The installer finds what it needs in the folder, where it was checked, and
/// nothing of the installer stays.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[tokio::test]
async fn forges_installer_runs_beside_what_it_needs() {
    let servers = Servers::new();
    servers.has("/maven/a/b/1/b-1.jar", "library");
    let profile = json!({
        "spec": 1, "minecraft": "1.12.2", "json": "/version.json",
        "serverJarPath": "{LIBRARY_DIR}/net/minecraft/server/{MINECRAFT_VERSION}/server.jar",
        "libraries": [{
            "name": "a:b:1",
            "downloads": {"artifact": {
                "path": "a/b/1/b-1.jar", "sha1": sha1("library"), "size": 7,
                "url": servers.server.url("/maven/a/b/1/b-1.jar"),
            }},
        }],
    });
    let version = json!({"id": "forge", "inheritsFrom": "1.12.2", "libraries": []});
    let installer = jar(&[
        ("install_profile.json", profile.to_string().as_bytes()),
        ("version.json", version.to_string().as_bytes()),
    ]);
    servers.has_forge("1.12.2", "14.23.5.2860", &installer);
    servers.has_java(
        r#"#!/bin/sh
[ "$4" = --installServer ] || exit 3
[ -f "$3" ] || exit 4
grep -q library libraries/a/b/1/b-1.jar || exit 5
grep -q server libraries/net/minecraft/server/1.12.2/server.jar || exit 6
made=libraries/net/minecraftforge/forge/1.12.2-14.23.5.2860
mkdir -p $made
echo unix > $made/unix_args.txt
echo windows > $made/win_args.txt
touch run.sh run.bat user_jvm_args.txt loader-installer.jar.log forge-shim.jar
"#,
    );
    let forge = pinned(ModLoader::Forge, "14.23.5.2860");
    let folder = tempdir().unwrap();
    let start = put(&servers, &forge, folder.path()).await.unwrap();
    let made = "libraries/net/minecraftforge/forge/1.12.2-14.23.5.2860";
    let arguments = ServerStart::Arguments {
        unix: format!("{made}/unix_args.txt"),
        windows: format!("{made}/win_args.txt"),
    };
    assert_eq!(start, arguments);
    let left = std::fs::read_dir(folder.path()).unwrap();
    let mut left: Vec<_> = left.map(|it| it.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["forge-shim.jar", "libraries"]);

    servers.has_java("#!/bin/sh\nexit 1");
    let missing = pinned(ModLoader::Forge, "1");
    let folder = tempdir().unwrap();
    let error = put(&servers, &missing, folder.path()).await.unwrap_err();
    assert_eq!(user_facing(error).to_string(), "errorLoaderUnavailable");
}

/// The installer of a Forge for Minecraft 1.12 or older, which says it in another
/// way.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[tokio::test]
async fn forges_old_installer_runs_beside_what_it_needs_too() {
    let servers = Servers::new();
    let maven = servers.server.url("/maven/");
    for (name, sidecar) in [("sum", false), ("sidecar", true)] {
        let path = format!("/maven/a/{name}/1/{name}-1.jar");
        servers.has(&path, name);
        if sidecar {
            servers.has(&format!("{path}.sha1"), sha1(name));
        }
    }
    let installer = |sum: &str| {
        let profile = json!({
            "install": {
                "path": "net.minecraftforge:forge:1", "filePath": "forge.jar", "minecraft": "1.12.2",
            },
            "versionInfo": {"libraries": [
                {"name": "net.minecraftforge:forge:1", "url": maven},
                {"name": "a:client:1", "url": maven, "clientreq": true},
                {"name": "a:sum:1", "url": maven, "serverreq": true, "checksums": [sum, "other"]},
                {"name": "a:sidecar:1", "url": maven, "serverreq": true},
            ]},
        });
        jar(&[("install_profile.json", profile.to_string().as_bytes())])
    };
    let (right, wrong) = (installer(&sha1("sum")), installer(&sha1("another")));
    servers.has_forges(
        "1.12.2",
        &[("14.23.5.2847", &right), ("14.23.5.2846", &wrong)],
    );
    servers.has_java(
        "#!/bin/sh\n\
         grep -q sum libraries/a/sum/1/sum-1.jar || exit 5\n\
         grep -q sidecar libraries/a/sidecar/1/sidecar-1.jar || exit 6\n\
         grep -q server minecraft_server.1.12.2.jar || exit 7\n\
         touch forge-1.12.2-2.jar\n",
    );
    let folder = tempdir().unwrap();
    let forge = pinned(ModLoader::Forge, "14.23.5.2847");
    let start = put(&servers, &forge, folder.path()).await.unwrap();
    assert_eq!(start, ServerStart::Jar("forge-1.12.2-2.jar".into()));

    std::fs::remove_dir_all(servers.shared().libraries()).unwrap();
    let folder = tempdir().unwrap();
    let forge = pinned(ModLoader::Forge, "14.23.5.2846");
    let error = put(&servers, &forge, folder.path()).await.unwrap_err();
    assert_eq!(user_facing(error).to_string(), "errorChecksum");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[tokio::test]
async fn an_installer_that_fails_or_says_nothing_is_told() {
    let servers = Servers::new();
    let profile = json!({
        "install": {"path": "a:forge:1", "filePath": "forge.jar", "minecraft": "1.12.2"},
        "versionInfo": {"libraries": []},
    });
    let fails = jar(&[("install_profile.json", profile.to_string().as_bytes())]);
    let silent = jar(&[("install_profile.json", b"{}")]);
    servers.has_forges(
        "1.12.2",
        &[("14.23.5.2847", &fails), ("14.23.5.2846", &silent)],
    );
    servers.has_java("#!/bin/sh\necho no; exit 1");
    let (fails, silent) = (
        pinned(ModLoader::Forge, "14.23.5.2847"),
        pinned(ModLoader::Forge, "14.23.5.2846"),
    );
    let folder = tempdir().unwrap();
    let error = put(&servers, &fails, folder.path()).await.unwrap_err();
    assert!(format!("{error:#}").contains("no"));
    assert_eq!(user_facing(error).to_string(), "errorLoaderInstallFailed");
    let folder = tempdir().unwrap();
    let error = put(&servers, &silent, folder.path()).await.unwrap_err();
    assert_eq!(user_facing(error).to_string(), "errorBadResponse");
}

#[test]
fn a_server_is_started_by_a_jar_where_there_are_no_arguments() {
    let folder = tempdir().unwrap();
    std::fs::write(folder.path().join("minecraft_server.1.12.2.jar"), "").unwrap();
    assert!(find_start(folder.path()).is_err());
    std::fs::write(folder.path().join("forge-$(rm).jar"), "").unwrap();
    assert!(find_start(folder.path()).is_err());
    let jar = "forge-1.12.2-14.23.5.2860.jar";
    std::fs::write(folder.path().join(jar), "").unwrap();
    assert_eq!(
        find_start(folder.path()).unwrap(),
        ServerStart::Jar(jar.into())
    );
}
