//! The Java a game runs with: Mojang's own build for the version, Eclipse
//! Temurin where Mojang has none, or one the user has.
//!
//! What Quadrant installs is under `runtimes/<build>/<version>`, with a
//! `<version>.json` beside it that is written last. An update goes into a
//! folder of its own, so a game that runs keeps the Java it started with.

mod adoptium;
mod check;
mod installed;
mod mojang;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{
    files::{self, Check, OnTransfer},
    platform::{Arch, Platform},
    shared::Shared,
    version::JavaRequirement,
};
use crate::{Result, error::ErrorCode, fs::write_file_atomically, models::JavaChoice};

pub use check::check;
pub use installed::find_installed;

/// A Java that can start the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Java {
    /// The `java` program.
    pub program: PathBuf,
    pub major: u32,
    /// As it calls itself, `21.0.5` or `1.8.0_202`.
    pub version: String,
    pub vendor: Option<String>,
    pub arch: Option<Arch>,
    /// Whether Quadrant installed it and keeps it up to date.
    pub managed: bool,
}

/// What is written beside a Java that Quadrant installed.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    major: u32,
    version: String,
    vendor: String,
    /// The `java` program in the Java's folder, with slashes.
    program: String,
}

impl Record {
    fn path(folder: &Path) -> PathBuf {
        // Not `with_extension`, which takes a part of the version for one.
        let mut name = folder.file_name().unwrap_or_default().to_os_string();
        name.push(".json");
        folder.with_file_name(name)
    }

    fn write(&self, folder: &Path) -> Result<()> {
        let record = serde_json::to_vec_pretty(self)?;
        Ok(write_file_atomically(Self::path(folder), record)?)
    }

    /// The Java in `folder`, if it is complete.
    fn read(folder: &Path, platform: &Platform) -> Option<Java> {
        let record: Self = files::read_json(&Self::path(folder)).ok()?;
        let program = folder.join(super::paths::relative(&record.program).ok()?);
        program.is_file().then_some(Java {
            program,
            major: record.major,
            version: record.version,
            vendor: Some(record.vendor),
            arch: Some(platform.arch),
            managed: true,
        })
    }
}

/// A build of Java for one platform that Quadrant can install, with the folder
/// its versions go into.
fn build_folder(shared: &Shared, build: &str, platform: &Platform) -> PathBuf {
    let platform = format!("{}-{}", platform.os.name(), platform.arch.name());
    shared.runtimes().join(format!("{build}-{platform}"))
}

/// The Java that `choice` means for a version that asks for `required`, with
/// everything of it on the disk. `platform` is the one the version runs on.
/// Without the network an older installed build has to do.
pub async fn install(
    shared: &Shared,
    choice: &JavaChoice,
    required: &JavaRequirement,
    platform: &Platform,
    check: Check,
    report: OnTransfer<'_>,
) -> Result<Java> {
    let wanted = match choice {
        JavaChoice::Automatic => required.clone(),
        JavaChoice::Managed { major } => JavaRequirement {
            component: None,
            major: *major,
        },
        JavaChoice::Path { path } => return self::check::check(Path::new(path)).await,
    };
    let error = match install_wanted(shared, &wanted, platform, check, report).await {
        Ok(java) => return Ok(java),
        Err(error) => error,
    };
    let installed = installed_builds(shared, platform);
    match installed
        .into_iter()
        .find(|java| java.major == wanted.major)
    {
        Some(java) if crate::error::is_temporary(&error) => {
            log::warn!("Using the installed Java {}: {error:#}", java.version);
            Ok(java)
        }
        _ => Err(error),
    }
}

async fn install_wanted(
    shared: &Shared,
    wanted: &JavaRequirement,
    platform: &Platform,
    check: Check,
    report: OnTransfer<'_>,
) -> Result<Java> {
    if let Some(build) = mojang::find(shared, wanted, platform).await? {
        return mojang::install(shared, &build, platform, check, report).await;
    }
    // Everything since Java 9 runs on a later one too, and those with support
    // for years are the ones that are always there.
    let later = [17, 21, 25].into_iter();
    let majors = later.filter(|major| wanted.major > 8 && *major > wanted.major);
    for major in std::iter::once(wanted.major).chain(majors) {
        if let Some(build) = adoptium::find(shared, major, platform).await? {
            return adoptium::install(shared, &build, platform, check, report).await;
        }
    }
    Err(ErrorCode::JavaUnavailable.into())
}

/// Eclipse's Java for what runs on `major`, or `None` when there is none for
/// `platform`. It brings its own zlib, while Mojang's for Linux uses the
/// system's. That may be zlib-ng, which compresses to other bytes than the zlib
/// everybody else has.
pub(super) async fn install_temurin(
    shared: &Shared,
    major: u32,
    platform: &Platform,
    report: OnTransfer<'_>,
) -> Result<Option<Java>> {
    // Its 16 still used the system's, too.
    let major = if major == 16 { 17 } else { major };
    let Some(build) = adoptium::find(shared, major, platform).await? else {
        return Ok(None);
    };
    let java = adoptium::install(shared, &build, platform, Check::Quick, report).await?;
    Ok(Some(java))
}

