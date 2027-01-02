//! Quadrant's own instances: keeping them, installing what they need, and the
//! games that run.
//!
//! [`Launcher::play`] does everything between the button and the game, and
//! [`HostEvent::Instance`](quadrant_core::events::HostEvent) tells of it. One
//! thing at a time happens to an instance, whichever Quadrant process does it:
//! starting it, or changing it with [`Launcher::delete`] and the like, while
//! something else is under way fails with `InstanceRunning`.
//!
//! A game is a process of its own and goes on when Quadrant closes. The next
//! one finds it by its [`record`], can stop it, and counts the time played.
//! Only what the game prints, its exit code and the command after it are lost
//! then.
//!
//! What the user typed for an instance, commands included, runs as it is. So
//! nothing imported, shared or synced may ever get into one, and a copy of
//! another launcher's instance goes without.

mod backups;
mod copying;
mod data_packs;
mod discord;
mod duplicate;
mod follow;
pub(crate) mod gate;
mod hooks;
mod importing;
mod logs;
mod mod_search;
mod moving;
mod other_games;
mod others;
mod output;
mod performance;
mod play;
mod process;
mod record;
mod run;
mod screenshots;
mod server_pack;
mod servers;
mod shared_logs;
mod shortcut;
mod slot;
#[cfg(all(test, unix))]
mod tests;
mod to_prism;
mod worlds;
mod wrong_java;

use std::{
    collections::{HashMap, HashSet},
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, Once, PoisonError, atomic::AtomicBool},
    time::SystemTime,
};

use chrono::{DateTime, Utc};
use quadrant_core::{
    Result,
    error::ErrorCode,
    events::{InstanceChange, InstanceEvent, LauncherAccess, RunningGame},
    game_dir::GameDir,
    game_dir::StrayMods,
    launcher::{
        graphics_cards,
        instance::{Instance, InstanceLoader, Instances, LoaderVersion, NewInstance},
        loaders,
        options::InstanceOptions,
        shared::Shared,
    },
    models::{InstallProgress, LogLine, ModLoader, WhilePlaying, stated_version},
    pack_dir::PackDir,
    ports::{EventSink as _, SettingsStore as _},
    recently_deleted::{DeletedItem, ModpackPlaces},
};
use serde::Serialize;
use tokio::sync::Semaphore;

use crate::{
    PutBack, config_store::ConfigStore, content::settle_games, events::Events, features::Features,
    minecraft::Minecraft,
};

pub use logs::LAST_RUN;
pub use mod_search::{SearchInfo, SuspectNow};
pub(crate) use moving::instances;
pub use other_games::{GameChoice, Imported};
pub use performance::Profiler;
pub use play::{PlayError, PlayOptions};
pub use quadrant_core::give_up::GiveUp;
pub use shared_logs::SharedLog;
pub use shortcut::{AppStart, PLAY, Place};
pub use slot::Stop;
pub use to_prism::Exported;

pub(crate) use discord::Discord;
use output::Output;
use screenshots::THUMBNAILS_AT_ONCE;
use slot::Job;
pub(crate) use slot::Slot;

/// What an instance does at the moment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum InstanceState {
    #[default]
    Idle,
    Installing {
        /// `None` until there is something to tell.
        progress: Option<InstallProgress>,
    },
    Running {
        game: RunningGame,
    },
}

/// An instance as a frontend shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceInfo {
    pub instance: Instance,
    /// The modpack that is applied to it.
    pub modpack: Option<String>,
    /// What that is made for, where the instance has another Minecraft version
    /// or loader. Its mods most likely don't load then.
    pub made_for: Option<PackGame>,
    /// Without a modpack, where its mods come from if they aren't its own.
    pub stray_mods: Option<StrayMods>,
    /// The picture of the world that was played last.
    pub world_picture: Option<PathBuf>,
    pub state: InstanceState,
}

impl InstanceInfo {
    /// Orders the instances of a modpack: the greatest is the one to play it
    /// with.
    pub fn suits_its_modpack(&self) -> impl Ord + use<> {
        (self.made_for.is_none(), self.instance.last_played)
    }
}

