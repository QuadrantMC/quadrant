//! Which build of Java is the one that is wanted: the newest of a vendor, the
//! one that suits a version best, or a single release.

use std::path::{Path, PathBuf};

use super::{
    Java,
    adoptium::{self, Publisher},
    archive, build_folder, mojang, numbers, zulu,
};
use crate::{
    Result,
    launcher::{
        files::{Check, OnTransfer},
        paths,
        platform::Platform,
        shared::Shared,
        version::JavaRequirement,
    },
    models::JavaVendor,
};

/// A build that can be installed.
pub(super) enum Found {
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
    pub fn folder(&self, shared: &Shared, platform: &Platform) -> Result<PathBuf> {
        Ok(match self {
            Self::Archive(build) => archive_folder(shared, build, platform),
            Self::Mojang(build) => {
                build_folder(shared, paths::file_name(&build.component)?, platform)
            }
        })
    }

    pub async fn install(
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

pub(super) fn archive_folder(
    shared: &Shared,
    build: &archive::Build,
    platform: &Platform,
) -> PathBuf {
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
pub(super) async fn find_automatic(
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
pub(super) async fn find_of(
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
/// `21.0.5` is enough for `21.0.5+11`, which comes before `21.0.5.1+1`.
pub(super) async fn find_release(
    shared: &Shared,
    vendor: JavaVendor,
    major: u32,
    version: &str,
    platform: &Platform,
) -> Result<Option<Found>> {
    let mut releases = releases_of(shared, vendor, major, platform).await?;
    let wanted = comparable(version);
    let begins =
        |found: &Found| !wanted.is_empty() && comparable(found.version()).starts_with(&wanted);
    let is_build_of = |found: &Found| {
        let name = found.version().split(['+', '-', '_']).next();
        name.is_some_and(|name| comparable(name) == wanted)
    };
    let position = releases
        .iter()
        .position(|found| found.version() == version)
        .or_else(|| releases.iter().position(is_build_of))
        .or_else(|| releases.iter().position(begins));
    Ok(position.map(|position| releases.swap_remove(position)))
}

/// The numbers of a version, the same for every way to write one of Java 8:
/// `1.8.0_442`, `8.0.442` and `8u442`.
fn comparable(version: &str) -> Vec<u32> {
    let mut numbers = numbers(version);
    if numbers.starts_with(&[1, 8]) {
        numbers.remove(0);
    }
    if numbers.starts_with(&[8, 0]) {
        numbers.remove(1);
    }
    numbers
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_8_is_the_same_in_every_spelling() {
        for version in ["1.8.0_442", "8.0.442", "8u442"] {
            assert_eq!(comparable(version), [8, 442], "{version}");
        }
        assert!(comparable("8u442-b06").starts_with(&[8, 442]));
        assert_eq!(comparable("21.0.5+11"), [21, 0, 5, 11]);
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
}
