//! The Java a game runs with: Eclipse Temurin, Mojang's own build for the
//! version where Temurin has none, one of the vendor and version the user chose,
//! or one that is on the computer.
//!
//! What Quadrant installs is under `runtimes/<build>/<version>`, with a
//! `<version>.json` beside it that is written last. An update goes into a
//! folder of its own, so a game that runs keeps the Java it started with. A
//! release that was chosen is a build of its own, `pinned-<vendor>-<release>`,
//! so that no update finds it.

mod adoptium;
mod archive;
mod check;
mod fit;
mod installed;
mod leftovers;
mod mojang;
mod zulu;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{
    files::{self, Check, OnTransfer},
    paths,
    platform::{Arch, Os, Platform},
    shared::Shared,
    version::JavaRequirement,
};
use crate::{
    Result,
    error::ErrorCode,
    fs::write_file_atomically,
    models::{JavaChoice, JavaVendor},
};

use adoptium::Publisher;

pub use check::{check, program_at};
pub use fit::{WrongJava, misfit};
pub use installed::{find_installed, in_folder};
pub use leftovers::{forget_leftovers, leftovers};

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
        let program = folder.join(paths::relative(&record.program).ok()?);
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

/// What the folder of a chosen release starts with.
const PINNED: &str = "pinned-";

/// The name of the build that is only the release `version`.
fn pinned(vendor: JavaVendor, version: &str) -> String {
    format!("{PINNED}{}-{version}", vendor.id())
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
    // A chosen release never changes, so nobody has to be asked about it again.
    let pin = match choice.pin() {
        Some((vendor, version)) => {
            let name = pinned(vendor, version);
            Some(build_folder(shared, paths::file_name(&name)?, platform))
        }
        None => None,
    };
    let there = pin.as_ref().and_then(|pin| {
        let mut folders = folders_in(pin).into_iter();
        folders.find_map(|folder| Record::read(&folder, platform))
    });
    if check == Check::Quick
        && let Some(java) = &there
    {
        return Ok(java.clone());
    }
    let (found, major) = match choice {
        JavaChoice::Automatic { vendor } => {
            let found = find_automatic(shared, *vendor, required, platform).await;
            (found, required.major)
        }
        JavaChoice::Managed {
            vendor,
            major,
            version,
        } => {
            let found = match version {
                Some(version) => find_release(shared, *vendor, *major, version, platform).await,
                None => find_of(shared, *vendor, *major, platform).await,
            };
            (found, *major)
        }
        JavaChoice::Path { path } => return self::check::check(Path::new(path)).await,
    };
    let installed = match found {
        Ok(Some(found)) => {
            let folder = match pin {
                Some(pin) => pin,
                None => found.folder(shared, platform)?,
            };
            found.install(&folder, platform, check, report).await
        }
        // Its vendor may not offer a chosen release any more.
        Ok(None) => return there.ok_or_else(|| ErrorCode::JavaUnavailable.into()),
        Err(error) => Err(error),
    };
    let error = match installed {
        Ok(java) => return Ok(java),
        Err(error) => error,
    };
    if choice.pin().is_some() {
        return match there {
            Some(java) if crate::error::is_temporary(&error) => Ok(java),
            _ => Err(error),
        };
    }
    let mut installed = installed_builds(shared, platform);
    installed.retain(|java| java.major == major);
    let chosen = choice.vendor().and_then(|vendor| {
        let is_theirs = |java: &Java| java.vendor.as_deref() == Some(vendor.name());
        installed.iter().position(is_theirs)
    });
    let stand_in = match (chosen, choice) {
        (Some(chosen), _) => Some(installed.swap_remove(chosen)),
        (None, JavaChoice::Managed { .. }) => None,
        (None, _) => installed.into_iter().next(),
    };
    match stand_in {
        Some(java) if crate::error::is_temporary(&error) => {
            log::warn!("Using the installed Java {}: {error:#}", java.version);
            Ok(java)
        }
        _ => Err(error),
    }
}

enum Found {
    Archive(archive::Build),
    Mojang(mojang::Build),
}

