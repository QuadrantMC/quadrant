//! What is done to the skins kept on this computer, and to what a player wears.

use std::path::PathBuf;

use gpui::{App, SharedString};
use quadrant_core::account::minecraft::{
    ConnectionId, MinecraftError,
    skins::{SkinChange, Skins},
};
use quadrant_host::{
    QuadrantHost,
    minecraft::{Minecraft, Outfit, Wardrobe},
};

use super::super::known_words;
use crate::{
    i18n::{describe, t, t_with},
    ops,
    snackbar::{self, SnackbarKind},
};

#[derive(Clone)]
pub enum Op {
    /// Keeps these pictures as skins.
    Add(Vec<PathBuf>),
    Change {
        file: String,
        change: SkinChange,
    },
    Delete(String),
    Wear(ConnectionId, Outfit),
    /// Back to the skin that the game gives the player.
    TakeOff(ConnectionId),
}

/// What came of an op.
pub enum Did {
    /// A skin of the library has this name now, or is gone.
    Library(Option<String>),
    Added {
        /// The last of them.
        file: Option<String>,
        /// The names of the pictures that couldn't be, and why the last one.
        refused: Option<(String, SharedString)>,
    },
    /// What the player wears now.
    Wears(Box<Wardrobe>),
}

/// A failure that isn't about the Minecraft account goes the way of every
/// other op's instead, so [`MinecraftError::Failed`] isn't here.
pub type Outcome = Result<Did, MinecraftError>;

impl Op {
    /// The file of the skin of the library that it is about, if it is one.
    pub fn skin(&self) -> Option<&str> {
        match self {
            Self::Change { file, .. } | Self::Delete(file) => Some(file),
            Self::Wear(_, outfit) => outfit.skin.as_deref(),
            Self::Add(_) | Self::TakeOff(_) => None,
        }
    }

    /// Whether it changes what a player wears.
    pub fn changes_look(&self) -> bool {
        matches!(self, Self::Wear(..) | Self::TakeOff(_))
    }
}

impl ops::Op for Op {
    type Done = Outcome;

    /// The host changes one look at a time. The library can change meanwhile,
    /// except for the skin that is being put on.
    fn waits_for(&self, running: &Self) -> bool {
        match (self, running) {
            (Self::Add(_), Self::Add(_)) => true,
            _ if self.changes_look() && running.changes_look() => true,
            _ => self.skin().is_some() && self.skin() == running.skin(),
        }
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Outcome> {
        let minecraft = host.minecraft();
        let worn = match self {
            Self::Wear(id, outfit) => minecraft.wear(id, outfit).await,
            Self::TakeOff(id) => minecraft.take_off_skin(id).await,
            Self::Add(pictures) => {
                return in_library(minecraft, move |skins| Ok(add(skins, &pictures))).await;
            }
            Self::Change { file, change } => {
                let change =
                    move |skins: &Skins| Ok(Did::Library(Some(skins.change(&file, change)?.file)));
                return in_library(minecraft, change).await;
            }
            Self::Delete(file) => {
                let delete = move |skins: &Skins| skins.delete(&file).map(|()| Did::Library(None));
                return in_library(minecraft, delete).await;
            }
        };
        match worn {
            Err(MinecraftError::Failed(error)) => Err(error),
            worn => Ok(worn.map(|wardrobe| Did::Wears(Box::new(wardrobe)))),
        }
    }

    fn ended(&self, result: &Result<Outcome, SharedString>, cx: &mut App) {
        let failure = match result {
            Ok(Ok(Did::Added { refused, .. })) => refused.as_ref().map(|(names, error)| {
                t_with("skinsNotAdded", &[("names", names), ("error", error)])
            }),
            Ok(Ok(_)) => None,
            Ok(Err(error)) => Some(known_words(error)),
            Err(error) => Some(error.clone()),
        };
        match (failure, self) {
            (Some(failure), _) => snackbar::show(cx, SnackbarKind::Error, failure),
            (None, Self::Wear(..) | Self::TakeOff(_)) => {
                snackbar::show(cx, SnackbarKind::Success, t("skinChanged"))
            }
            (None, Self::Delete(_)) => snackbar::show(cx, SnackbarKind::Deleted, ""),
            // The page shows these.
            (None, Self::Add(_) | Self::Change { .. }) => {}
        }
    }
}

/// Keeps those of `pictures` that are skins.
fn add(skins: &Skins, pictures: &[PathBuf]) -> Did {
    let (mut file, mut names, mut reason) = (None, Vec::new(), None);
    for picture in pictures {
        match skins.import(picture, None, None) {
            Ok(skin) => file = Some(skin.file),
            Err(error) => {
                let name = picture.file_name().unwrap_or(picture.as_os_str());
                names.push(name.to_string_lossy().into_owned());
                reason = Some(describe(error));
            }
        }
    }
    Did::Added {
        file,
        refused: reason.map(|reason| (names.join(", "), reason)),
    }
}

/// Does `work`, which reads and writes files.
async fn in_library(
    minecraft: &Minecraft,
    work: impl FnOnce(&Skins) -> anyhow::Result<Did> + Send + 'static,
) -> anyhow::Result<Outcome> {
    let skins = minecraft.skins().clone();
    Ok(Ok(tokio::task::spawn_blocking(move || work(&skins)).await??))
}
