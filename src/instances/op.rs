//! What is done to an instance.

use std::{collections::BTreeSet, path::PathBuf};

use gpui::{App, SharedString};
use quadrant_core::{
    account::minecraft::MinecraftError,
    error::is_signed_out,
    events::RunningGame,
    launcher::{
        files::Check,
        instance::{Instance, InstanceLoader, NewInstance},
        java::WrongJava,
        options::InstanceOptions,
        to_prism::ExportPart,
    },
    recently_deleted::DeletedItem,
};
use quadrant_host::{
    QuadrantHost,
    launcher::{GiveUp, Launcher, PackGame, PlayError, PlayOptions, Profiler, Stop},
    minecraft::NoPlayer,
};
use uuid::Uuid;

use super::{Group, Instances};
use crate::{
    i18n::{t, t_with},
    ops,
    pages::recently_deleted,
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
    /// The player of this Minecraft account plays it, or with `None` the one of
    /// the default account.
    Player(Option<Uuid>),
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
        how: PlayOptions,
    },
    /// Has the instance `to` ready to play a modpack, or else the one it is
    /// played with by now, or a new one. One that nobody named is left as it is
    /// if it has another game, see [`Outcome::OtherGame`].
    PlaceModpack {
        pack: String,
        to: Option<String>,
        /// Takes the modpack's Minecraft version and loader too.
        take_game: bool,
        /// Binds the modpack to the instance, or to none any more.
        bind: Option<bool>,
    },
    /// Has the modpack always played with a new instance, whatever it has.
    NewWorlds(String),
    /// Has the modpack always played with the instance `to`.
    Bind {
        pack: String,
        to: String,
        /// Another modpack to bind to it first. It is played with it too, but
        /// would no longer be once the instance is bound to others only.
        keep: Option<String>,
    },
    /// Has the modpack no longer played with an instance that others are played
    /// with too. It gets a new one, or none if none can be made for it.
    Unshare(String),
    /// Ends the game or the install.
    Stop(String),
    /// Installs all it needs, and replaces files that something has changed.
    Repair(String),
    Create(Box<NewInstance>),
    Edit {
        id: String,
        change: Change,
    },
    /// A group of the options that every instance follows.
    Defaults(Group, Box<InstanceOptions>),
    /// Where the program is on this computer, or `None` for nowhere.
    ProfilerAt(Profiler, Option<String>),
    Duplicate {
        id: String,
        name: String,
        with_worlds: bool,
    },
    /// Makes another instance with the same modpack as `plays`, or as the one
    /// that `pack` gets if it has none yet.
    PlayApart {
        pack: String,
        plays: Option<String>,
        name: String,
        with_worlds: bool,
    },
    Delete {
        id: String,
        /// The modpacks that are played with it. None of them goes on with
        /// another instance that has its mods, such as a copy: it gets a new one
        /// if there is any, unless none can be made for it.
        packs: Vec<String>,
    },
    /// Writes these parts of it to an archive that Prism Launcher imports.
    Export {
        id: String,
        /// The modpack it is exported as, which another can have replaced since
        /// that was chosen.
        pack: Option<String>,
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
    /// Opens the program on the instance's running game.
    Profile {
        id: String,
        profiler: Profiler,
    },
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
            | Self::Delete { id, .. }
            | Self::Export { id, .. }
            | Self::ApplyModpack { id, .. }
            | Self::DetachModpack(id)
            | Self::Profile { id, .. } => Some(id),
            Self::PlaceModpack { to, .. } => to.as_deref(),
            Self::PlayApart { plays, .. } => plays.as_deref(),
            Self::NewWorlds(_)
            | Self::Bind { .. }
            | Self::Unshare(_)
            | Self::Create(_)
            | Self::Defaults(..)
            | Self::ProfilerAt(..) => None,
        }
    }

    /// The modpacks that can be played with another instance after it.
    fn packs(&self) -> Vec<&String> {
        match self {
            Self::PlaceModpack { pack, .. }
            | Self::PlayApart { pack, .. }
            | Self::NewWorlds(pack)
            | Self::Unshare(pack) => vec![pack],
            Self::Bind { pack, keep, .. } => keep.iter().chain([pack]).collect(),
            Self::Delete { packs, .. } => packs.iter().collect(),
            _ => Vec::new(),
        }
    }

    /// Whether `self` leaves nothing of `earlier`, a change that hasn't started.
    pub(super) fn replaces(&self, earlier: &Self) -> bool {
        match (self, earlier) {
            (Self::Defaults(group, _), Self::Defaults(other, _)) => group == other,
            (Self::ProfilerAt(profiler, _), Self::ProfilerAt(other, _)) => profiler == other,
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
    /// The modpack is played with this instance and made for another game. Only
    /// a window can ask whether the instance is to get that.
    OtherGame {
        instance: Box<Instance>,
        needs: PackGame,
    },
    /// What can be put back.
    Deleted(DeletedItem),
    /// There is no player to start the game for. Only a window can ask what to
    /// do about it.
    NoPlayer(NoPlayer),
    /// The user chose a Java that can't run the version. Only a window can ask
    /// what to do about it.
    WrongJava(WrongJava),
    /// The user's command before the game failed, with this exit code if it has
    /// one.
    PreLaunchFailed(Option<i32>),
    /// The export is written, with this loader that Prism Launcher can't
    /// download.
    MissingLoader(String),
    /// The user connects the program's window to the game at this port.
    ListensAt(u16),
}

impl Outcome {
    /// What came of starting a game.
    pub fn of_start(started: Result<RunningGame, PlayError>) -> anyhow::Result<Self> {
        Ok(match started {
            Ok(_) => Self::Done,
            Err(PlayError::Cancelled) => Self::Cancelled,
            Err(PlayError::Account(error)) => Self::NoPlayer(error),
            // Nobody is signed in to Quadrant ID, which keeps the account.
            Err(PlayError::Failed(error)) if is_signed_out(&error) => {
                Self::NoPlayer(MinecraftError::Failed(error).into())
            }
            Err(PlayError::WrongJava(wrong)) => Self::WrongJava(wrong),
            Err(PlayError::PreLaunch(code)) => Self::PreLaunchFailed(code),
            Err(error) => return Err(error.into()),
        })
    }

    /// What the user is told of it wherever they are, if it is that.
    pub fn tell(&self, cx: &mut App) {
        if let Self::PreLaunchFailed(code) = self {
            let text = match code {
                Some(code) => t_with("instancePreLaunchFailed", &[("code", &code.to_string())]),
                None => t("instancePreLaunchEnded"),
            };
            snackbar::show(cx, SnackbarKind::Error, text);
        }
    }
}

impl ops::Op for Op {
    type Done = Outcome;

    /// The host allows one thing at a time per instance. Changes to what it is
    /// started with are quick and wait only for each other.
    fn waits_for(&self, running: &Self) -> bool {
        match (self, running) {
            (Self::Stop(id), Self::Stop(other)) => id == other,
            (Self::Stop(_), _) | (_, Self::Stop(_)) => false,
            (Self::Edit { .. } | Self::Defaults(..) | Self::ProfilerAt(..), _)
            | (_, Self::Edit { .. } | Self::Defaults(..) | Self::ProfilerAt(..)) => {
                self.replaces(running)
            }
            // There is one snackbar and one taskbar entry for how far it is.
            (Self::Create(_), Self::Create(_)) | (Self::Export { .. }, Self::Export { .. }) => true,
            (Self::Bind { to, .. }, Self::Delete { id, .. })
            | (Self::Delete { id, .. }, Self::Bind { to, .. })
                if to == id =>
            {
                true
            }
            _ if self
                .packs()
                .iter()
                .any(|pack| running.packs().contains(pack)) =>
            {
                true
            }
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
                    Some(id) => id,
                    None => {
                        let instance = launcher.for_modpack(&pack)?;
                        let needs = launcher.other_game(&instance, &pack);
                        if let Some(needs) = needs.filter(|_| !take_game) {
                            let instance = Box::new(instance);
                            return Ok(Outcome::OtherGame { instance, needs });
                        }
                        instance.id().to_string()
                    }
                };
                launcher.place_modpack(&id, &pack, take_game).await?;
                if let Some(binds) = bind {
                    launcher.bind_modpack(&pack, binds.then_some(&id))?;
                }
                return Ok(Outcome::Made(id));
            }
            Self::NewWorlds(pack) => {
                let new = launcher.new_for_modpack(&pack)?;
                launcher.bind_modpack(&pack, Some(new.id()))?;
            }
            Self::Bind { pack, to, keep } => {
                if let Some(keep) = keep {
                    launcher.bind_modpack(&keep, Some(&to))?;
                }
                launcher.bind_modpack(&pack, Some(&to))?;
            }
            Self::Unshare(pack) => {
                let new = new_if_possible(launcher, &pack);
                launcher.bind_modpack(&pack, new.as_deref())?;
            }
            Self::Play { id, how } => {
                return Outcome::of_start(launcher.play(&id, how).await);
            }
            Self::Stop(id) => launcher.stop(&id, Stop::Politely).await?,
            Self::Repair(id) => match launcher.install(&id, Check::Full).await {
                Ok(()) => {}
                Err(PlayError::Cancelled) => return Ok(Outcome::Cancelled),
                Err(error) => return Err(error.into()),
            },
            Self::Create(new) => {
                let id = launcher.create(*new)?.id().to_string();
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
                    Change::Player(player) => instance.account = player,
                    Change::Options(group, options) => group.copy(&options, &mut instance.options),
                })?;
            }
            Self::Defaults(group, options) => host.change_settings(|values| {
                let mut defaults = InstanceOptions::defaults(values);
                group.copy(&options, &mut defaults);
                defaults.save_as_defaults(values);
            })?,
            Self::ProfilerAt(profiler, program) => {
                host.change_settings(|values| profiler.setting().write(values, program))?
            }
            Self::Duplicate {
                id,
                name,
                with_worlds,
            } => {
                let copy = launcher.duplicate(&id, name, with_worlds).await?;
                return Ok(Outcome::Made(copy.id().to_string()));
            }
            Self::PlayApart {
                pack,
                plays,
                name,
                with_worlds,
            } => {
                let copy = launcher.play_apart(&pack, plays.as_deref(), name, with_worlds);
                return Ok(Outcome::Made(copy.await?.id().to_string()));
            }
            Self::Delete { id, packs } => {
                return Ok(Outcome::Deleted(delete(launcher, &id, packs).await?));
            }
            Self::Export {
                id,
                pack,
                parts,
                to,
                give_up,
            } => {
                if let Some(pack) = pack {
                    launcher.place_modpack(&id, &pack, false).await?;
                }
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
            Self::Profile { id, profiler } => {
                if let Some(port) = launcher.profile(&id, profiler).await? {
                    return Ok(Outcome::ListensAt(port));
                }
            }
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
            (_, Ok(outcome @ Outcome::PreLaunchFailed(_))) => outcome.tell(cx),
            (Self::Repair(_), Ok(Outcome::Done)) => {
                snackbar::show(cx, SnackbarKind::Success, t("instanceRepaired"))
            }
            (_, Ok(Outcome::Deleted(item))) => {
                let text = t_with("deletedNamed", &[("name", &item.name)]);
                recently_deleted::offer_undo(text, vec![item.clone()], cx);
            }
            (Self::Create(new), Ok(_)) => {
                let text = t_with("instanceCreated", &[("name", &new.name)]);
                snackbar::show(cx, SnackbarKind::Saved, text);
            }
            (Self::Duplicate { name, .. } | Self::PlayApart { name, .. }, Ok(_)) => {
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
            (Self::Profile { profiler, .. }, Ok(Outcome::ListensAt(port))) => {
                let port = port.to_string();
                let values = [("name", profiler.name()), ("port", &port[..])];
                snackbar::show(cx, SnackbarKind::Neutral, t_with("profilerPort", &values));
            }
            // The page shows these.
            _ => {}
        }
    }
}