impl Found {
    fn version(&self) -> &str {
        match self {
            Self::Archive(build) => &build.version,
            Self::Mojang(build) => build.version(),
        }
    }

    /// Where the versions of this build go, each of which replaces the one
    /// before it.
    fn folder(&self, shared: &Shared, platform: &Platform) -> Result<PathBuf> {
        Ok(match self {
            Self::Archive(build) => archive_folder(shared, build, platform),
            Self::Mojang(build) => {
                build_folder(shared, paths::file_name(&build.component)?, platform)
            }
        })
    }

    async fn install(
        &self,
        folder: &Path,
        platform: &Platform,
        check: Check,
        report: OnTransfer<'_>,
    ) -> Result<Java> {
        match self {
            Self::Archive(build) => archive::install(folder, build, platform, check, report).await,
            Self::Mojang(build) => mojang::install(folder, build, platform, check, report).await,
        }
    }
}

fn archive_folder(shared: &Shared, build: &archive::Build, platform: &Platform) -> PathBuf {
    let name = format!("{}-{}", build.vendor.id(), build.major);
    build_folder(shared, &name, platform)
}

/// Whom to ask for the build that suits a version best, with `preferred` first.
/// What breaks on newer builds gets Mojang's old ones all the same.
fn automatic_order(preferred: Option<JavaVendor>, wants_old_builds: bool) -> Vec<JavaVendor> {
    use JavaVendor::{Mojang, Temurin, Zulu};
    let mut order = Vec::new();
    let first = wants_old_builds.then_some(Mojang).into_iter();
    for vendor in first.chain(preferred).chain([Temurin, Mojang, Zulu]) {
        if !order.contains(&vendor) {
            order.push(vendor);
        }
    }
    order
}

/// The build that suits a version best, `preferred`'s where they have one and
/// can be asked.
async fn find_automatic(
    shared: &Shared,
    preferred: Option<JavaVendor>,
    required: &JavaRequirement,
    platform: &Platform,
) -> Result<Option<Found>> {
    let major = required.major;
    let mut unanswered = None;
    for vendor in automatic_order(preferred, required.wants_old_builds) {
        let found = match vendor {
            JavaVendor::Mojang => mojang::find(shared, required, platform)
                .await
                .map(|build| build.map(Found::Mojang)),
            vendor => find_of(shared, vendor, major, platform).await,
        };
        match found {
            Ok(None) => {}
            Err(error) if Some(vendor) == preferred && crate::error::is_temporary(&error) => {
                log::warn!("Couldn't ask {}: {error:#}", vendor.name());
                unanswered = Some(error);
            }
            found => return found,
        }
    }
    if let Some(error) = unanswered {
        return Err(error);
    }
    // Everything since Java 9 runs on a later one too, and those with support
    // for years are the ones that are always there.
    let later = [17, 21, 25].into_iter();
    for later in later.filter(|later| major > 8 && *later > major) {
        for vendor in preferred.into_iter().chain([JavaVendor::Temurin]) {
            let found = find_of(shared, vendor, later, platform).await?;
            if found.is_some() {
                return Ok(found);
            }
        }
    }
    Ok(None)
}

/// The newest build of `major` that `vendor` has for `platform`.
async fn find_of(
    shared: &Shared,
    vendor: JavaVendor,
    major: u32,
    platform: &Platform,
) -> Result<Option<Found>> {
    let build = match vendor {
        JavaVendor::Temurin => adoptium::find(shared, Publisher::Temurin, major, platform).await?,
        JavaVendor::Semeru => adoptium::find(shared, Publisher::Semeru, major, platform).await?,
        JavaVendor::Zulu => zulu::find(shared, major, platform).await?,
        JavaVendor::Mojang => {
            let any = JavaRequirement {
                component: None,
                major,
                wants_old_builds: false,
            };
            let build = mojang::find(shared, &any, platform).await?;
            return Ok(build.map(Found::Mojang));
        }
    };
    Ok(build.map(Found::Archive))
}

