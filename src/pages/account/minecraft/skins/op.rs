//! What is done to the skins kept on this computer, and to what a player wears.

use std::path::PathBuf;

use gpui::{App, Global, SharedString};
use quadrant_core::account::minecraft::{
    ConnectionId, MinecraftError,
    skins::{SkinChange, SkinSyncError, Skins, SyncedSkins},
};
use quadrant_host::{
    QuadrantHost,
    minecraft::{Minecraft, Outfit, Wardrobe},
};

use super::super::known_words;
use crate::{
    i18n::{describe, t, t_count, t_with},
    ops::{self, InFlight},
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
    /// Brings the library in line with the skins that the account keeps.
    Sync,
    /// Has the account keep the skin in this file too, or no longer.
    StartSyncing(String),
    StopSyncing(String),
}

/// What came of an op.
pub enum Did {
    Library {
        /// The file that the skin has now, unless it is gone.
        file: Option<String>,
        /// Whether the account keeps it, so that it changes there too.
        is_synced: bool,
    },
    Added {
        /// The last of them.
        file: Option<String>,
        /// The names of the pictures that couldn't be, and why the last one.
        refused: Option<(String, SharedString)>,
    },
    /// What the player wears now.
    Wears(Box<Wardrobe>),
    Synced(Result<Synced, NotSynced>),
}

/// How many skins the account keeps after a sync, and how many it may.
pub struct Synced {
    pub count: usize,
    pub limit: usize,
    /// Why part of it is left to the next sync.
    pub failed: Option<SharedString>,
}

pub enum NotSynced {
    /// The server is from before synced skins.
    Unavailable,
    LimitReached(usize),
    Failed(SharedString),
}

impl NotSynced {
    fn words(&self) -> SharedString {
        match self {
            Self::Unavailable => t("errorSkinSyncUnavailable"),
            Self::LimitReached(limit) => t_count("errorSkinLimitReached", *limit, &[]),
            Self::Failed(why) => why.clone(),
        }
    }
}

impl From<Result<SyncedSkins, SkinSyncError>> for Did {
    fn from(synced: Result<SyncedSkins, SkinSyncError>) -> Self {
        Self::Synced(match synced {
            Ok(synced) => Ok(Synced {
                count: synced.count,
                limit: synced.limit,
                failed: synced.failed.map(describe),
            }),
            Err(SkinSyncError::Unavailable) => Err(NotSynced::Unavailable),
            Err(SkinSyncError::LimitReached(limit)) => Err(NotSynced::LimitReached(limit)),
            Err(SkinSyncError::Failed(error)) => Err(NotSynced::Failed(describe(error))),
        })
    }
}

/// There while a sync was asked for that has to wait for the one that runs.
struct SyncAgain;

impl Global for SyncAgain {}

/// Syncs the library. If that runs already, it is done once more afterwards,
/// since it may have read the library before what this is asked for.
pub fn sync(cx: &mut App) {
    if !InFlight::start(Op::Sync, cx) {
        cx.set_global(SyncAgain);
    }
}

/// A failure that isn't about the Minecraft account goes the way of every
/// other op's instead, so [`MinecraftError::Failed`] isn't here.
pub type Outcome = Result<Did, MinecraftError>;

impl Op {
    /// The file of the skin of the library that it is about, if it is one.
    pub fn skin(&self) -> Option<&str> {
        match self {
            Self::Change { file, .. }
            | Self::Delete(file)
            | Self::StartSyncing(file)
            | Self::StopSyncing(file) => Some(file),
            Self::Wear(_, outfit) => outfit.skin.as_deref(),
            Self::Add(_) | Self::TakeOff(_) | Self::Sync => None,
        }
    }

    /// Whether it changes what a player wears.
    pub fn changes_look(&self) -> bool {
        matches!(self, Self::Wear(..) | Self::TakeOff(_))
    }

    fn asks_the_account(&self) -> bool {
        matches!(
            self,
            Self::Sync | Self::StartSyncing(_) | Self::StopSyncing(_)
        )
    }
}

impl ops::Op for Op {
    type Done = Outcome;

    /// The host changes one look at a time. The library can change meanwhile,
    /// except for the skin that is being put on.
    fn waits_for(&self, running: &Self) -> bool {
        match (self, running) {
            (Self::Add(_), Self::Add(_)) | (Self::Sync, Self::Sync) => true,
            _ if self.changes_look() && running.changes_look() => true,
            // Both leave the picture and the name of the skin as they are.
            _ if self.changes_look() && running.asks_the_account() => false,
            _ if self.asks_the_account() && running.changes_look() => false,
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
                let change = move |skins: &Skins| {
                    let skin = skins.change(&file, change)?;
                    Ok(Did::Library {
                        file: Some(skin.file),
                        is_synced: skin.is_synced,
                    })
                };
                return in_library(minecraft, change).await;
            }
            Self::Delete(file) => {
                let delete = move |skins: &Skins| {
                    let is_synced = skins.get(&file).is_ok_and(|skin| skin.is_synced);
                    skins.delete(&file)?;
                    let file = None;
                    Ok(Did::Library { file, is_synced })
                };
                return in_library(minecraft, delete).await;
            }
            Self::Sync => return Ok(Ok(minecraft.sync_skins().await.into())),
            Self::StartSyncing(file) => {
                return Ok(Ok(minecraft.start_syncing_skin(&file).await.into()));
            }
            Self::StopSyncing(file) => {
                return Ok(Ok(minecraft.stop_syncing_skin(&file).await.into()));
            }
        };
        match worn {
            Err(MinecraftError::Failed(error)) => Err(error),
            worn => Ok(worn.map(|wardrobe| Did::Wears(Box::new(wardrobe)))),
        }
    }

    fn ended(&self, result: &Result<Outcome, SharedString>, cx: &mut App) {
        let changed_synced = matches!(
            result,
            Ok(Ok(Did::Library {
                is_synced: true,
                ..
            }))
        );
        let again = matches!(self, Self::Sync) && cx.has_global::<SyncAgain>();
        if again {
            cx.remove_global::<SyncAgain>();
        }
        if changed_synced || again {
            sync(cx);
        }
        let failure = match result {
            Ok(Ok(Did::Added { refused, .. })) => refused.as_ref().map(|(names, error)| {
                t_with("skinsNotAdded", &[("names", names), ("error", error)])
            }),
            // The page says it, since the user didn't ask for this.
            Ok(Ok(Did::Synced(_))) if matches!(self, Self::Sync) => None,
            Ok(Ok(Did::Synced(Err(why)))) => Some(why.words()),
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
            (None, _) => {}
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
