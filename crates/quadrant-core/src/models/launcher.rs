//! How an instance is started: the choices that the settings have for every
//! instance and that each instance can make for itself. And what is told of one
//! while it is installed and runs.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The Java an instance runs with.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum JavaChoice {
    /// What the Minecraft version asks for, installed and updated by Quadrant.
    Automatic {
        /// Whose build it is where they have one. `None` leaves it to Quadrant.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vendor: Option<JavaVendor>,
    },
    /// This major version from this vendor, installed and updated by Quadrant.
    Managed {
        #[serde(default)]
        vendor: JavaVendor,
        major: u32,
        /// The one release that is wanted, `21.0.5+11`, which no update
        /// replaces. `None` follows the newest.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
    /// The `java` program at this path, or the folder of a Java that has it in
    /// `bin`.
    Path { path: String },
}

impl JavaChoice {
    /// The vendor that was chosen, with or without a version.
    pub fn vendor(&self) -> Option<JavaVendor> {
        match self {
            Self::Automatic { vendor } => *vendor,
            Self::Managed { vendor, .. } => Some(*vendor),
            Self::Path { .. } => None,
        }
    }

    /// The one release that was chosen, and whose it is.
    pub fn pin(&self) -> Option<(JavaVendor, &str)> {
        match self {
            Self::Managed {
                vendor,
                version: Some(version),
                ..
            } => Some((*vendor, version)),
            _ => None,
        }
    }
}

impl Default for JavaChoice {
    fn default() -> Self {
        Self::Automatic { vendor: None }
    }
}

/// Who built a Java that Quadrant can install.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum JavaVendor {
    /// Eclipse Adoptium's.
    #[default]
    Temurin,
    /// Azul's.
    Zulu,
    /// IBM's, with OpenJ9 in place of HotSpot, which not every argument for
    /// Java works with.
    Semeru,
    /// The builds that Mojang's own launcher uses.
    Mojang,
}

impl JavaVendor {
    pub const ALL: [Self; 4] = [Self::Temurin, Self::Zulu, Self::Semeru, Self::Mojang];

    /// As people know it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Temurin => "Eclipse Temurin",
            Self::Zulu => "Azul Zulu",
            Self::Semeru => "IBM Semeru",
            Self::Mojang => "Mojang",
        }
    }

    /// In commands and the names of folders.
    pub fn id(self) -> &'static str {
        match self {
            Self::Temurin => "temurin",
            Self::Zulu => "zulu",
            Self::Semeru => "semeru",
            Self::Mojang => "mojang",
        }
    }
}

/// What draws the game.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GraphicsChoice {
    /// The OpenGL of the graphics driver.
    #[default]
    Default,
    /// Mesa's OpenGL on top of the driver's Vulkan.
    Zink,
}

/// Which graphics card draws the game, on a computer with several.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GraphicsCard {
    /// The one the system picks.
    #[default]
    Automatic,
    Fast,
}

/// What Quadrant does while a game runs that it started.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WhilePlaying {
    #[default]
    Stay,
    /// Hides into the tray until the game ends.
    Tray,
    /// Closes. The game goes on, but its log isn't kept, nobody notices a crash
    /// and the command after it doesn't run.
    Quit,
}

/// The game's window when it opens.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum GameWindow {
    /// The size the game picks.
    #[default]
    Default,
    Size {
        width: u32,
        height: u32,
    },
    Fullscreen,
}

impl GameWindow {
    pub(crate) fn is_usable(&self) -> bool {
        match self {
            Self::Size { width, height } => [width, height]
                .into_iter()
                .all(|side| (1..=16384).contains(side)),
            _ => true,
        }
    }
}

/// A variable in the game's environment.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct EnvVar {
    pub name: String,
    pub value: String,
}

impl EnvVar {
    /// Whether a program can be started with it: no system takes a name with
    /// `=` in it, or a zero byte anywhere.
    pub fn is_usable(&self) -> bool {
        !self.name.is_empty()
            && !self.name.contains(['=', '\0'])
            && !self.name.contains(char::is_whitespace)
            && !self.value.contains('\0')
    }
}

/// Only the name, since people keep secrets in their environment.
impl fmt::Debug for EnvVar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("EnvVar").field(&self.name).finish()
    }
}

/// Where the game goes by itself once it has started.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum QuickPlay {
    /// The folder of a world in `saves`.
    World {
        folder: String,
    },
    Server {
        address: String,
    },
}

/// What is done before a game starts, which is mostly getting something.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    /// The files that say what a version needs.
    Version,
    /// The mod loader's own files, and what its installer makes of them.
    Loader,
    /// The game and its libraries.
    Game,
    Assets,
    Java,
    /// Mesa, for who wants Zink on Windows.
    Graphics,
    /// The automatic backups of its worlds, which can be skipped.
    Backup,
}

/// How much of a set of files is there.
#[derive(Serialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub files_done: u64,
    pub files: u64,
    /// Only of the files that were missing and whose size is known.
    pub bytes_done: u64,
    pub bytes: u64,
}

/// How far an install has come.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstallProgress {
    pub step: Step,
    pub transfer: Transfer,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LogLevel {
    Error,
    Warning,
    Info,
    Debug,
}

impl LogLevel {
    /// Reads the name that Log4j has for one.
    pub fn parse(name: &str) -> Self {
        match name {
            "FATAL" | "ERROR" => Self::Error,
            "WARN" => Self::Warning,
            "INFO" => Self::Info,
            _ => Self::Debug,
        }
    }
}

/// A line of the game's log as people read it.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// `None` for what something printed past the log.
    pub level: Option<LogLevel>,
    pub text: String,
}

macro_rules! into_value {
    ($($kind:ty),*) => {$(
        impl From<$kind> for Value {
            fn from(value: $kind) -> Self {
                json!(value)
            }
        }
    )*};
}

into_value!(
    JavaChoice,
    GraphicsChoice,
    GraphicsCard,
    WhilePlaying,
    GameWindow,
    EnvVar
);
