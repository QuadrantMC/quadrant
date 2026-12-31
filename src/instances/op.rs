//! What is done to an instance.

use std::{collections::BTreeSet, path::PathBuf};

use gpui::{App, SharedString};
use quadrant_core::{
    account::minecraft::MinecraftError,
    error::is_signed_out,
    launcher::{
        files::Check,
        instance::{InstanceLoader, NewInstance},
        options::InstanceOptions,
        to_prism::ExportPart,
    },
};
use quadrant_host::{
    QuadrantHost,
    launcher::{GiveUp, PlayError, PlayOptions, Stop},
    minecraft::NoPlayer,
};

use super::{Group, Instances};
use crate::{
    i18n::{t, t_with},
    ops,
    snackbar::{self, SnackbarKind},
    taskbar::{self, Job},
};

#[derive(Clone, Debug)]
pub enum Change {
    Name(String),
    Game {
        minecraft_version: String,
        loader: Option<InstanceLoader>,
    },
    /// The default Minecraft account plays it, instead of one of its own.
    DefaultAccount,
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
        id: String,
        demo: bool,
    },
    /// Has the instance `to`, or a new one, ready to play a modpack.
    PlaceModpack {
        pack: String,
        to: Option<String>,
        /// Takes the modpack's Minecraft version and loader too.
        take_game: bool,
        /// Binds the modpack to the instance, or to none any more.
        bind: Option<bool>,
    },
    /// Has the modpack always played with this instance, or with none in
    /// particular.
    Bind {
        pack: String,
        to: Option<String>,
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
    /// Writes these parts of it to an archive that Prism Launcher imports.
    Export {
        id: String,
        parts: BTreeSet<ExportPart>,
        to: PathBuf,
        give_up: GiveUp,
    },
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
            Self::Play { id, .. }
            | Self::Stop(id)
            | Self::Repair(id)
            | Self::Edit { id, .. }
            | Self::Duplicate { id, .. }
            | Self::Delete(id)
            | Self::Export { id, .. }
            | Self::ApplyModpack { id, .. }
            | Self::DetachModpack(id) => Some(id),
            Self::PlaceModpack { to, .. } => to.as_deref(),
            Self::Bind { .. } | Self::Create { .. } | Self::Defaults(..) => None,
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
    /// The instance with this id was made, or made ready.
    Made(String),
    /// There is no player to start the game for. Only a window can ask what to
    /// do about it.
    NoPlayer(NoPlayer),
    /// The user's command before the game failed, with this exit code if it has
    /// one.
    PreLaunchFailed(Option<i32>),
    /// The export is written, with this loader that Prism Launcher can't
    /// download.
    MissingLoader(String),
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
            // There is one snackbar and one taskbar entry for how far it is.
            (Self::Create { .. }, Self::Create { .. })
            | (Self::Export { .. }, Self::Export { .. }) => true,
            (
                Self::PlaceModpack { pack, .. } | Self::Bind { pack, .. },
                Self::PlaceModpack { pack: other, .. } | Self::Bind { pack: other, .. },
            ) if pack == other => true,
            _ => self.instance().is_some() && self.instance() == running.instance(),
        }
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Outcome> {
        let launcher = host.launcher();
        match self {
            Self::PlaceModpack {
                pack,
                to,
                take_game,
                bind,
            } => {
                let id = match to {
                    Some(id) => {
                        launcher.place_modpack(&id, &pack, take_game).await?;
                        id
                    }
                    None => launcher.new_for_modpack(&pack)?.id().to_string(),
                };
                if let Some(binds) = bind {
                    launcher.bind_modpack(&pack, binds.then_some(&id))?;
                }
                return Ok(Outcome::Made(id));
            }
            Self::Bind { pack, to } => launcher.bind_modpack(&pack, to.as_deref())?,
            Self::Play { id, demo } => {
                let options = PlayOptions {
                    demo,
                    ..PlayOptions::default()
                };
                match launcher.play(&id, options).await {
                    Ok(_) => {}
                    Err(PlayError::Cancelled) => return Ok(Outcome::Cancelled),
                    Err(PlayError::Account(error)) => return Ok(Outcome::NoPlayer(error)),
                    // Nobody is signed in to Quadrant ID, which keeps the account.
                    Err(PlayError::Failed(error)) if is_signed_out(&error) => {
                        return Ok(Outcome::NoPlayer(MinecraftError::Failed(error).into()));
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
                    Change::DefaultAccount => instance.account = None,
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
            Self::Export {
                id,
                parts,
                to,
                give_up,
            } => {
                let result = launcher.export_to_prism(&id, parts, to, give_up.clone());
                match result.await {
                    Err(_) if give_up.is_asked() => return Ok(Outcome::Cancelled),
                    result => {
                        if let Some(loader) = result?.missing_loader {
                            return Ok(Outcome::MissingLoader(loader));
                        }
                    }
                }
            }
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
        if matches!(self, Self::Export { .. }) {
            taskbar::clear(cx, Job::Export);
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
            (Self::Bind { pack, to: Some(id) }, Ok(_)) => bound(pack, id, cx),
            (
                Self::PlaceModpack {
                    pack,
                    bind: Some(true),
                    ..
                },
                Ok(Outcome::Made(id)),
            ) => bound(pack, id, cx),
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
            // It takes the place of how far it was.
            (Self::Export { .. }, Ok(Outcome::Cancelled)) => {
                snackbar::show(cx, SnackbarKind::Neutral, t("exportCancelled"));
            }
            (Self::Export { .. }, Ok(Outcome::MissingLoader(loader))) => {
                let text = t_with("exportMissingLoader", &[("loader", loader)]);
                snackbar::present(cx, snackbar::warning(text));
            }
            // The page shows these.
            _ => {}
        }
    }
}

/// Says which instance a modpack is bound to now.
fn bound(pack: &str, id: &str, cx: &mut App) {
    let instances = Instances::global(cx);
    let name = instances
        .read(cx)
        .get(id)
        // The list doesn't have one that was made just now.
        .map_or_else(|| pack.to_string(), |info| info.instance.name.clone());
    let text = t_with("modpackBound", &[("pack", pack), ("name", &name)]);
    snackbar::show(cx, SnackbarKind::Saved, text);
}
