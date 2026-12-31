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
    binary: Binary,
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

/// The newest build of `major` that `publisher` has, or `None` when it has none
/// for `platform`.
pub(super) async fn find(
    shared: &Shared,
    publisher: Publisher,
    major: u32,
    platform: &Platform,
) -> Result<Option<Build>> {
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
        let url = format!(
            "{source}/v3/assets/latest/{major}/{machine}?os={os}&architecture={arch}&image_type={image}{rest}"
        );
        let path = shared
            .runtimes()
            .join(format!("{}-{major}-{image}-{os}-{arch}.json", vendor.id()));
        let assets = match files::cached_list::<Vec<Asset>>(&url, &path, RELAXED).await {
            // How it answers for a version it never had.
            Err(error) if crate::error::is_not_found(&error) => Vec::new(),
            assets => assets?,
        };
        // Semeru's list still has old builds of AdoptOpenJDK's, at times first.
        let is_old = |asset: &Asset| {
            publisher == Publisher::Semeru && !asset.binary.package.link.contains("semeru")
        };
        if let Some(asset) = assets.into_iter().min_by_key(is_old) {
            let package = asset.binary.package;
            let version = asset.release_name.trim_start_matches("jdk");
            return Ok(Some(Build {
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
            }));
        }
    }
    Ok(None)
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
            let choice = JavaChoice::Managed { vendor, major: 21 };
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
}