/// What the user wants of the app while a game runs that it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppMeanwhile {
    pub app: WhilePlaying,
    pub open_log: bool,
}

/// Every instance.
#[derive(Debug, Clone, Default)]
pub struct InstanceInfos {
    /// By their names.
    pub instances: Vec<InstanceInfo>,
    /// The ids of those whose file can't be read.
    pub unreadable: Vec<String>,
    /// The searches for a broken mod that aren't over, each of one of
    /// [`Self::instances`].
    pub searches: Vec<SearchInfo>,
}

/// All copies are the same launcher.
#[derive(Clone)]
pub struct Launcher {
    inner: Arc<Inner>,
}

struct Inner {
    instances: Instances,
    shared: Shared,
    config: ConfigStore,
    events: Events,
    minecraft: Arc<Minecraft>,
    discord: Discord,
    /// What this process does, by the ids of the instances.
    jobs: Mutex<HashMap<String, Arc<Job>>>,
    /// What each instance's last start here printed.
    outputs: Mutex<HashMap<String, Arc<Output>>>,
    /// The instances whose game another process started, and that are watched
    /// for its end.
    watched: Mutex<HashSet<String>>,
    /// The copies of instances that this process makes.
    copies: Mutex<Vec<GiveUp>>,
    /// The turns of those who want a thumbnail made.
    thumbnails: Arc<Semaphore>,
    /// Whether what is left of deleted instances was looked for.
    cleaned: Once,
    features: Arc<Features>,
    /// What [`Launcher::decide`] last decided.
    access: Mutex<LauncherAccess>,
    /// What [`Launcher::decide_only`] last decided. It changes while `access` is
    /// held.
    is_only: AtomicBool,
    /// Whether it is about to decide again.
    decides_again: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Launcher {
    pub(crate) fn new(
        instances: Instances,
        shared: Shared,
        config: ConfigStore,
        events: Events,
        minecraft: Arc<Minecraft>,
        features: Arc<Features>,
        discord: Discord,
    ) -> Self {
        let launcher = Self {
            inner: Arc::new(Inner {
                instances,
                shared,
                config,
                events,
                minecraft,
                discord,
                jobs: Mutex::default(),
                outputs: Mutex::default(),
                watched: Mutex::default(),
                copies: Mutex::default(),
                thumbnails: Arc::new(Semaphore::new(THUMBNAILS_AT_ONCE)),
                cleaned: Once::new(),
                features,
                access: Mutex::default(),
                is_only: AtomicBool::default(),
                decides_again: AtomicBool::default(),
            }),
        };
        launcher.decide();
        launcher
    }

    /// The files that all instances use. Core's lists of Minecraft versions,
    /// loaders and Javas ask for it.
    pub fn shared(&self) -> &Shared {
        &self.inner.shared
    }

    /// Needs a Tokio runtime, as does [`Self::get`], to hear of the end of
    /// games that another Quadrant started.
    pub fn list(&self) -> Result<InstanceInfos> {
        self.inner.cleaned.call_once(|| {
            let instances = self.inner.instances.clone();
            std::thread::spawn(move || {
                mod_search::erase_lost(&instances);
                if let Err(error) = instances.delete_leftovers() {
                    log::warn!("Couldn't delete what is left of instances: {error:#}");
                }
            });
        });
        let list = self.inner.instances.list()?;
        let searches = self.searches(&list);
        let instances = list.instances.into_iter();
        Ok(InstanceInfos {
            searches,
            instances: instances
                .map(|instance| self.describe(instance))
                .collect::<Result<_>>()?,
            unreadable: list.unreadable,
        })
    }

    pub fn get(&self, id: &str) -> Result<InstanceInfo> {
        self.describe(self.inner.instances.get(id)?)
    }

    fn describe(&self, instance: Instance) -> Result<InstanceInfo> {
        let mc_folder = self.inner.config.minecraft_folder()?;
        let state = self.state(instance.id())?;
        // Finding out the state can have counted the time of a game.
        let instance = self.inner.instances.get(instance.id())?;
        let game_dir = self.inner.instances.game_dir(instance.id())?;
        let modpack = game_dir.applied_pack(&mc_folder);
        let made_for = modpack
            .as_ref()
            .and_then(|modpack| self.other_game(&instance, modpack));
        Ok(InstanceInfo {
            made_for,
            stray_mods: game_dir.stray_mods(&mc_folder),
            world_picture: quadrant_core::launcher::worlds::last_picture(game_dir.root()),
            modpack,
            instance,
            state,
        })
    }

    /// What the modpack is made for, if the instance has another Minecraft
    /// version or loader.
    pub fn other_game(&self, instance: &Instance, modpack: &str) -> Option<PackGame> {
        let mc_folder = self.inner.config.minecraft_folder().ok()?;
        let game = PackGame::of(&mc_folder, modpack).ok()?;
        (!game.runs_in(instance)).then_some(game)
    }

    pub fn create(&self, new: NewInstance) -> Result<Instance> {
        self.require_ready()?;
        self.create_now(new)
    }

    fn create_now(&self, new: NewInstance) -> Result<Instance> {
        self.inner.instances.create(new).map(|new| self.as_new(new))
    }

    /// Plants an instance a later start finds, also while the launcher is hidden.
    #[cfg(any(test, feature = "test-support"))]
    pub fn create_kept(&self, new: NewInstance) -> Result<Instance> {
        self.create_now(new)
    }

    /// Changes what the instance is and how it starts. A game that runs keeps
    /// what it was started with.
    pub fn edit(&self, id: &str, change: impl FnOnce(&mut Instance)) -> Result<Instance> {
        self.inner.instances.edit(id, change)
    }

    /// Deletes an instance for good, which is for one that nobody has used yet.
    pub async fn erase(&self, id: &str) -> Result<()> {
        let mut slot = self.claim(id).await?;
        slot.unlock_file();
        lock(&self.inner.outputs).remove(id);
        let instances = self.inner.instances.clone();
        let (of, id) = (id.to_string(), id.to_string());
        let erased = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            instances.erase(&id)
        });
        erased.await??;
        self.try_to_end_search(&of).await;
        Ok(())
    }

    /// Moves the instance with its worlds to what was recently deleted, and
    /// nothing of a modpack that is applied to it.
    /// [`QuadrantHost::restore_deleted`](crate::QuadrantHost::restore_deleted)
    /// brings it back.
    pub async fn move_to_deleted(&self, id: &str) -> Result<DeletedItem> {
        let mut slot = self.claim(id).await?;
        // Windows doesn't move a folder with an open file in it.
        slot.unlock_file();
        lock(&self.inner.outputs).remove(id);
        let instances = self.inner.instances.clone();
        let (of, id) = (id.to_string(), id.to_string());
        let deleted = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            instances.delete(&id)
        });
        let deleted = deleted.await??;
        self.try_to_end_search(&of).await;
        Ok(deleted)
    }

    pub(crate) fn restore(&self, deleted: &str) -> Result<String> {
        self.inner.instances.restore(deleted)
    }

    /// Keeps the game of an instance from starting while something is put back
    /// into it.
    pub(crate) async fn claim_if_there(&self, id: &str) -> Result<Slot> {
        if self.inner.instances.get(id).is_err() {
            return Err(ErrorCode::DeletedFromMissing.into());
        }
        self.claim(id).await
    }

    /// Applies a modpack that is back to the instances that had it when it was
    /// `deleted`, unless they are gone, run right now or have other mods since.
    /// Notes in `back` which of them can't have it now, if the user sees them.
    pub(crate) async fn give_back_modpack(
        &self,
        back: &mut PutBack,
        places: &ModpackPlaces,
        deleted: DateTime<Utc>,
    ) {
        let name = &back.name;
        let mut without = Vec::new();
        for id in &places.instances {
            if let Err(error) = self.give_back_to(id, name, deleted).await {
                log::warn!("The instance {id:?} didn't get {name:?} back: {error:#}");
                without.push((id, error));
            }
        }
        if let Some(id) = &places.bound {
            let is_free = self.bound_to(name).is_none();
            if is_free && let Err(error) = self.inner.instances.bind(name, Some(id)) {
                log::warn!("The modpack {name:?} didn't get its instance back: {error:#}");
            }
        }
        self.give_back_place(name, places.place.clone());
        if !self.is_shown() {
            return;
        }
        let bound = self.bound_to(name);
        for (id, error) in without {
            let Ok(instance) = self.inner.instances.get(id) else {
                continue;
            };
            if bound.as_ref() == Some(id) {
                back.waits = Some(instance.name);
            } else {
                back.without.push((instance.name, error));
            }
        }
    }

    async fn give_back_to(&self, id: &str, modpack: &str, deleted: DateTime<Utc>) -> Result<()> {
        let Inner {
            instances, config, ..
        } = &*self.inner;
        let Ok(instance) = instances.get(id) else {
            return Ok(());
        };
        let _slot = self.claim(id).await?;
        // Mods that were played with aren't taken away either.
        let was_played = instance.last_played.is_some_and(|played| played > deleted);
        let since = match was_played {
            true => DateTime::UNIX_EPOCH,
            false => deleted,
        };
        let mc_folder = config.minecraft_folder()?;
        let game_dir = instances.game_dir(id)?;
        let runs_another = game_dir.applied_pack(&mc_folder).is_some()
            || game_dir
                .stray_mods(&mc_folder)
                .is_some_and(|it| it.is_there)
            || game_dir.has_mods_since(since);
        if runs_another {
            return Ok(());
        }
        instances.apply_modpack(id, &mc_folder, modpack)
    }

    /// The instance that a modpack is always played with.
    pub(crate) fn bound_to(&self, modpack: &str) -> Option<String> {
        let instances = self.inner.instances.list().ok()?.instances;
        let mut bound = instances.iter().filter(|it| it.is_bound_to(modpack));
        Some(bound.next()?.id().to_string())
    }

    /// The folder the game runs in.
    pub fn game_folder(&self, id: &str) -> Result<PathBuf> {
        Ok(self.game_dir(id)?.root().to_path_buf())
    }

    pub(crate) fn game_dir(&self, id: &str) -> Result<GameDir> {
        self.inner.instances.game_dir(id)
    }

    /// Makes the instance run a modpack, and with `take_game` also the modpack's
    /// Minecraft version and loader.
    pub async fn apply_modpack(&self, id: &str, modpack: &str, take_game: bool) -> Result<()> {
        let _slot = self.claim(id).await?;
        let mc_folder = self.inner.config.minecraft_folder()?;
        let game = take_game
            .then(|| PackGame::of(&mc_folder, modpack))
            .transpose()?;
        self.inner
            .instances
            .apply_modpack(id, &mc_folder, modpack)?;
        if let Some(game) = game {
            self.edit(id, |instance| game.give(instance))?;
        }
        self.give_server(id);
        settle_games(&self.inner.config);
        Ok(())
    }

    /// Gives the instance its own mods back.
    pub async fn detach_modpack(&self, id: &str) -> Result<()> {
        let _slot = self.claim(id).await?;
        let mc_folder = self.inner.config.minecraft_folder()?;
        self.inner.instances.detach_modpack(id, &mc_folder)?;
        settle_games(&self.inner.config);
        Ok(())
    }

    /// The instance to play a modpack with: the one it is bound to, or the one
    /// that runs it and was played last, those with the game it is made for
    /// first and none that another modpack is bound to, or a new one. Fails
    /// rather than make one while another can't be read, which may be its own. A
    /// bound one may have another modpack until [`Self::place_modpack`].
    pub fn for_modpack(&self, modpack: &str) -> Result<Instance> {
        let Inner { instances, .. } = &*self.inner;
        let list = instances.list()?;
        let mut bound = list.instances.into_iter();
        if let Some(bound) = bound.find(|instance| instance.is_bound_to(modpack)) {
            return Ok(bound);
        }
        let mc_folder = self.inner.config.minecraft_folder()?;
        let running = instances.running_pack(&mc_folder, modpack)?;
        let packs = PackDir::all(&mc_folder)?;
        let is_there = |name: &String| packs.iter().any(|pack| pack.name() == name);
        let running = running.iter().filter_map(|id| self.get(id).ok());
        let running = running.filter(|info| !info.instance.bound_modpacks().iter().any(is_there));
        if let Some(info) = running.max_by_key(InstanceInfo::suits_its_modpack) {
            return Ok(info.instance);
        }
        if !list.unreadable.is_empty() {
            return Err(ErrorCode::ModpackWorldsUnknown.into());
        }
        self.new_for_modpack(modpack)
    }

    /// Makes an instance that plays the modpack, as [`Self::apply_modpack`]
    /// has it, or none when that fails.
    pub async fn create_with_modpack(
        &self,
        new: NewInstance,
        modpack: &str,
        take_game: bool,
    ) -> Result<Instance> {
        let instance = self.create(new)?;
        let applied = self.apply_modpack(instance.id(), modpack, take_game);
        if let Err(error) = applied.await {
            // Without the modpack it is not what anybody asked for.
            self.inner.instances.erase(instance.id())?;
            return Err(error);
        }
        Ok(instance)
    }

    /// Makes an instance of the modpack's name for its game, and gives it the
    /// modpack.
    pub fn new_for_modpack(&self, modpack: &str) -> Result<Instance> {
        let mc_folder = self.inner.config.minecraft_folder()?;
        let game = PackGame::of(&mc_folder, modpack)?;
        self.require_ready()?;
        self.new_for_modpack_now(modpack, game)
    }

    /// [`Self::new_for_modpack`] without asking whether the launcher is shown.
    #[cfg(any(test, feature = "test-support"))]
    pub fn new_for_modpack_kept(&self, modpack: &str) -> Result<Instance> {
        let mc_folder = self.inner.config.minecraft_folder()?;
        let game = PackGame::of(&mc_folder, modpack)?;
        self.new_for_modpack_now(modpack, game)
    }

    fn new_for_modpack_now(&self, modpack: &str, game: PackGame) -> Result<Instance> {
        let Inner { instances, .. } = &*self.inner;
        let mc_folder = self.inner.config.minecraft_folder()?;
        let instance = self.create_now(NewInstance {
            name: instance_name(modpack),
            minecraft_version: game.minecraft_version,
            loader: game.loader.map(newest),
            options: InstanceOptions::default(),
        })?;
        let applied = instances.apply_modpack(instance.id(), &mc_folder, modpack);
        if let Err(error) = applied {
            instances.erase(instance.id())?;
            return Err(error);
        }
        self.give_server(instance.id());
        Ok(instance)
    }

    /// Has the instance `id` ready to play the modpack, as
    /// [`Self::apply_modpack`] does, unless it already is.
    pub async fn place_modpack(&self, id: &str, modpack: &str, take_game: bool) -> Result<()> {
        if !take_game && self.get(id)?.modpack.as_deref() == Some(modpack) {
            return Ok(());
        }
        self.apply_modpack(id, modpack, take_game).await
    }

    /// Has the modpack always played with the instance `id`, or with none in
    /// particular. The instance gets the modpack when that is played.
    pub fn bind_modpack(&self, modpack: &str, id: Option<&str>) -> Result<()> {
        if id.is_some() {
            PackDir::open(&self.inner.config.minecraft_folder()?, modpack)?;
        }
        self.inner.instances.bind(modpack, id)
    }

    /// What the app does once the instance's game runs.
    pub fn while_playing(&self, id: &str) -> Result<AppMeanwhile> {
        let options = self.inner.instances.get(id)?.options;
        let options = options.or(&InstanceOptions::defaults(&self.inner.config.entries()?));
        Ok(AppMeanwhile {
            app: options.while_playing.unwrap_or_default(),
            open_log: options.open_log.unwrap_or_default(),
        })
    }

    /// The computer's graphics cards. There is a choice when there are several.
    pub async fn graphics_cards(&self) -> Vec<graphics_cards::Card> {
        graphics_cards::list().await
    }

    /// The newest report of a crash there is, however old. [`Self::runs`] has
    /// all of them.
    pub fn crash_report(&self, id: &str) -> Result<Option<PathBuf>> {
        let folder = self.game_folder(id)?;
        Ok(run::crash_report(&folder, SystemTime::UNIX_EPOCH))
    }

    /// The last lines that the instance's last start printed, the newest last.
    pub fn log(&self, id: &str) -> Result<Vec<LogLine>> {
        let folder = self.inner.instances.run_folder(id)?;
        let printed = lock(&self.inner.outputs).get(id).cloned();
        Ok(printed.map_or_else(|| output::read_kept(&folder), |output| output.lines()))
    }

    /// Follows the settings that were just changed.
    pub(crate) fn settings_changed(&self) {
        self.inner.discord.look_again();
        self.decide();
    }

    fn tell(&self, id: &str, change: InstanceChange) {
        match &change {
            InstanceChange::Started(game) => self.show_in_discord(id, game),
            InstanceChange::Ended(_) => self.inner.discord.ended(id),
            _ => {}
        }
        let is_over = matches!(
            change,
            InstanceChange::Ended(_) | InstanceChange::NotInstalling
        );
        self.inner
            .events
            .publish(quadrant_core::events::HostEvent::Instance(InstanceEvent {
                instance: id.to_string(),
                change,
            }));
        if is_over {
            self.decide();
        }
    }

    /// Fails with `InstanceRunning` while a game runs with this modpack.
    pub(crate) fn require_stopped(&self, modpack: &str) -> Result<()> {
        for id in self.running_pack(modpack) {
            if matches!(self.state(&id)?, InstanceState::Running { .. }) {
                return Err(ErrorCode::InstanceRunning.into());
            }
        }
        Ok(())
    }
}

