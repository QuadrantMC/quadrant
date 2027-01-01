//! What is done to the worlds and servers of a game.

use std::path::PathBuf;

use gpui::{App, SharedString};
use quadrant_core::{
    launcher::{servers::ServerRow, worlds::backups::Backup},
    recently_deleted::DeletedItem,
};
use quadrant_host::QuadrantHost;

use super::data_packs;
use crate::{
    i18n::{t_count, t_with},
    instances::{self, Instances},
    ops::{self, InFlight},
    pages::recently_deleted,
    snackbar::{self, Action, SnackbarKind},
};

/// Something about the instance with the id `of`.
#[derive(Clone, Debug, PartialEq)]
pub struct Op {
    pub of: String,
    pub act: Act,
}

/// `world` is always the folder of one, and `called` its name.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Import(PathBuf),
    BackUp {
        world: String,
        called: String,
    },
    /// Copies the world into the instance `to`, which can be its own.
    Copy {
        world: String,
        to: String,
        name: String,
    },
    Rename {
        world: String,
        name: String,
    },
    Delete {
        world: String,
        called: String,
    },
    /// Makes a world of the backup, next to the one it is of.
    RestoreAsNew {
        backup: String,
        name: String,
    },
    /// Puts the world of the backup where it was.
    RestoreInPlace {
        backup: String,
        world: String,
        called: String,
    },
    AddServer {
        name: String,
        address: String,
    },
    EditServer {
        row: ServerRow,
        name: String,
        address: String,
    },
    MoveServer {
        row: ServerRow,
        to: usize,
    },
    RemoveServer(ServerRow),
}

impl Act {
    /// The world this does something to.
    pub fn world(&self) -> Option<&str> {
        match self {
            Self::BackUp { world, .. }
            | Self::Copy { world, .. }
            | Self::Rename { world, .. }
            | Self::Delete { world, .. }
            | Self::RestoreInPlace { world, .. } => Some(world),
            _ => None,
        }
    }

    /// The backup this restores.
    pub fn backup(&self) -> Option<&String> {
        match self {
            Self::RestoreAsNew { backup, .. } | Self::RestoreInPlace { backup, .. } => Some(backup),
            _ => None,
        }
    }

    pub fn restore_in_place(backup: &Backup) -> Self {
        Self::RestoreInPlace {
            backup: backup.file.clone(),
            world: backup.world.clone(),
            called: backup.name.clone(),
        }
    }
}

/// What came of an op that didn't fail.
#[derive(Debug)]
pub enum Outcome {
    Done,
    /// The names of the worlds.
    Imported(Vec<String>),
    BackedUp(PathBuf),
    Deleted(DeletedItem),
}

impl Op {
    /// The instances whose files it needs for itself.
    fn holds(&self, id: &str) -> bool {
        self.of == id || matches!(&self.act, Act::Copy { to, .. } if to == id)
    }
}

/// Whether something is done to the worlds or servers of the instance `id`.
pub fn is_any(id: &str, cx: &App) -> bool {
    InFlight::<Op>::is_any(cx, |op| op.holds(id))
}

impl ops::Op for Op {
    type Done = Outcome;

    /// The host allows one thing at a time per instance.
    fn waits_for(&self, running: &Self) -> bool {
        running.holds(&self.of) || matches!(&self.act, Act::Copy { to, .. } if running.holds(to))
    }

    fn blocked(&self, cx: &App) -> bool {
        InFlight::<instances::Op>::is_any(cx, |op| op.instance().is_some_and(|id| self.holds(id)))
            || InFlight::<data_packs::Op>::is_any(cx, |op| self.holds(&op.of))
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Outcome> {
        let (launcher, id) = (host.launcher(), self.of.as_str());
        match self.act {
            Act::Import(from) => {
                let folders = launcher.import_worlds(id, from).await?;
                let there = launcher.describe_worlds(id).await?.into_iter();
                let worlds = there.filter(|world| folders.contains(&world.folder));
                let names = worlds.map(|world| world.name).collect();
                return Ok(Outcome::Imported(names));
            }
            Act::BackUp { world, .. } => {
                let backup = launcher.back_up_world(id, &world).await?;
                return Ok(Outcome::BackedUp(backup));
            }
            Act::Delete { world, .. } => {
                let deleted = launcher.delete_world(id, &world).await?;
                return Ok(Outcome::Deleted(deleted));
            }
            Act::Copy { world, to, name } => {
                launcher.copy_world(id, &world, &to, Some(&name)).await?;
            }
            Act::RestoreAsNew { backup, name } => {
                launcher
                    .restore_world_as_new(id, &backup, Some(&name))
                    .await?;
            }
            Act::RestoreInPlace { backup, .. } => {
                launcher.restore_world(id, &backup).await?;
            }
            Act::Rename { world, name } => launcher.rename_world(id, &world, &name).await?,
            Act::AddServer { name, address } => launcher.add_server(id, &name, &address).await?,
            Act::EditServer { row, name, address } => {
                launcher.edit_server(id, row, &name, &address).await?;
            }
            Act::MoveServer { row, to } => launcher.reorder_server(id, row, to).await?,
            Act::RemoveServer(row) => launcher.remove_server(id, row).await?,
        }
        Ok(Outcome::Done)
    }

    fn ended(&self, result: &Result<Outcome, SharedString>, cx: &mut App) {
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => return snackbar::show(cx, SnackbarKind::Error, error.clone()),
        };
        if matches!(
            self.act,
            Act::Import(_)
                | Act::Delete { .. }
                | Act::Copy { .. }
                | Act::RestoreAsNew { .. }
                | Act::RestoreInPlace { .. }
        ) {
            // The game's icon can be the picture of a world.
            Instances::changed(cx);
        }
        match (outcome, &self.act) {
            (Outcome::Imported(worlds), _) => {
                let text = match &worlds[..] {
                    [world] => t_with("worldImported", &[("name", world)]),
                    worlds => t_count("worldsImported", worlds.len(), &[]),
                };
                snackbar::show(cx, SnackbarKind::Success, text);
            }
            (Outcome::BackedUp(backup), Act::BackUp { called, .. }) => {
                let text = t_with("worldBackedUp", &[("name", called)]);
                let backup = backup.clone();
                let show = Action::new("showInFolder", move |_, cx| cx.reveal_path(&backup));
                snackbar::offer(cx, SnackbarKind::Success, text, vec![show]);
            }
            (Outcome::Deleted(deleted), Act::Delete { called, .. }) => {
                let text = t_with("worldDeleted", &[("name", called)]);
                recently_deleted::offer_undo(text, vec![deleted.clone()], cx);
            }
            (_, Act::RestoreAsNew { name, .. } | Act::RestoreInPlace { called: name, .. }) => {
                let text = t_with("worldRestored", &[("name", name)]);
                snackbar::show(cx, SnackbarKind::Success, text);
            }
            (_, Act::Copy { to, name, .. }) if *to == self.of => {
                let text = t_with("worldCopiedHere", &[("name", name)]);
                snackbar::show(cx, SnackbarKind::Success, text);
            }
            (_, Act::Copy { to, name, .. }) => {
                let instances = Instances::global(cx);
                let there = instances.read(cx).get(to);
                let there = there.map_or(to.clone(), |info| info.instance.name.clone());
                let text = t_with("worldCopied", &[("name", name), ("to", &there)]);
                snackbar::show(cx, SnackbarKind::Success, text);
            }
            // The list shows these.
            _ => {}
        }
    }
}
