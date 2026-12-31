//! What `skins.json` says.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{super::skin_image::SkinModel, cloud::Cloud};

/// How long Minecraft isn't asked for a change after it said that there were
/// too many.
pub(super) const PAUSE: Duration = Duration::minutes(5);

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Index {
    pub(super) skins: BTreeMap<String, Noted>,
    pub(super) players: BTreeMap<Uuid, Seen>,
    #[serde(skip_serializing_if = "Cloud::is_empty")]
    pub(super) cloud: Cloud,
}

/// What is known of a skin beside its picture.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Noted {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) model: Option<SkinModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) cape: Option<String>,
}

/// What a player was last seen in.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Seen {
    pub(super) skin: Option<String>,
    /// The name of its picture at Minecraft.
    pub(super) texture: Option<String>,
    /// The fingerprint of that picture. The file can have another one by now.
    pub(super) picture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) paused_until: Option<DateTime<Utc>>,
}

impl Seen {
    pub(super) fn takes_off(&mut self) {
        (self.skin, self.texture, self.picture) = (None, None, None);
    }

    pub(super) fn says_something(&self) -> bool {
        self.skin.is_some() || self.is_paused()
    }

    pub(super) fn is_paused(&self) -> bool {
        // A clock that was set back doesn't make it any longer.
        self.paused_until
            .is_some_and(|until| (Duration::zero()..=PAUSE).contains(&(until - Utc::now())))
    }
}