/// The major versions that can be chosen for `platform`, the newest first.
pub async fn available_majors(shared: &Shared, platform: &Platform) -> Result<Vec<u32>> {
    let mut majors = mojang::majors(shared, platform).await?;
    // The list of what Temurin has isn't by platform, but these exist for all
    // but the oldest ones.
    if platform.arch != Arch::X86 {
        majors.extend([17, 21, 25]);
    }
    majors.sort_unstable_by(|a, b| b.cmp(a));
    majors.dedup();
    Ok(majors)
}

/// Every Java that Quadrant has installed for `platform`, the newest first.
pub fn installed_builds(shared: &Shared, platform: &Platform) -> Vec<Java> {
    let suffix = format!("-{}-{}", platform.os.name(), platform.arch.name());
    let mut found: Vec<_> = folders_in(&shared.runtimes())
        .into_iter()
        .filter(|build| {
            let name = build.file_name().unwrap_or_default().to_string_lossy();
            name.ends_with(&suffix)
        })
        .flat_map(|build| folders_in(&build))
        .filter_map(|folder| Record::read(&folder, platform))
        .collect();
    found.sort_by_cached_key(|java| std::cmp::Reverse(numbers(&java.version)));
    found
}

/// Deletes the versions of Java that an update has replaced, except for those
/// whose program is `in_use`. Returns how many went.
pub fn delete_replaced(shared: &Shared, in_use: &[PathBuf]) -> usize {
    let mut deleted = 0;
    for build in folders_in(&shared.runtimes()) {
        let mut versions = folders_in(&build);
        versions.retain(|folder| Record::path(folder).is_file());
        // The one that was completed last is the current one.
        versions.sort_by_cached_key(|folder| {
            let written = Record::path(folder)
                .metadata()
                .and_then(|file| file.modified());
            std::cmp::Reverse(written.ok())
        });
        for folder in versions.iter().skip(1) {
            if in_use.iter().any(|program| program.starts_with(folder)) {
                continue;
            }
            // The record first: without it, what is left is no Java.
            let result = std::fs::remove_file(Record::path(folder))
                .and_then(|()| std::fs::remove_dir_all(folder));
            match result {
                Ok(()) => deleted += 1,
                Err(error) => log::warn!("Couldn't delete {}: {error}", folder.display()),
            }
        }
    }
    deleted
}

fn folders_in(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

/// The numbers in a version, for comparing two.
fn numbers(version: &str) -> Vec<u32> {
    version
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|number| number.parse().ok())
        .collect()
}

/// The major version in `1.8.0_202`, `8u202`, `21.0.5+11` or `25-ea`.
fn major_of(version: &str) -> Option<u32> {
    match numbers(version)[..] {
        [1, major, ..] => Some(major),
        [major, ..] => Some(major),
        [] => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::platform::Os;
    use tempfile::tempdir;

    #[test]
    fn a_major_version_is_read_from_every_spelling() {
        for (version, major) in [
            ("1.8.0_202", Some(8)),
            ("8u202", Some(8)),
            ("8u51-cacert462b08", Some(8)),
            ("16.0.1.9.1", Some(16)),
            ("21.0.5+11", Some(21)),
            ("25-ea", Some(25)),
            ("unknown", None),
        ] {
            assert_eq!(major_of(version), major, "{version}");
        }
    }

    fn record(folder: &Path, version: &str) -> Java {
        std::fs::create_dir_all(folder.join("bin")).unwrap();
        std::fs::write(folder.join("bin/java"), "").unwrap();
        let record = Record {
            major: major_of(version).unwrap(),
            version: version.to_string(),
            vendor: "Mojang".to_string(),
            program: "bin/java".to_string(),
        };
        record.write(folder).unwrap();
        Record::read(folder, &linux()).unwrap()
    }

    fn linux() -> Platform {
        Platform {
            os: Os::Linux,
            arch: Arch::X64,
            os_version: String::new(),
        }
    }

    #[test]
    fn replaced_versions_go_unless_a_game_runs_on_them() {
        let dir = tempdir().unwrap();
        let shared = Shared::new(dir.path());
        let build = build_folder(&shared, "java-runtime-delta", &linux());
        let javas = ["21.0.1", "21.0.9", "21.0.13"].map(|version| {
            let java = record(&build.join(version), version);
            std::thread::sleep(std::time::Duration::from_millis(20));
            java
        });
        // Not finished, so it is none.
        std::fs::create_dir_all(build.join("21.0.99")).unwrap();
        let versions = || {
            installed_builds(&shared, &linux())
                .into_iter()
                .map(|java| java.version)
                .collect::<Vec<_>>()
        };
        assert_eq!(versions(), ["21.0.13", "21.0.9", "21.0.1"]);
        let mac = Platform {
            os: Os::MacOs,
            ..linux()
        };
        assert!(installed_builds(&shared, &mac).is_empty());

        assert_eq!(delete_replaced(&shared, &[javas[0].program.clone()]), 1);
        assert_eq!(versions(), ["21.0.13", "21.0.1"]);
        assert_eq!(delete_replaced(&shared, &[]), 1);
        assert_eq!(versions(), ["21.0.13"]);
        assert!(build.join("21.0.99").exists());
    }

    #[test]
    fn a_version_for_java_8_takes_no_other() {
        let requires = |major| JavaRequirement {
            component: None,
            major,
        };
        assert!(requires(8).accepts(8) && !requires(8).accepts(17));
        assert!(requires(17).accepts(21) && !requires(17).accepts(16));
    }
}
