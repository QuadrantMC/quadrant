//! What is done to an instance.

use gpui::{App, SharedString};
use quadrant_core::{
    account::minecraft::MinecraftError,
    error::is_signed_out,
    launcher::{
        files::Check,
        instance::{InstanceLoader, NewInstance},
        options::InstanceOptions,
    },
};
use quadrant_host::{
    QuadrantHost,
    launcher::{PlayError, PlayOptions, Stop},
};

use super::{Group, Instances};
use crate::{
    i18n::{t, t_with},
    ops,
    snackbar::{self, SnackbarKind},
};

/// What a Play button starts.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Target {
    /// The instance with this id.
    Instance(String),
    /// The instance that has the modpack of this name, or a new one.
    Modpack(String),
}

#[derive(Clone, Debug)]
pub enum Change {
    Name(String),
    Game {
        minecraft_version: String,
        loader: Option<InstanceLoader>,
    },
    /// One group of the options, as it is in these.
    Options(Group, Box<InstanceOptions>),
}

impl Change {
    /// Whether both change the same thing.
    fn is_alike(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Options(group, _), Self::Options(other, _)) => group == other,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Op {
    Play {
        target: Target,
        demo: bool,
    },
    /// Ends the game or the install.
    Stop(String),
    /// Installs all it needs, and replaces files that something has changed.
    Repair(String),
    Create {
        new: Box<NewInstance>,
        modpack: Option<String>,
    },
    Edit {
        id: String,
        change: Change,
    },
    /// A group of the options that every instance follows.
    Defaults(Group, Box<InstanceOptions>),
    Duplicate {
        id: String,
        name: String,
    },
    Delete(String),
    ApplyModpack {
        id: String,
        pack: String,
        /// Takes the modpack's Minecraft version and loader too.
        take_game: bool,
    },
    DetachModpack(String),
}

impl Op {
    /// The instance it does something to, if there is one yet.
    pub fn instance(&self) -> Option<&str> {
        match self {
            Self::Play {
                target: Target::Instance(id),
                ..
            }
            | Self::Stop(id)
            | Self::Repair(id)
            | Self::Edit { id, .. }
            | Self::Duplicate { id, .. }
            | Self::Delete(id)
            | Self::ApplyModpack { id, .. }
            | Self::DetachModpack(id) => Some(id),
            Self::Play {
                target: Target::Modpack(_),
                ..
            }
            | Self::Create { .. }
            | Self::Defaults(..) => None,
        }
    }

    /// Whether `self` leaves nothing of `earlier`, a change that hasn't started.
    pub(super) fn replaces(&self, earlier: &Self) -> bool {
        match (self, earlier) {
            (Self::Defaults(group, _), Self::Defaults(other, _)) => group == other,
            (
                Self::Edit { id, change },
                Self::Edit {
                    id: other_id,
                    change: other,
                },
            ) => id == other_id && change.is_alike(other),
            _ => false,
        }
    }
}

/// What came of an op that didn't fail.
#[derive(Debug)]
pub enum Outcome {
    Done,
    /// The user stopped it.
    Cancelled,
    /// The instance with this id was made.
    Made(String),
    /// There is no player to start the game for. Only a window can ask what to
    /// do about it.
    NoPlayer(MinecraftError),
    /// The user's command before the game failed, with this exit code if it has
    /// one.
    PreLaunchFailed(Option<i32>),
}

impl ops::Op for Op {
    type Done = Outcome;