/// Every release of `major` that `vendor` offers for `platform`, the newest
/// first.
async fn releases_of(
    shared: &Shared,
    vendor: JavaVendor,
    major: u32,
    platform: &Platform,
) -> Result<Vec<Found>> {
    let publisher = match vendor {
        JavaVendor::Temurin => Publisher::Temurin,
        JavaVendor::Semeru => Publisher::Semeru,
        JavaVendor::Zulu => {
            let builds = zulu::releases(shared, major, platform).await?;
            return Ok(builds.into_iter().map(Found::Archive).collect());
        }
        JavaVendor::Mojang => {
            let builds = mojang::releases(shared, major, platform).await?;
            return Ok(builds.into_iter().map(Found::Mojang).collect());
        }
    };
    let builds = adoptium::releases(shared, publisher, major, platform).await?;
    Ok(builds.into_iter().map(Found::Archive).collect())
}

/// The release called `version`, or else the newest that begins with it:
/// `21.0.5` is enough for `21.0.5+11`.
async fn find_release(
    shared: &Shared,
    vendor: JavaVendor,
    major: u32,
    version: &str,
    platform: &Platform,
) -> Result<Option<Found>> {
    let mut releases = releases_of(shared, vendor, major, platform).await?;
    let wanted = numbers(version);
    let begins =
        |found: &Found| !wanted.is_empty() && numbers(found.version()).starts_with(&wanted);
    let position = releases
        .iter()
        .position(|found| found.version() == version)
        .or_else(|| releases.iter().position(begins));
    Ok(position.map(|position| releases.swap_remove(position)))
}

/// What the releases of `major` that `vendor` offers for `platform` are called,
/// the newest first.
pub async fn releases(
    shared: &Shared,
    vendor: JavaVendor,
    major: u32,
    platform: &Platform,
) -> Result<Vec<String>> {
    let releases = releases_of(shared, vendor, major, platform).await?;
    Ok(releases
        .iter()
        .map(|found| found.version().to_string())
        .collect())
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
    let Some(build) = adoptium::find(shared, Publisher::Temurin, major, platform).await? else {
        return Ok(None);
    };
    let folder = archive_folder(shared, &build, platform);
    let java = archive::install(&folder, &build, platform, Check::Quick, report).await?;
    Ok(Some(java))
}

/// The Javas that can be chosen for `platform`: by vendor, and the newest first
/// for each. Mojang's are only there with a connection or once they were listed.
pub async fn available(shared: &Shared, platform: &Platform) -> Vec<(JavaVendor, Vec<u32>)> {
    let mut mojang = mojang::majors(shared, platform)
        .await
        .unwrap_or_else(|error| {
            log::warn!("Couldn't list Mojang's Javas: {error:#}");
            Vec::new()
        });
    mojang.sort_unstable_by(|a, b| b.cmp(a));
    mojang.dedup();
    JavaVendor::ALL
        .into_iter()
        .map(|vendor| match vendor {
            JavaVendor::Mojang => (vendor, mojang.clone()),
            _ => (vendor, offered(vendor, platform).to_vec()),
        })
        .filter(|(_, majors)| !majors.is_empty())
        .collect()
}

/// Whose builds can be preferred on `platform`.
pub fn vendors(platform: &Platform) -> Vec<JavaVendor> {
    // Mojang's aren't known before they are listed.
    let has_some = |vendor: &JavaVendor| {
        *vendor == JavaVendor::Mojang || !offered(*vendor, platform).is_empty()
    };
    JavaVendor::ALL.into_iter().filter(has_some).collect()
}

/// The major versions with support for years that `vendor` builds for
/// `platform`. Its lists don't say it in one place, and asking for each would
/// take a dozen requests.
fn offered(vendor: JavaVendor, platform: &Platform) -> &'static [u32] {
    const ALL: &[u32] = &[25, 21, 17, 11, 8];
    let (os, arch) = (platform.os, platform.arch);
    match (vendor, os, arch) {
        (JavaVendor::Zulu, Os::Windows, Arch::Arm64) => &[25, 21, 17],
        (JavaVendor::Zulu, ..) => ALL,
        (JavaVendor::Temurin, Os::Windows, Arch::Arm64) => &[21],
        (JavaVendor::Temurin, _, Arch::X86 | Arch::Arm) => &[17, 11, 8],
        (JavaVendor::Semeru, Os::Windows, Arch::X86) => &[8],
        (JavaVendor::Semeru, _, Arch::X86 | Arch::Arm)
        | (JavaVendor::Semeru, Os::Windows, Arch::Arm64) => &[],
        (_, Os::MacOs, Arch::Arm64) => &[25, 21, 17, 11],
        _ => ALL,
    }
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

