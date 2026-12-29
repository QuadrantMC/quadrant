//! How an instance is started: the choices that the settings have for every
//! instance and that each instance can make for itself.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The Java an instance runs with.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum JavaChoice {
    /// What the Minecraft version asks for, installed and updated by Quadrant.
    #[default]
    Automatic,
    /// This major version, installed and updated by Quadrant.
    Managed { major: u32 },
    /// The `java` program at this path, or the folder of a Java that has it in
    /// `bin`.
    Path { path: String },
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

macro_rules! into_value {
    ($($kind:ty),*) => {$(
        impl From<$kind> for Value {
            fn from(value: $kind) -> Self {
                json!(value)
            }
        }
    )*};
}

into_value!(JavaChoice, GraphicsChoice, GameWindow, EnvVar);