    /// The host allows one thing at a time per instance. Changes to what it is
    /// started with are quick and wait only for each other.
    fn waits_for(&self, running: &Self) -> bool {
        match (self, running) {
            (Self::Stop(id), Self::Stop(other)) => id == other,
            (Self::Stop(_), _) | (_, Self::Stop(_)) => false,
            (Self::Edit { .. } | Self::Defaults(..), _)
            | (_, Self::Edit { .. } | Self::Defaults(..)) => self.replaces(running),
            (Self::Create { .. }, Self::Create { .. }) => true,
            (
                Self::Play { target, .. },
                Self::Play {
                    target: running, ..
                },
            ) => target == running,
            _ => self.instance().is_some() && self.instance() == running.instance(),
        }
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Outcome> {
        let launcher = host.launcher();
        match self {
            Self::Play { target, demo } => {
                let id = match target {
                    Target::Instance(id) => id,
                    Target::Modpack(pack) => launcher.for_modpack(&pack)?.id().to_string(),
                };
                match launcher.play(&id, PlayOptions { demo }).await {
                    Ok(_) => {}
                    Err(PlayError::Cancelled) => return Ok(Outcome::Cancelled),
                    Err(PlayError::Account(error)) => return Ok(Outcome::NoPlayer(error)),
                    // Nobody is signed in to Quadrant ID, which keeps the account.
                    Err(PlayError::Failed(error)) if is_signed_out(&error) => {
                        return Ok(Outcome::NoPlayer(MinecraftError::Failed(error)));
                    }
                    Err(PlayError::PreLaunch(code)) => return Ok(Outcome::PreLaunchFailed(code)),
                    Err(error) => return Err(error.into()),
                }
            }
            Self::Stop(id) => launcher.stop(&id, Stop::Politely).await?,
            Self::Repair(id) => match launcher.install(&id, Check::Full).await {
                Ok(()) => {}
                Err(PlayError::Cancelled) => return Ok(Outcome::Cancelled),
                Err(error) => return Err(error.into()),
            },
            Self::Create { new, modpack } => {
                let id = launcher.create(*new)?.id().to_string();
                if let Some(pack) = modpack
                    && let Err(error) = launcher.apply_modpack(&id, &pack, false).await
                {
                    // Without the modpack it is not what was asked for.
                    launcher.delete(&id).await?;
                    return Err(error);
                }
                return Ok(Outcome::Made(id));
            }
            Self::Edit { id, change } => {
                launcher.edit(&id, |instance| match change {
                    Change::Name(name) => instance.name = name,
                    Change::Game {
                        minecraft_version,
                        loader,
                    } => {
                        instance.minecraft_version = minecraft_version;
                        instance.loader = loader;
                    }
                    Change::Options(group, options) => group.copy(&options, &mut instance.options),
                })?;
            }
            Self::Defaults(group, options) => host.change_settings(|values| {
                let mut defaults = InstanceOptions::defaults(values);
                group.copy(&options, &mut defaults);
                defaults.save_as_defaults(values);
            })?,
            Self::Duplicate { id, name } => {
                let copy = launcher.duplicate(&id, name).await?;
                return Ok(Outcome::Made(copy.id().to_string()));
            }
            Self::Delete(id) => launcher.delete(&id).await?,
            Self::ApplyModpack {
                id,
                pack,
                take_game,
            } => launcher.apply_modpack(&id, &pack, take_game).await?,
            Self::DetachModpack(id) => launcher.detach_modpack(&id).await?,
        }
        Ok(Outcome::Done)
    }

    fn ended(&self, result: &Result<Outcome, SharedString>, cx: &mut App) {
        if !matches!(self, Self::Defaults(..)) {
            Instances::changed(cx);
        }
        match (self, result) {
            (_, Err(error)) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
            (_, Ok(Outcome::PreLaunchFailed(code))) => {
                let text = match code {
                    Some(code) => t_with("instancePreLaunchFailed", &[("code", &code.to_string())]),
                    None => t("instancePreLaunchEnded"),
                };
                snackbar::show(cx, SnackbarKind::Error, text)
            }
            (Self::Repair(_), Ok(Outcome::Done)) => {
                snackbar::show(cx, SnackbarKind::Success, t("instanceRepaired"))
            }
            (Self::Delete(_), Ok(_)) => {
                snackbar::show(cx, SnackbarKind::Deleted, "");
            }
            (Self::Create { new, .. }, Ok(_)) => {
                let text = t_with("instanceCreated", &[("name", &new.name)]);
                snackbar::show(cx, SnackbarKind::Saved, text);
            }
            (Self::Duplicate { name, .. }, Ok(_)) => {
                let text = t_with("instanceCreated", &[("name", name)]);
                snackbar::show(cx, SnackbarKind::Saved, text);
            }
            // The page shows these.
            _ => {}
        }
    }
}
