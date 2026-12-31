//! A stand-in for the servers that loaders are installed from.

use std::{io::Write as _, path::PathBuf};

use httpmock::prelude::*;
use serde_json::json;
use sha1::{Digest as _, Sha1};
use tempfile::{TempDir, tempdir};
use zip::write::SimpleFileOptions;

use super::*;
use crate::{error::user_facing, launcher::sources::Sources};

const MAVEN: &str = "/forge/net/minecraftforge/forge";

pub(super) fn sha1(contents: impl AsRef<[u8]>) -> String {
    hex::encode(Sha1::digest(contents))
}

pub(super) fn jar(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, contents) in entries {
        archive
            .start_file(*name, SimpleFileOptions::default())
            .unwrap();
        archive.write_all(contents).unwrap();
    }
    archive.finish().unwrap().into_inner()
}

/// Everybody a loader is installed from, with two Minecraft versions.
pub(super) struct Servers {
    pub server: MockServer,
    dir: TempDir,
}

impl Servers {
    pub fn new() -> Self {
        let servers = Self {
            server: MockServer::start(),
            dir: tempdir().unwrap(),
        };
        let index = r#"{"objects": {}}"#;
        let game = jar(&[("META-INF/MOJANG.SF", b"signed"), ("a.class", b"game")]);
        servers.has("/index.json", index);
        servers.has("/client.jar", &game);
        let file = |path: &str, contents: &[u8]| {
            json!({
                "id": "legacy",
                "url": servers.server.url(path),
                "sha1": sha1(contents),
                "size": contents.len(),
            })
        };
        let versions = ["1.12.2", "1.5.2"].map(|id| {
            let version = json!({
                "id": id,
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "minecraftArguments": "--username ${auth_player_name}",
                "libraries": [],
                "assetIndex": file("/index.json", index.as_bytes()),
                "downloads": {"client": file("/client.jar", &game)},
            });
            let version = version.to_string();
            let path = format!("/{id}.json");
            servers.has(&path, &version);
            json!({
                "id": id,
                "type": "release",
                "releaseTime": "2017-09-18T08:39:46+00:00",
                "url": servers.server.url(&path),
                "sha1": sha1(&version),
            })
        });
        let list = json!({
            "latest": {"release": "1.12.2", "snapshot": "1.12.2"},
            "versions": versions,
        });
        servers.has("/version_manifest_v2.json", list.to_string());
        servers
    }

    pub fn has(&self, path: &str, body: impl AsRef<[u8]>) {
        self.answers(path, 200, body);
    }

    /// A later answer for the same path doesn't count.
    pub fn answers(&self, path: &str, status: u16, body: impl AsRef<[u8]>) {
        self.server.mock(|when, then| {
            when.method(GET).path(path);
            then.status(status).body(body);
        });
    }

    pub fn has_fabric(&self, versions: &[&str]) {
        self.has("/fabric/versions/game", r#"[{"version": "1.12.2"}]"#);
        let versions: Vec<_> = versions
            .iter()
            .map(|version| json!({"version": version}))
            .collect();
        self.has("/fabric/versions/loader", json!(versions).to_string());
    }

    pub fn has_fabric_profile(&self, version: &str) {
        let profile = json!({
            "id": format!("fabric-loader-{version}-1.12.2"),
            "inheritsFrom": "1.12.2",
            "mainClass": "Knot",
            "libraries": [],
        });
        let path = format!("/fabric/versions/loader/1.12.2/{version}/profile/json");
        self.has(&path, profile.to_string());
    }

    pub fn has_forge(&self, minecraft: &str, version: &str, installer: &[u8]) {
        self.has_forges(minecraft, &[(version, installer)]);
    }

    /// Several versions, the first of them recommended.
    pub fn has_forges(&self, minecraft: &str, installers: &[(&str, &[u8])]) {
        let mut list = String::new();
        for (version, installer) in installers {
            let published = format!("{minecraft}-{version}");
            list.push_str(&format!("<version>{published}</version>"));
            let path = format!("{MAVEN}/{published}/forge-{published}-installer.jar");
            self.has(&path, installer);
            self.has(&format!("{path}.sha1"), sha1(installer));
        }
        self.has(&format!("{MAVEN}/maven-metadata.xml"), list);
        let marks = json!({"promos": {format!("{minecraft}-recommended"): installers[0].0}});
        self.has("/forge-marks.json", marks.to_string());
    }

    pub fn shared(&self) -> Shared {
        Shared::with_sources(self.dir.path(), Sources::at(&self.server.base_url()))
    }

    /// The same files without a network.
    pub fn offline(&self) -> Shared {
        Shared::with_sources(self.dir.path(), Sources::at("http://127.0.0.1:1"))
    }

    pub fn forget_lists(&self) {
        std::fs::remove_dir_all(self.shared().loaders().join("lists")).unwrap();
    }

    pub fn library(&self, path: &str) -> PathBuf {
        self.shared().libraries().join(path)
    }
}

pub(super) fn latest(kind: ModLoader) -> InstanceLoader {
    InstanceLoader {
        kind,
        version: LoaderVersion::Latest,
    }
}

pub(super) fn exactly(kind: ModLoader, version: &str) -> InstanceLoader {
    let version = version.to_string();
    InstanceLoader {
        kind,
        version: LoaderVersion::Exact { version },
    }
}

pub(super) async fn get(
    shared: &Shared,
    minecraft: &str,
    wanted: &InstanceLoader,
) -> Result<InstalledGame> {
    install(shared, minecraft, Some(wanted), None, Check::Quick, &|_| {}).await
}

pub(super) async fn code(shared: &Shared, minecraft: &str, wanted: &InstanceLoader) -> String {
    let error = get(shared, minecraft, wanted).await.unwrap_err();
    user_facing(error).to_string()
}
