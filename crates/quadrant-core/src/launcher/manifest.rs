//! Mojang's list of every Minecraft version.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer};

use super::{files, shared::Shared};
use crate::{Result, error::ErrorCode, http::List};

/// How old the copy of the list may be when nobody asked for a new one.
pub const RELAXED: Duration = Duration::from_secs(24 * 60 * 60);
/// For a list that someone looks at.
pub const RECENT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionKind {
    Release,
    Snapshot,
    OldBeta,
    OldAlpha,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedVersion {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: VersionKind,
    pub(super) url: String,
    pub(super) sha1: String,
    pub release_time: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LatestVersions {
    pub release: String,
    pub snapshot: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VersionList {
    pub latest: LatestVersions,
    /// The newest first.
    #[serde(deserialize_with = "readable")]
    pub versions: Vec<ListedVersion>,
}

fn readable<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<ListedVersion>, D::Error> {
    List::deserialize(deserializer).map(|list| list.0)
}

impl VersionList {
    /// The list, asked for again when the copy on the disk is older than
    /// `max_age`. Without the server the copy has to do, however old.
    pub async fn load(shared: &Shared, max_age: Duration) -> Result<Self> {
        files::cached_list(
            &shared.sources.version_list,
            &shared.version_list(),
            max_age,
        )
        .await
    }

    pub fn find(&self, id: &str) -> Result<&ListedVersion> {
        self.versions
            .iter()
            .find(|version| version.id == id)
            .ok_or_else(|| {
                anyhow::anyhow!("no Minecraft version {id:?}")
                    .context(ErrorCode::GameVersionMissing)
            })
    }
}

/// Whether the release `version` came out before `than`, by their numbers. It
/// is false of anything but releases, whose names don't tell.
pub fn is_older(version: &str, than: &str) -> bool {
    let numbers = |version: &str| -> Option<Vec<u32>> {
        let numbers = version.split('.').map(|number| number.parse().ok());
        numbers.collect()
    };
    let (version, than) = (numbers(version), numbers(than));
    version
        .zip(than)
        .is_some_and(|(version, than)| version < than)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releases_are_compared_by_their_numbers() {
        for (version, than, older) in [
            ("1.9", "1.21.1", true),
            ("1.21", "1.21.1", true),
            ("1.21.11", "26.1", true),
            ("26.1", "1.21.11", false),
            ("1.21.1", "1.21.1", false),
            ("25w14a", "26.1", false),
        ] {
            assert_eq!(is_older(version, than), older, "{version} {than}");
        }
    }
}