/// Deletes the versions of Java that an update has replaced and the releases
/// that aren't `chosen` any more, except for those whose program is `in_use`.
/// Returns how many went.
pub fn delete_replaced(shared: &Shared, chosen: &[JavaChoice], in_use: &[PathBuf]) -> usize {
    let mut deleted = 0;
    let pins = chosen.iter().filter_map(JavaChoice::pin);
    let pins: Vec<_> = pins
        .map(|(vendor, version)| format!("{}-", pinned(vendor, version)))
        .collect();
    for build in folders_in(&shared.runtimes()) {
        let name = build.file_name().unwrap_or_default().to_string_lossy();
        let is_chosen = pins.iter().any(|pin| name.starts_with(pin));
        let kept = usize::from(!name.starts_with(PINNED) || is_chosen);
        let mut versions = folders_in(&build);
        versions.retain(|folder| Record::path(folder).is_file());
        // The one that was completed last is the current one.
        versions.sort_by_cached_key(|folder| {
            let written = Record::path(folder)
                .metadata()
                .and_then(|file| file.modified());
            std::cmp::Reverse(written.ok())
        });
        for folder in versions.iter().skip(kept) {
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
        if kept == 0 {
            // Stays while anything is in it.
            let _ = std::fs::remove_dir(&build);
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
pub fn major_of(version: &str) -> Option<u32> {
    match numbers(version)[..] {
        [1, major, ..] => Some(major),
        [major, ..] => Some(major),
        [] => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

        assert_eq!(
            delete_replaced(&shared, &[], &[javas[0].program.clone()]),
            1
        );
        assert_eq!(versions(), ["21.0.13", "21.0.1"]);
        assert_eq!(delete_replaced(&shared, &[], &[]), 1);
        assert_eq!(versions(), ["21.0.13"]);
        assert!(build.join("21.0.99").exists());
    }

    #[test]
    fn the_preferred_vendor_is_asked_first_except_for_old_builds() {
        use JavaVendor::{Mojang, Semeru, Temurin, Zulu};
        for (preferred, wants_old, order) in [
            (None, false, &[Temurin, Mojang, Zulu][..]),
            (Some(Temurin), false, &[Temurin, Mojang, Zulu]),
            (Some(Mojang), false, &[Mojang, Temurin, Zulu]),
            (Some(Semeru), false, &[Semeru, Temurin, Mojang, Zulu]),
            (None, true, &[Mojang, Temurin, Zulu]),
            (Some(Zulu), true, &[Mojang, Zulu, Temurin]),
        ] {
            let asked = automatic_order(preferred, wants_old);
            assert_eq!(asked, order, "{preferred:?} {wants_old}");
        }
    }

    #[test]
    fn a_choice_from_before_there_were_vendors_is_still_read() {
        let read = |choice| serde_json::from_str::<JavaChoice>(choice).unwrap();
        let written = |choice: &JavaChoice| serde_json::to_string(choice).unwrap();
        let plain = r#"{"kind":"automatic"}"#;
        assert_eq!(read(plain), JavaChoice::default());
        assert_eq!(written(&JavaChoice::default()), plain);
        let zulu = JavaChoice::Automatic {
            vendor: Some(JavaVendor::Zulu),
        };
        assert_eq!(read(&written(&zulu)), zulu);
    }

    #[test]
    fn a_version_for_java_8_takes_no_other() {
        let requires = |major| JavaRequirement {
            major,
            ..JavaRequirement::default()
        };
        assert!(requires(8).accepts(8) && !requires(8).accepts(17));
        assert!(requires(17).accepts(21) && !requires(17).accepts(16));
    }
}
