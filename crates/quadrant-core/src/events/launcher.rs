//! What the launcher tells of its instances.

use std::{path::PathBuf, sync::Arc};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::Progress;
use crate::models::{InstallProgress, LogLine, ModLoader, Transfer};

/// Something that happened to the instance with this id.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceEvent {
    pub instance: String,
    pub change: InstanceChange,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InstanceChange {
    /// Its files are looked over, and those that are missing downloaded.
    Installing(InstallProgress),
    /// The install is over and no game follows: that was all, it was cancelled,
    /// or it failed. Whoever asked for it knows which.
    NotInstalling,
    /// The game starts all the same.
    NotBackedUp(NotBackedUp),
    Started(RunningGame),
    /// What the game printed since the last such event, without the player's
    /// access token.
    Printed(Arc<[LogLine]>),
    /// The instance can be started again.
    Ended(GameEnd),
}

/// The worlds whose automatic backup failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotBackedUp {
    /// What they are called.
    pub worlds: Vec<String>,
    /// Whether that is because the drive is too full.
    pub no_room: bool,
}

/// How far a copy of Prism Launcher's instances has come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportProgress {
    /// The instance that is copied now.
    pub name: String,
    /// Of all that are copied.
    pub bytes_done: u64,
    pub bytes: u64,
}

impl ImportProgress {
    pub fn progress(&self) -> Progress {
        Progress::of(self.bytes_done, self.bytes)
    }
}

/// A game that runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningGame {
    pub started: DateTime<Utc>,
    pub player: PlayingAs,
    pub minecraft_version: String,
    pub loader: Option<RunningLoader>,
    /// The major version of its Java.
    pub java: u32,
}

/// The loader that an instance's choice came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningLoader {
    pub kind: ModLoader,
    pub version: String,
    /// Whether it is an older one because the wanted one couldn't be fetched.
    pub is_fallback: bool,
}

/// Whom the game was started for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum PlayingAs {
    Player {
        name: String,
    },
    /// The same player, but there was no way to sign in to Minecraft, so
    /// servers don't let them in.
    Offline {
        name: String,
    },
    Demo,
}

/// How a game ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameEnd {
    /// `None` when a signal ended it, or another Quadrant started it.
    pub exit_code: Option<i32>,
    /// Whether Quadrant was asked to stop it.
    pub stopped: bool,
    pub crash_report: Option<PathBuf>,
    pub seconds_played: u64,
}

impl GameEnd {
    /// Whether the user should hear that the game didn't end by itself.
    pub fn is_crash(&self) -> bool {
        !self.stopped
            && (self.crash_report.is_some() || self.exit_code.is_some_and(|code| code != 0))
    }
}

impl Transfer {
    /// By size where it is known, since files differ a lot in theirs.
    pub fn progress(&self) -> Progress {
        if self.bytes > 0 {
            Progress::of(self.bytes_done, self.bytes)
        } else {
            Progress::of(self.files_done, self.files)
        }
    }
}
