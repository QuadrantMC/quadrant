//! Which modpack and instance somebody else's world was played with before, so
//! that the next time brings no second copy.

use quadrant_core::{
    Result, launcher::instance::InstanceLoader, ports::SettingsStore as _, settings::Setting,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{config_store::ConfigStore, launcher::InstanceInfo};

const MAX: usize = 100;

const PLAYED_TOGETHER: Setting<Played> = Setting::new("playedTogether", || Played(Vec::new()));

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Played(Vec<Before>);

impl From<Played> for Value {
    fn from(played: Played) -> Self {
        serde_json::to_value(played).unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Before {
    /// The host's username.
    pub(super) host: String,
    /// What the host calls the modpack. `None` for a game without one.
    pub(super) pack: Option<String>,
    /// What it is called here.
    pub(super) modpack: Option<String>,
    pub(super) contents: Option<Contents>,
    pub(super) instance: String,
    /// What the instance had then.
    pub(super) minecraft_version: String,
    pub(super) loader: Option<InstanceLoader>,
}

/// The digests of the modpack. They differ where the host's lists a file twice,
/// which is installed once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Contents {
    /// As it was installed, which tells whether the user changed it.
    pub(super) here: String,
    /// As the host had it.
    pub(super) offered: String,
}

impl Before {
    /// Whether the user hasn't made something else of the instance since.
    pub(super) fn still_has(&self, info: &InstanceInfo) -> bool {
        info.modpack == self.modpack
            && info.instance.minecraft_version == self.minecraft_version
            && info.instance.loader == self.loader
    }

    pub(super) fn find(config: &ConfigStore, host: &str, pack: Option<&str>) -> Option<Self> {
        let Played(played) = config.get(&PLAYED_TOGETHER).ok()?;
        let mut played = played.into_iter();
        played.find(|it| it.host == host && it.pack.as_deref() == pack)
    }

    /// Takes the place of the last one with the same host and modpack.
    pub(super) fn keep(self, config: &ConfigStore) -> Result<()> {
        config.edit(|values| {
            let Played(mut played) = PLAYED_TOGETHER.read(values);
            played.retain(|it| (&it.host, &it.pack) != (&self.host, &self.pack));
            played.insert(0, self);
            played.truncate(MAX);
            PLAYED_TOGETHER.write(values, Played(played));
        })
    }
}
