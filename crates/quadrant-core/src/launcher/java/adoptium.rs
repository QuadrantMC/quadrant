//! Eclipse Temurin and IBM Semeru, whose lists have the same format.

use serde::Deserialize;

use super::archive::{Archive, Build};
use crate::{
    Result,
    launcher::{
        files,
        manifest::RELAXED,
        platform::{Arch, Os, Platform},
        shared::Shared,
    },
    models::JavaVendor,
};

#[derive(Debug, Clone, Deserialize)]
struct Asset {
    release_name: String,
    /// In the list of the newest.
    binary: Option<Binary>,
    /// In the list of every release.
    #[serde(default)]
    binaries: Vec<Binary>,
}

#[derive(Debug, Clone, Deserialize)]
struct Binary {
    package: Package,
}

#[derive(Debug, Clone, Deserialize)]
struct Package {
    /// SHA-256.
    checksum: String,
    link: String,
    name: String,
    size: u64,
}

/// A vendor with a list of this format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Publisher {
    Temurin,
    Semeru,
}

/// As many as the server puts on a page.
const PAGE: usize = 20;
/// More than any version has.
const MOST_PAGES: usize = 10;

/// The newest build of `major` that `publisher` has, or `None` when it has none
/// for `platform`.
pub(super) async fn find(
    shared: &Shared,
    publisher: Publisher,
    major: u32,
    platform: &Platform,
) -> Result<Option<Build>> {
    let builds = list(shared, publisher, major, platform, false).await?;
    Ok(builds.into_iter().next())
}

/// Every release of `major` that `publisher` has for `platform`, the newest
/// first.
pub(super) async fn releases(
    shared: &Shared,
    publisher: Publisher,
    major: u32,
    platform: &Platform,
) -> Result<Vec<Build>> {
    list(shared, publisher, major, platform, true).await
}

async fn list(
    shared: &Shared,
    publisher: Publisher,
    major: u32,
    platform: &Platform,
    every: bool,
) -> Result<Vec<Build>> {
    let os = match platform.os {
        Os::Linux => "linux",
        Os::MacOs => "mac",
        Os::Windows => "windows",
    };
    let arch = match platform.arch {
        Arch::X86 => "x86",
        Arch::X64 => "x64",
        Arch::Arm => "arm",
        Arch::Arm64 => "aarch64",
    };
    let (vendor, source, machine, rest) = match publisher {
        Publisher::Temurin => (
            JavaVendor::Temurin,
            &shared.sources.adoptium,
            "hotspot",
            "&vendor=eclipse",
        ),
        Publisher::Semeru => (JavaVendor::Semeru, &shared.sources.semeru, "openj9", ""),
    };
    // A few versions exist only with the compiler.
    for image in ["jre", "jdk"] {
        let query = format!("os={os}&architecture={arch}&image_type={image}{rest}");
        let name = format!("{}-{major}-{image}-{os}-{arch}", vendor.id());
        let assets = if every {
            let mut assets = Vec::new();
            for page in 0..MOST_PAGES {
                let url = format!(
                    "{source}/v3/assets/feature_releases/{major}/ga?{query}&jvm_impl={machine}&page={page}&page_size={PAGE}&sort_order=DESC"
                );
                let more = read(shared, &url, &format!("{name}-all-{page}.json")).await?;
                let is_last = more.len() < PAGE;
                assets.extend(more);
                if is_last {
                    break;
                }
            }
            assets
        } else {
            let url = format!("{source}/v3/assets/latest/{major}/{machine}?{query}");
            read(shared, &url, &format!("{name}.json")).await?
        };
        // Semeru's list still has old builds of AdoptOpenJDK's, at times first.
        let is_old =
            |build: &Build| publisher == Publisher::Semeru && !build.archive.url.contains("semeru");
        let mut builds: Vec<_> = assets
            .into_iter()
            .filter_map(|asset| build(vendor, major, asset))
            .collect();
        builds.sort_by_key(is_old);
        if every {
            builds.retain(|build| !is_old(build));
        }
        if !builds.is_empty() {
            return Ok(builds);
        }
    }
    Ok(Vec::new())
}

async fn read(shared: &Shared, url: &str, name: &str) -> Result<Vec<Asset>> {
    let path = shared.runtimes().join(name);
    match files::cached_list(url, &path, RELAXED).await {
        // How it answers for a version it never had, and after the last page.
        Err(error) if crate::error::is_not_found(&error) => Ok(Vec::new()),
        assets => assets,
    }
}

