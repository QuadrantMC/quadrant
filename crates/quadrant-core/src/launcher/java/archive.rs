//! A Java that comes as one archive, as every vendor but Mojang offers it.

use std::path::{Path, PathBuf};

use anyhow::Context as _;

use super::{Java, Record, build_folder, folders_in};
use crate::{
    Result,
    error::ErrorCode,
    launcher::{
        files::{self, Check, Expected, FileJob, OnTransfer},
        natives::PartialFolder,
        paths::{self, untrusted},
        platform::Platform,
        shared::Shared,
    },
    models::JavaVendor,
};

/// One build that can be installed.
pub(super) struct Build {
    pub vendor: JavaVendor,
    pub major: u32,
    /// The vendor's name for it, which its folder gets.
    pub release: String,
    pub version: String,
    pub archive: Archive,
}

pub(super) struct Archive {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

pub(super) async fn install(
    shared: &Shared,
    build: &Build,
    platform: &Platform,
    check: Check,
    report: OnTransfer<'_>,
) -> Result<Java> {
    let Build {
        vendor,
        major,
        release,
        archive,
        ..
    } = build;
    let parent = build_folder(shared, &format!("{}-{major}", vendor.id()), platform);
    let folder = parent.join(paths::file_name(release)?);
    if check == Check::Quick
        && let Some(java) = Record::read(&folder, platform)
    {
        return Ok(java);
    }
    let archive = FileJob {
        url: Some(archive.url.clone()),
        path: parent.join(paths::file_name(&archive.name)?),
        size: Some(archive.size),
        expected: Expected::Sha256(archive.sha256.to_ascii_lowercase()),
        executable: false,
    };
    let path = archive.path.clone();
    files::fetch_all(vec![archive], Check::Full, report).await?;

    let record = Record {
        major: *major,
        version: build.version.clone(),
        vendor: vendor.name().to_string(),
        program: String::new(),
    };
    let (runs_on, to) = (platform.clone(), folder.clone());
    tokio::task::spawn_blocking(move || {
        let result = unpack(&path, &to, record, &runs_on);
        let _ = std::fs::remove_file(&path);
        result
    })
    .await??;
    Record::read(&folder, platform).ok_or_else(|| untrusted(format!("{release} has no program")))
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
