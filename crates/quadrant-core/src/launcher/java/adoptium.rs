//! Eclipse Temurin, for the platforms that Mojang has no Java for.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::Deserialize;

use super::{Java, Record, build_folder, folders_in};
use crate::{
    Result,
    error::ErrorCode,
    launcher::{
        files::{self, Check, Expected, FileJob, OnTransfer},
        manifest::RELAXED,
        natives::PartialFolder,
        paths::{self, untrusted},
        platform::{Arch, Os, Platform},
        shared::Shared,
    },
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

pub(super) struct Build {
    major: u32,
    asset: Asset,
}

/// Temurin's newest build of `major`, or `None` when it has none for
/// `platform`.
pub(super) async fn find(
    shared: &Shared,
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
    // A few versions exist only with the compiler.
    for image in ["jre", "jdk"] {
        let url = format!(
            "{}/v3/assets/latest/{major}/hotspot?os={os}&architecture={arch}&image_type={image}&vendor=eclipse",
            shared.sources.adoptium
        );
        let path = shared
            .runtimes()
            .join(format!("temurin-{major}-{image}-{os}-{arch}.json"));
        let assets = match files::cached_list::<Vec<Asset>>(&url, &path, RELAXED).await {
            // How it answers for a version it never had.
            Err(error) if crate::error::is_not_found(&error) => Vec::new(),
            assets => assets?,
        };
        if let Some(asset) = assets.into_iter().next() {
            return Ok(Some(Build { major, asset }));
        }
    }
    Ok(None)
}

pub(super) async fn install(
    shared: &Shared,
    build: &Build,
    platform: &Platform,
    check: Check,
    report: OnTransfer<'_>,
) -> Result<Java> {
    let Asset {
        release_name,
        binary: Binary { package },
    } = &build.asset;
    let parent = build_folder(shared, &format!("temurin-{}", build.major), platform);
    let folder = parent.join(paths::file_name(release_name)?);
    if check == Check::Quick
        && let Some(java) = Record::read(&folder, platform)
    {
        return Ok(java);
    }
    let archive = FileJob {
        url: Some(package.link.clone()),
        path: parent.join(paths::file_name(&package.name)?),
        size: Some(package.size),
        expected: Expected::Sha256(package.checksum.to_ascii_lowercase()),
        executable: false,
    };
    let path = archive.path.clone();
    files::fetch_all(vec![archive], Check::Full, report).await?;

    let record = Record {
        major: build.major,
        version: release_name
            .trim_start_matches("jdk")
            .trim_start_matches('-')
            .to_string(),
        vendor: "Eclipse Temurin".to_string(),
        program: String::new(),
    };
    let (runs_on, to) = (platform.clone(), folder.clone());
    tokio::task::spawn_blocking(move || {
        let result = unpack(&path, &to, record, &runs_on);
        let _ = std::fs::remove_file(&path);
        result
    })
    .await??;
    Record::read(&folder, platform)
        .ok_or_else(|| untrusted(format!("{release_name} has no program")))
}

/// Unpacks `archive` to `folder` and writes its `record`.
fn unpack(archive: &Path, folder: &Path, mut record: Record, platform: &Platform) -> Result<()> {
    let partial = PartialFolder::beside(folder)?;
    let file = std::io::BufReader::new(std::fs::File::open(archive)?);
    // Both keep every entry inside the folder.
    if archive
        .extension()
        .is_some_and(|extension| extension == "zip")
    {
        zip::ZipArchive::new(file)
            .and_then(|mut archive| archive.extract(&partial.0))
            .context(ErrorCode::BadResponse)?;
    } else {
        tar::Archive::new(flate2::read::GzDecoder::new(file)).unpack(&partial.0)?;
    }
    record.program = find_program(&partial.0, platform)
        .ok_or_else(|| untrusted(format!("{} has no Java", archive.display())))?;
    partial.repair(folder)?;
    record.write(folder)
}

/// The `java` program, with slashes. Everything is in a folder named after the
/// release, and on macOS in `Contents/Home` in there.
fn find_program(unpacked: &Path, platform: &Platform) -> Option<String> {
    folders_in(unpacked).into_iter().find_map(|top| {
        let homes: [PathBuf; 2] = [top.clone(), top.join("Contents").join("Home")];
        homes.into_iter().find_map(|home| {
            let program = home.join("bin").join(platform.os.java_program());
            let parts = program.strip_prefix(unpacked).ok()?.iter();
            let parts: Option<Vec<_>> = parts.map(|part| part.to_str()).collect();
            program.is_file().then_some(parts?.join("/"))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        launcher::{java, sources::Sources, version::JavaRequirement},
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
    async fn what_mojang_does_not_build_comes_from_temurin() {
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
                component: None,
                major,
            };
            java::install(
                &shared,
                &JavaChoice::Automatic,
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
}