fn build(vendor: JavaVendor, major: u32, asset: Asset) -> Option<Build> {
    let package = asset.binary.or(asset.binaries.into_iter().next())?.package;
    let version = asset.release_name.trim_start_matches("jdk");
    Some(Build {
        vendor,
        major,
        version: version.trim_start_matches('-').to_string(),
        release: asset.release_name,
        archive: Archive {
            name: package.name,
            url: package.link,
            size: package.size,
            sha256: package.checksum,
        },
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{
        launcher::{files::Check, java, sources::Sources, version::JavaRequirement},
        models::JavaChoice,
    };
    use httpmock::prelude::*;
    use serde_json::json;
    use sha2::{Digest as _, Sha256};
    use tempfile::tempdir;

    fn archive() -> Vec<u8> {
        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut archive = tar::Builder::new(gzip);
        for file in ["bin/java", "lib/modules"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(7);
            header.set_mode(0o755);
            let path = format!("jdk-21-jre/{file}");
            archive
                .append_data(&mut header, path, &b"program"[..])
                .unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    #[tokio::test]
    async fn temurin_comes_first_and_is_repaired() {
        let server = MockServer::start();
        let dir = tempdir().unwrap();
        let shared = Shared::with_sources(dir.path(), Sources::at(&server.base_url()));
        server.mock(|when, then| {
            when.path("/java/all.json");
            then.status(200).body("{\"linux\": {}}");
        });
        let archive = archive();
        let assets = json!([{"release_name": "jdk-21.0.5+11", "binary": {"package": {
            "checksum": hex::encode(Sha256::digest(&archive)), "size": archive.len(),
            "name": "jre.tar.gz", "link": server.url("/jre.tar.gz")}}}]);
        server.mock(|when, then| {
            when.path("/jre.tar.gz");
            then.status(200).body(&archive);
        });
        server.mock(|when, then| {
            when.path("/adoptium/v3/assets/latest/21/hotspot")
                .query_param("architecture", "aarch64")
                .query_param("image_type", "jre");
            then.status(200).body(assets.to_string());
        });
        let arm = Platform {
            os: Os::Linux,
            arch: Arch::Arm64,
            os_version: String::new(),
        };
        let install = async |major, check| {
            let wanted = JavaRequirement {
                major,
                ..JavaRequirement::default()
            };
            java::install(
                &shared,
                &JavaChoice::default(),
                &wanted,
                &arm,
                check,
                &|_| {},
            )
            .await
        };
        let java = install(21, Check::Quick).await.unwrap();
        assert_eq!((java.major, java.version.as_str()), (21, "21.0.5+11"));
        assert_eq!(std::fs::read(&java.program).unwrap(), b"program");
        let folder = java.program.ancestors().nth(4).unwrap();
        assert!(!folder.join("jre.tar.gz").exists());

        // A repair leaves alone what is right, since a game may run on it.
        let intact = java.program.ancestors().nth(2).unwrap().join("lib/modules");
        let made = |file: &Path| file.metadata().unwrap().created().unwrap();
        let before = made(&intact);
        std::fs::write(&java.program, "damaged").unwrap();
        assert_eq!(install(21, Check::Full).await.unwrap(), java);
        assert_eq!(std::fs::read(&java.program).unwrap(), b"program");
        assert_eq!(made(&intact), before);
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 2);
        // 20 is gone and 21 does as well, but nothing stands in for 8.
        assert_eq!(install(20, Check::Quick).await.unwrap(), java);
        let refused = install(8, Check::Quick).await.unwrap_err();
        assert_eq!(refused.to_string(), "errorJavaUnavailable");
    }

    #[tokio::test]
    async fn a_chosen_vendor_is_the_only_one_asked() {
        let server = MockServer::start();
        let dir = tempdir().unwrap();
        let shared = Shared::with_sources(dir.path(), Sources::at(&server.base_url()));
        let archive = archive();
        let asset = |release: &str, path: &str| {
            json!({"release_name": release, "binary": {"package": {
                "checksum": hex::encode(Sha256::digest(&archive)), "size": archive.len(),
                "name": "jre.tar.gz", "link": server.url(path)}}})
        };
        let assets = json!([
            asset("jdk-21.0.1", "/openjdk/jre.tar.gz"),
            asset("jdk-21.0.13.0", "/semeru/jre.tar.gz"),
        ]);
        server.mock(|when, then| {
            when.path_suffix("/jre.tar.gz");
            then.status(200).body(&archive);
        });
        server.mock(|when, then| {
            when.path("/semeru/v3/assets/latest/21/openj9");
            then.status(200).body(assets.to_string());
        });
        server.mock(|when, then| {
            when.path("/java/all.json");
            then.status(200).body("{\"linux\": {}}");
        });
        let temurin = |major: u32| {
            server.mock(|when, then| {
                when.path(format!("/adoptium/v3/assets/latest/{major}/hotspot"));
                then.status(200).body(assets.to_string());
            });
        };
        let linux = Platform {
            os: Os::Linux,
            arch: Arch::X64,
            os_version: String::new(),
        };
        let install = async |vendor| {
            let choice = JavaChoice::Managed {
                vendor,
                major: 21,
                version: None,
            };
            let required = JavaRequirement::default();
            let quick = Check::Quick;
            java::install(&shared, &choice, &required, &linux, quick, &|_| {}).await
        };
        let java = install(JavaVendor::Semeru).await.unwrap();
        assert_eq!(java.vendor.as_deref(), Some("IBM Semeru"));
        assert_eq!(java.version, "21.0.13.0");
        // One that is preferred is asked first, and others are when it has none.
        let prefer = async |vendor, major| {
            let choice = JavaChoice::Automatic {
                vendor: Some(vendor),
            };
            let required = JavaRequirement {
                major,
                ..JavaRequirement::default()
            };
            let quick = Check::Quick;
            java::install(&shared, &choice, &required, &linux, quick, &|_| {}).await
        };
        assert_eq!(prefer(JavaVendor::Semeru, 21).await.unwrap(), java);
        temurin(17);
        let other = prefer(JavaVendor::Semeru, 17).await.unwrap();
        assert_eq!(other.vendor.as_deref(), Some("Eclipse Temurin"));
        // Nor does it have to answer.
        server.mock(|when, then| {
            when.path("/semeru/v3/assets/latest/11/openj9");
            then.status(503);
        });
        let refused = prefer(JavaVendor::Semeru, 11).await.unwrap_err();
        assert!(crate::error::is_temporary(&refused), "{refused:#}");
        temurin(11);
        let other = prefer(JavaVendor::Semeru, 11).await.unwrap();
        assert_eq!(other.vendor.as_deref(), Some("Eclipse Temurin"));
        // Its Java 21 is there, but another vendor's was wanted.
        for vendor in [JavaVendor::Temurin, JavaVendor::Zulu] {
            let refused = install(vendor).await.unwrap_err();
            assert_eq!(refused.to_string(), "errorJavaUnavailable");
        }
    }

    /// The newest is followed, and a chosen release stays as it is.
    #[tokio::test]
    async fn an_update_replaces_all_but_a_chosen_release() {
        let server = MockServer::start();
        let dir = tempdir().unwrap();
        let shared = Shared::with_sources(dir.path(), Sources::at(&server.base_url()));
        let archive = archive();
        server.mock(|when, then| {
            when.path("/jre.tar.gz");
            then.status(200).body(&archive);
        });
        let binary = json!({"package": {
            "checksum": hex::encode(Sha256::digest(&archive)), "size": archive.len(),
            "name": "jre.tar.gz", "link": server.url("/jre.tar.gz")}});
        let latest = |release: &str| {
            let list = json!([{"release_name": release, "binary": binary}]);
            server.mock(|when, then| {
                when.path("/adoptium/v3/assets/latest/21/hotspot");
                then.status(200).body(list.to_string());
            })
        };
        // A full page is followed by another.
        let pages = (1..=21).rev().map(|patch| format!("jdk-21.0.{patch}+1"));
        let pages: Vec<_> = pages
            .map(|release| json!({"release_name": release, "binaries": [binary]}))
            .collect();
        for (number, page) in pages.chunks(PAGE).enumerate() {
            let page = json!(page).to_string();
            server.mock(|when, then| {
                when.path("/adoptium/v3/assets/feature_releases/21/ga")
                    .query_param("image_type", "jre")
                    .query_param("page", number.to_string());
                then.status(200).body(page);
            });
        }
        let linux = Platform {
            os: Os::Linux,
            arch: Arch::X64,
            os_version: String::new(),
        };
        let choice = |version: Option<&str>| JavaChoice::Managed {
            vendor: JavaVendor::Temurin,
            major: 21,
            version: version.map(str::to_string),
        };
        let install = async |version, check| {
            let (choice, any) = (choice(version), JavaRequirement::default());
            java::install(&shared, &choice, &any, &linux, check, &|_| {}).await
        };
        let names = java::releases(&shared, JavaVendor::Temurin, 21, &linux).await;
        let names = names.unwrap();
        assert_eq!((names.len(), names[0].as_str()), (21, "21.0.21+1"));
        assert_eq!(names[20], "21.0.1+1");

        let mut list = latest("jdk-21.0.20+1");
        let newest = install(None, Check::Quick).await.unwrap();
        assert_eq!(newest.version, "21.0.20+1");
        // The whole name isn't needed, and 21.0.1 is none of 21.0.10 and later.
        let chosen = install(Some("21.0.1"), Check::Quick).await.unwrap();
        assert_eq!(chosen.version, "21.0.1+1");
        let refused = install(Some("21.0.99"), Check::Quick).await.unwrap_err();
        assert_eq!(refused.to_string(), "errorJavaUnavailable");

        list.delete();
        latest("jdk-21.0.21+1");
        std::fs::remove_file(shared.runtimes().join("temurin-21-jre-linux-x64.json")).unwrap();
        let updated = install(None, Check::Quick).await.unwrap();
        assert_eq!(updated.version, "21.0.21+1");
        let choices = [choice(None), choice(Some("21.0.1"))];
        assert_eq!(java::delete_replaced(&shared, &choices, &[]), 1);
        assert!(!newest.program.exists());
        assert!(updated.program.exists() && chosen.program.exists());
        for check in [Check::Quick, Check::Full] {
            assert_eq!(install(Some("21.0.1"), check).await.unwrap(), chosen);
        }
        // Once nothing wants it, it goes, with what a stopped download left.
        let build = chosen.program.ancestors().nth(4).unwrap();
        std::fs::write(build.join("rest"), "").unwrap();
        assert_eq!(java::delete_replaced(&shared, &choices[..1], &[]), 1);
        assert!(!build.exists() && updated.program.exists());
    }
}
