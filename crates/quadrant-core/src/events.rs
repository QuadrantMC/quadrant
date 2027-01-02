//! What the backend tells whoever shows it, as it happens.

#[cfg(feature = "launcher")]
mod launcher;

use serde::Serialize;

use crate::models::{Notification, QuadrantShareSubmissionResponse};
#[cfg(feature = "launcher")]
pub use launcher::{
    GameEnd, ImportProgress, InstanceChange, InstanceEvent, NotBackedUp, PlayingAs, RunningGame,
    RunningLoader,
};

/// How much of some work is done.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Progress(f64);

impl Progress {
    pub const START: Self = Self(0.);
    pub const DONE: Self = Self(1.);

    /// `fraction` runs from 0 to 1.
    pub const fn new(fraction: f64) -> Self {
        Self(fraction.max(0.).min(1.))
    }

    /// `done` out of `total`, or the start while the total is unknown.
    pub fn of(done: u64, total: u64) -> Self {
        if total == 0 {
            return Self::START;
        }
        Self::new(done as f64 / total as f64)
    }

    /// At most 99%, for work that has something left to do after the part that
    /// is counted.
    pub fn unfinished(self) -> Self {
        Self(self.0.min(0.99))
    }

    pub fn is_done(self) -> bool {
        self == Self::DONE
    }

    /// From 0 to 1.
    pub fn fraction(self) -> f64 {
        self.0
    }

    /// From 0 to 100, rounded.
    pub fn percent(self) -> u8 {
        (self.0 * 100.).round() as u8
    }
}

/// Which half of a mod's install is under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModStage {
    Download,
    /// Placing the downloaded file.
    Install,
}

/// How far one stage of a mod's install has come.
#[derive(Debug, Clone, PartialEq)]
pub struct ModProgress {
    pub mod_id: String,
    /// The modpack a mod goes into. A resource or shader pack goes into none.
    pub modpack: Option<String>,
    pub stage: ModStage,
    pub progress: Progress,
}

/// An automatic Quadrant Sync update of a local pack needs the user. It was
/// held back (`applied` false) because it adds or changes Online mods or files
/// someone else uploaded to Quadrant, or because the pack has changes that were
/// never synced. Or it was applied with new or changed files that
/// carry no hash. The lists hold mod names.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModpackSyncWarning {
    pub modpack_id: String,
    pub name: String,
    pub applied: bool,
    pub online_mods: Vec<String>,
    pub unverified_mods: Vec<String>,
    pub uploaded_mods: Vec<String>,
}

/// Something that happened in the backend, for a frontend to show or to read
/// again. This crate publishes the progress of its own work and
/// [`Self::SettingChanged`]; the others come from `quadrant-host`.
#[derive(Debug, Clone, PartialEq)]
pub enum HostEvent {
    ModProgress(ModProgress),
    /// How far the download of a modpack's files has come.
    ModpackDownloadProgress {
        modpack: String,
        progress: Progress,
    },
    /// The install of a modpack failed or was given up, so no more progress of
    /// its download comes.
    ModpackDownloadFailed {
        modpack: String,
    },
    /// How far the export of a modpack or an instance has come.
    ExportProgress(Progress),
    /// Settings sync stored the cloud's value for the setting with this key.
    SettingChanged(String),
    ModpackSyncWarning(ModpackSyncWarning),
    /// The latest change to a synced modpack couldn't be pushed. The push of
    /// its next change carries this one too. Published once until a push of
    /// the modpack goes through.
    ModpackPushFailed {
        modpack: String,
    },
    ModpackShared(QuadrantShareSubmissionResponse),
    /// The account's notifications, all as they are now.
    NotificationsChanged(Vec<Notification>),
    /// Someone signed in or out, or the access token was refreshed.
    AccountChanged,
    /// The cloud has something new about one modpack, or about any of them for
    /// `None`.
    SyncedModpacksChanged {
        modpack_id: Option<String>,
    },
    /// Whether friends and what goes with them are shown from now on.
    SocialShown(bool),
    /// Something about the friends, requests or blocks is different.
    FriendsChanged,
    /// Whether playing together is shown from now on.
    #[cfg(feature = "launcher")]
    PlayTogetherShown(bool),
    /// Something of playing together is different. The host has what it is now.
    #[cfg(feature = "launcher")]
    PlayTogether(PlayTogetherChange),
    /// Syncing with the Quadrant ID changed favorites or notes here, or there is
    /// something new to say about it.
    LibraryChanged,
    /// Something about one of Quadrant's own instances.
    #[cfg(feature = "launcher")]
    Instance(InstanceEvent),
    /// Whoever asked for the import knows how it ends.
    #[cfg(feature = "launcher")]
    GameImport(ImportProgress),
    /// How much of the launcher there is from now on.
    #[cfg(feature = "launcher")]
    LauncherShown(LauncherAccess),
    /// Whether the user only plays in Quadrant from now on, so that there is no
    /// other launcher.
    #[cfg(feature = "launcher")]
    LauncherOnly(bool),
}

/// What of playing together changed.
#[cfg(feature = "launcher")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayTogetherChange {
    /// The game of this instance has a world that is open to LAN.
    WorldOpened {
        instance: String,
    },
    WorldClosed {
        instance: String,
    },
    /// The user's own world that others are let into.
    Hosting,
    /// The world of somebody else that the user is on the way to or in.
    Joining,
}

/// How much of the launcher this user has.
#[cfg(feature = "launcher")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LauncherAccess {
    /// Quadrant looks and acts as if it had none.
    #[default]
    Hidden,
    /// As hidden, but because the user turned it off, who can turn it on again.
    TurnedOff,
    /// Everybody has it, but nobody is signed in. All of it can be seen, and
    /// what is there already can be looked at and tidied up. Playing and making
    /// an instance need a Quadrant ID.
    NeedsQuadrantId,
    Shown,
}

#[cfg(feature = "launcher")]
impl LauncherAccess {
    /// Whether there is anything of it to see.
    pub fn is_shown(self) -> bool {
        matches!(self, Self::NeedsQuadrantId | Self::Shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_stays_between_start_and_done() {
        assert_eq!(Progress::new(-0.5), Progress::START);
        assert_eq!(Progress::new(f64::NAN), Progress::START);
        assert_eq!(Progress::new(1.5), Progress::DONE);
        assert_eq!(Progress::of(3, 4).fraction(), 0.75);
        assert_eq!(Progress::of(9, 4), Progress::DONE);
        assert_eq!(Progress::of(9, 0), Progress::START);
    }

    #[test]
    fn rounding_up_to_100_percent_is_not_done() {
        let almost = Progress::new(0.996);
        assert_eq!(almost.percent(), 100);
        assert!(!almost.is_done());
        assert_eq!(almost.unfinished().percent(), 99);
        assert_eq!(Progress::DONE.unfinished().percent(), 99);
        assert!(Progress::DONE.is_done());
    }
}