/// What the instance that is made for a modpack is called.
pub fn instance_name(modpack: &str) -> String {
    let name: String = modpack.chars().take(100).collect();
    name.trim().to_string()
}

fn newest(kind: ModLoader) -> InstanceLoader {
    InstanceLoader {
        kind,
        version: LoaderVersion::Latest,
    }
}

/// The game that a modpack is made for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackGame {
    pub minecraft_version: String,
    pub loader: Option<ModLoader>,
}

impl fmt::Display for PackGame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.loader {
            Some(loader) => write!(f, "{loader} {}", self.minecraft_version),
            None => write!(f, "Minecraft {}", self.minecraft_version),
        }
    }
}

impl PackGame {
    fn of(mc_folder: &Path, modpack: &str) -> Result<Self> {
        let manifest = PackDir::open(mc_folder, modpack)?.manifest()?;
        let manifest = manifest.ok_or(ErrorCode::GameVersionMissing)?;
        Self::stated(&manifest.version, manifest.mod_loader)
    }

    /// The game of a modpack that states these. Fails if no instance can have
    /// it.
    pub fn stated(version: &str, loader: ModLoader) -> Result<Self> {
        let version = stated_version(version).ok_or(ErrorCode::GameVersionMissing)?;
        let loader = match loader {
            ModLoader::Unknown => None,
            loader if loaders::OFFERED.contains(&loader) => Some(loader),
            _ => return Err(ErrorCode::LoaderUnavailable.into()),
        };
        Ok(Self {
            minecraft_version: version.to_string(),
            loader,
        })
    }

    /// Quilt runs Fabric's mods too, and a modpack that names no loader leaves
    /// it open.
    pub fn runs_in(&self, instance: &Instance) -> bool {
        let loader = instance.loader.as_ref().map(|loader| loader.kind);
        self.minecraft_version == instance.minecraft_version
            && (self.loader.is_none()
                || self.loader == loader
                || (self.loader, loader) == (Some(ModLoader::Fabric), Some(ModLoader::Quilt)))
    }

    /// Leaves the choice of a loader's version where it still can be meant.
    fn give(self, instance: &mut Instance) {
        let same_version = instance.minecraft_version == self.minecraft_version;
        let chosen = instance.loader.take().filter(|chosen| {
            let is_exact = matches!(chosen.version, LoaderVersion::Exact { .. });
            Some(chosen.kind) == self.loader && (same_version || !is_exact)
        });
        instance.loader = chosen.or_else(|| self.loader.map(newest));
        instance.minecraft_version = self.minecraft_version;
    }
}
