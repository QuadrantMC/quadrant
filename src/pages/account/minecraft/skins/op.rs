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
    i18n::t,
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
    /// The library changed, and has this skin for the page to show.
    Library(Option<String>),
    /// What the player wears now.
    Wears(Box<Wardrobe>),
}

/// A failure that isn't about the Minecraft account goes the way of every
/// other op's instead, so [`MinecraftError::Failed`] isn't here.
pub type Outcome = Result<Did, MinecraftError>;

impl ops::Op for Op {
    type Done = Outcome;

    /// The page shows one skin, and all of them do something to that.
    fn waits_for(&self, _: &Self) -> bool {
        true
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Outcome> {
        let minecraft = host.minecraft();
        let worn = match self {
            Self::Wear(id, outfit) => minecraft.wear(id, outfit).await,
            Self::TakeOff(id) => minecraft.take_off_skin(id).await,
            Self::Add(pictures) => {
                let add = |skins: &Skins| {
                    let mut last = None;
                    for picture in pictures {
                        last = Some(skins.import(&picture, None, None)?.file);
                    }
                    Ok(last)
                };
                return in_library(minecraft, add).await;
            }
            Self::Change { file, change } => {
                let change = move |skins: &Skins| Ok(Some(skins.change(&file, change)?.file));
                return in_library(minecraft, change).await;
            }
            Self::Delete(file) => {
                let delete = move |skins: &Skins| skins.delete(&file).map(|()| None);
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

/// Does `work`, which reads and writes files, and hands back the skin to show.
async fn in_library(
    minecraft: &Minecraft,
    work: impl FnOnce(&Skins) -> anyhow::Result<Option<String>> + Send + 'static,
) -> anyhow::Result<Outcome> {
    let skins = minecraft.skins().clone();
    let shown = tokio::task::spawn_blocking(move || work(&skins)).await??;
    Ok(Ok(Did::Library(shown)))
}
