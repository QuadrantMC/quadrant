//! What the game, its loader or Java says is wrong.

use serde::Serialize;

/// Something that is wrong, and what helps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cause {
    #[serde(flatten)]
    pub kind: CauseKind,
    pub next_step: NextStep,
    /// The line that says it, or nothing for what the mods folder shows.
    pub quote: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum CauseKind {
    /// Major versions, as far as they are said. Without `needed`, it is one
    /// before `used`.
    WrongJava {
        needed: Option<u32>,
        used: Option<u32>,
    },
    MissingMod {
        id: String,
        name: String,
        /// The ids of the mods that need it.
        needed_by: Vec<String>,
        /// Which versions of it, in the loader's words.
        wanted: Option<String>,
    },
    /// A mod is there and another one needs another version of it. The game and
    /// the loader count as mods here: `minecraft`, `fabricloader`.
    WrongVersion {
        id: String,
        name: String,
        needed_by: Vec<String>,
        wanted: Option<String>,
        installed: String,
    },
    IncompatibleMods {
        id: String,
        name: String,
        with: String,
    },
    DuplicateMod {
        id: String,
        name: String,
        files: Vec<String>,
    },
    /// The game used up the memory it may have.
    OutOfMemory,
    /// The computer has no more to give.
    ComputerOutOfMemory,
    GraphicsDriver {
        /// The driver's file, when it was that which crashed.
        library: Option<String>,
    },
}

/// What to do about a cause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum NextStep {
    /// To this one, or without one to what the game chooses itself.
    ChangeJava {
        major: Option<u32>,
    },
    InstallMod {
        id: String,
    },
    /// To another version of the mod, which has this jar in the mods folder.
    ChangeModVersion {
        id: String,
        file: Option<String>,
    },
    ChangeLoaderVersion,
    /// One of these jars has to go or be turned off.
    TurnOffOne {
        files: Vec<String>,
    },
    MoreMemory,
    /// The game takes what other programs need.
    LessMemory,
    UpdateGraphicsDriver,
}

impl CauseKind {
    /// The ids of the mods it already says enough about.
    pub fn mods(&self) -> Vec<&str> {
        match self {
            Self::MissingMod { id, needed_by, .. } | Self::WrongVersion { id, needed_by, .. } => {
                let by = needed_by.iter().map(String::as_str);
                by.chain([id.as_str()]).collect()
            }
            Self::IncompatibleMods { id, with, .. } => vec![id, with],
            Self::DuplicateMod { id, .. } => vec![id],
            _ => Vec::new(),
        }
    }

    /// The first ones keep the game from even starting.
    pub(super) fn rank(&self) -> u8 {
        match self {
            Self::WrongJava { .. } => 0,
            Self::MissingMod { .. } => 1,
            Self::WrongVersion { .. } => 2,
            Self::DuplicateMod { .. } => 3,
            Self::IncompatibleMods { .. } => 4,
            Self::ComputerOutOfMemory => 5,
            Self::OutOfMemory => 6,
            Self::GraphicsDriver { .. } => 7,
        }
    }
}