/// A new instance for a modpack that gives up the one it has. The user wants
/// that also where none can be made, such as for a modpack that can't be read or
/// whose loader Quadrant doesn't offer.
fn new_if_possible(launcher: &Launcher, pack: &str) -> Option<String> {
    match launcher.new_for_modpack(pack) {
        Ok(new) => Some(new.id().to_string()),
        Err(error) => {
            log::warn!("Couldn't make a new instance for \"{pack}\": {error:#}");
            None
        }
    }
}

/// Deletes the instance `id`, and has those of `packs` that another one has the
/// mods of played with new ones.
async fn delete(launcher: &Launcher, id: &str, packs: Vec<String>) -> anyhow::Result<DeletedItem> {
    // Made first, so that none of them is played with another meanwhile.
    let mut made = Vec::new();
    let deleted = async {
        let all = launcher.list()?.instances;
        for pack in packs {
            let mut others = all.iter().filter(|info| info.instance.id() != id);
            if others.any(|info| info.modpack.as_ref() == Some(&pack))
                && let Some(new) = new_if_possible(launcher, &pack)
            {
                made.push((pack, new));
            }
        }
        launcher.move_to_deleted(id).await
    };
    let deleted = deleted.await;
    for (pack, new) in made {
        match &deleted {
            Ok(_) => launcher.bind_modpack(&pack, Some(&new))?,
            Err(_) => launcher.erase(&new).await?,
        }
    }
    deleted
}
