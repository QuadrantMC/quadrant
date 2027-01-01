//! From the button to the game: who plays, what is missing, the command before
//! it, and the process.

use std::{
    fmt,
    fs::{File, TryLockError},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, anyhow};
use chrono::{Local, Utc};
use quadrant_core::{
    account::minecraft::MinecraftError,
    error::ErrorCode,
    events::{InstanceChange, PlayingAs, RunningGame, RunningLoader},
    game_dir::{AbsentContent, GameVersion},
    launcher::{
        command::{self, GameCommand, Named, Start},
        files::Check,
        graphics::{self, Graphics},
        graphics_cards,
        install::install_java,
        instance::Instance,
        java::{self, WrongJava},
        loaders::{self, InstalledGame},
        options::StartOptions,
        recording::Recording,
        servers,
        worlds::world_path,
    },
    models::{GraphicsChoice, InstallProgress, LogLevel, QuickPlay},
    modpacks::history::finish,
    pack_dir::PackDir,
    ports::SettingsStore as _,
    settings::LAUNCHER_JAVA,
};
use tokio::process::{Child, Command};

use super::{
    InstanceInfo, InstanceState, Launcher,
    backups::BackedUp,
    gate,
    hooks::Hooks,
    lock,
    output::{Lines, Output},
    process::{Process, on_its_own, outlives_its_reader},
    record::Record,
    run::Running,
    slot::Slot,
    wrong_java,
};
use crate::minecraft::{NoPlayer, PlayAs, Player};

/// How a game is started, on top of what its instance says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayOptions {
    /// Starts the demo that the game itself limits, which takes no account.
    pub demo: bool,
    /// Goes straight into this world or server, this one time, instead of what
    /// the instance says. Opening a world works since Minecraft 1.20. An older
    /// one starts at its title screen.
    pub straight_into: Option<QuickPlay>,
    /// Starts it with a Java that can't run its version, too.
    pub any_java: bool,
    /// Has Java record what the game does. See [`Launcher::recordings`].
    pub record: bool,
    /// Starts it without backing up the worlds that other mods were played with.
    pub skip_backups: bool,
    /// Who plays this once. Without an account in it the instance's own plays,
    /// or else the default one.
    pub player: PlayAs,
}

/// Why no game started. Each program has its own words for all but
/// the last.
#[derive(Debug)]
pub enum PlayError {
    /// There is no Minecraft session. With `PasswordRequired`,
    /// [`Minecraft::unlock`](crate::minecraft::Minecraft::unlock) gets one for
    /// the connection in it, and then playing works. With `NotConnected` only
    /// the demo does, and with `AccountGone` or `NameGone` the user has to say who plays.
    Account(NoPlayer),
    /// [`Launcher::stop`] was called.
    Cancelled,
    /// The command before the game failed, with this exit code if it has one.
    PreLaunch(Option<i32>),
    /// The user chose a Java that can't run the version. Nothing was
    /// downloaded. [`JavaChoice::Automatic`](quadrant_core::models::JavaChoice)
    /// solves it, and with [`PlayOptions::any_java`] or after
    /// [`Launcher::accept_java`] the game starts all the same.
    WrongJava(WrongJava),
    Failed(anyhow::Error),
}

impl fmt::Display for PlayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Account(nobody) => nobody.error.fmt(f),
            Self::Cancelled => f.write_str("cancelled"),
            Self::PreLaunch(Some(code)) => {
                write!(
                    f,
                    "the command before the game failed with exit code {code}"
                )
            }
            Self::PreLaunch(None) => f.write_str("the command before the game was ended"),
            Self::WrongJava(WrongJava {
                minecraft_version,
                needed,
                chosen,
            }) => write!(
                f,
                "Minecraft {minecraft_version} needs Java {needed} and can't run with Java {chosen}"
            ),
            Self::Failed(error) => write!(f, "{error:#}"),
        }
    }
}

impl From<anyhow::Error> for PlayError {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

/// `PlayError` is no `std::error::Error`, so that this can keep the
/// [`ErrorCode`](quadrant_core::error::ErrorCode) of a failure that has one.
impl From<PlayError> for anyhow::Error {
    fn from(error: PlayError) -> Self {
        match error {
            PlayError::Failed(error) => error,
            PlayError::Account(nobody) => nobody.error.into(),
            error => anyhow!("{error}"),
        }
    }
}

type Result<T, E = PlayError> = std::result::Result<T, E>;

/// Everything an instance needs, on the disk.
struct Prepared {
    game: InstalledGame,
    graphics: Graphics,
    /// Keeps [`Launcher::tidy`] away until the game's record is there.
    _installing: File,
}

impl Launcher {
    /// Starts the instance's game: gets a Minecraft session, finds the versions
    /// its choices mean, installs what is missing, and runs the user's command
    /// before it. Returns when the game's process runs, which goes on by
    /// itself. Dropping the future or [`Self::stop`] cancels all of it.
    ///
    /// The Quadrant ID and the Minecraft account are looked at first, so that
    /// nothing is downloaded for somebody who can't play.
    pub async fn play(&self, id: &str, options: PlayOptions) -> Result<RunningGame> {
        self.require_quadrant_id()?;
        let mut slot = self.claim(id).await?;
        self.now_installing(&mut slot)?;
        let job = slot.job.clone();
        let running = tokio::select! {
            biased;
            () = job.asked_to_stop() => return Err(PlayError::Cancelled),
            running = self.start(&slot, &options) => running?,
        };
        // Nothing here waits anymore, so the game can't be lost.
        let game = running.record.game.clone();
        slot.farewell = None;
        *lock(&slot.job.state) = InstanceState::Running { game: game.clone() };
        slot.end_install();
        self.tell(id, InstanceChange::Started(game.clone()));
        tokio::spawn(self.clone().follow(slot, running));
        Ok(game)
    }

    /// Installs what the instance needs without starting it. [`Check::Full`]
    /// also replaces files that something has changed.
    pub async fn install(&self, id: &str, check: Check) -> Result<()> {
        self.require_quadrant_id()?;
        let mut slot = self.claim(id).await?;
        self.now_installing(&mut slot)?;
        let job = slot.job.clone();
        let install = async {
            let instance = self.inner.instances.get(id)?;
            let options = instance.options.resolve(&self.inner.config.entries()?)?;
            self.prepare(&slot, &instance, &options, check).await
        };
        tokio::select! {
            biased;
            () = job.asked_to_stop() => Err(PlayError::Cancelled),
            installed = install => installed.map(drop),
        }
    }

    fn now_installing(&self, slot: &mut Slot) -> quadrant_core::Result<()> {
        slot.begin_install()?;
        *lock(&slot.job.state) = InstanceState::Installing { progress: None };
        slot.farewell = Some(InstanceChange::NotInstalling);
        // It may have been hidden since the button was pressed.
        self.decide();
        Ok(())
    }

    async fn start(&self, slot: &Slot, play: &PlayOptions) -> Result<Running> {
        let id = &slot.id;
        let instances = &self.inner.instances;
        let instance = instances.get(id)?;
        let info = self.describe(instance.clone())?;
        if let Some(stray) = &info.stray_mods
            && !stray.is_there
            && instance.loader.is_some()
        {
            // A world that is opened without its mods can lose what they put
            // into it.
            return Err(PlayError::Failed(ErrorCode::InstanceModpackMissing.into()));
        }
        let game_folder = self.game_folder(id)?;
        match &play.straight_into {
            Some(QuickPlay::World { folder }) => drop(world_path(&game_folder, folder)?),
            Some(QuickPlay::Server { address }) => drop(servers::check_address(address)?),
            None => {}
        }
        let mut options = instance.options.resolve(&self.inner.config.entries()?)?;
        options.quick_play = play.straight_into.clone().or(options.quick_play);
        if let Some(QuickPlay::Server { address }) = &mut options.quick_play {
            // A ping of it asked the same server. What an import brought can be
            // anything.
            match servers::check_address(address) {
                Ok(checked) => *address = checked,
                Err(_) => options.quick_play = None,
            }
        }
        let who = PlayAs {
            account: play.player.account.or(instance.account),
            ..play.player
        };
        let mut player = match play.demo {
            true => None,
            false => Some(self.player(who).await?),
        };

        if !play.any_java
            && let Some(wrong) = self.wrong_java(&instance, &options.java).await?
        {
            return Err(PlayError::WrongJava(wrong));
        }

        let mut prepared = self
            .prepare(slot, &instance, &options, Check::Quick)
            .await?;
        graphics_cards::choose(options.graphics_card, &mut prepared.graphics.env).await;
        let wanted = options.back_up_worlds && !play.skip_backups;
        let mut backed_up = self
            .back_up_changed(slot, &instance, wanted, BackedUp::default())
            .await;
        // A download or a backup can outlast a session.
        if let Some(Player::Online(session)) = &player
            && !session.is_fresh()
        {
            let same = PlayAs {
                account: Some(session.profile.uuid),
                ..who
            };
            player = Some(self.player(same).await?);
        }
        let Prepared { game, graphics, .. } = &prepared;
        game.game.assets.place(&game_folder).await?;
        let absent = self.give_content(&instance, game).await?;
        self.prepare_round(&instance).await?;
        let run_folder = instances.run_folder(id)?;
        let recording = play.record.then(|| {
            let name = Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
            Recording::prepare(&graphics.java, &run_folder, &name)
        });
        let recording = recording.transpose()?;
        let command = GameCommand::new(&Start {
            shared: &self.inner.shared,
            game: &game.game,
            java: &graphics.java,
            env: &graphics.env,
            options: &options,
            player: match &player {
                Some(Player::Online(session)) => command::Player::Online(session),
                Some(Player::Offline(profile)) => command::Player::Offline(profile),
                None => command::Player::Demo,
            },
            instance: Named {
                name: &instance.name,
                id,
                folder: &instances.folder(id)?,
            },
            game_folder: &game_folder,
            recording: recording.as_ref(),
        })?;

        let output = Arc::new(Output::create(&run_folder)?);
        lock(&self.inner.outputs).insert(id.clone(), output.clone());
        let (lines, following) = Lines::follow(self.clone(), id.clone(), output);
        for warning in warnings(&info, &options, &prepared) {
            lines.note(LogLevel::Warning, warning).await;
        }
        for (level, text) in std::mem::take(&mut backed_up.notes) {
            lines.note(level, text).await;
        }
        for file in absent.kept_out {
            let text = format!("The game has another {file} than its modpack, and that one stays");
            lines.note(LogLevel::Warning, text).await;
        }
        for file in absent.missing {
            let text = format!("The game couldn't get {file} of its modpack");
            lines.note(LogLevel::Warning, text).await;
        }
        let leftovers = java::leftovers();
        if !leftovers.is_empty() {
            let text = format!(
                "The game doesn't get what this computer has set for Java: {}",
                leftovers.join(", ")
            );
            lines.note(LogLevel::Info, text).await;
        }
        let hooks = Hooks::new(&command, &options.env);
        let ended = hooks.run(&options.pre_launch, Vec::new(), &lines).await?;
        if ended != Some(0) {
            return Err(PlayError::PreLaunch(ended));
        }
        if !options.pre_launch.is_empty() {
            // It can be what updates the mods.
            backed_up = self
                .back_up_changed(slot, &instance, wanted, backed_up)
                .await;
            for (level, text) in std::mem::take(&mut backed_up.notes) {
                lines.note(level, text).await;
            }
        }

        log::info!("Starting {id:?}: {command:?}");
        // Before it runs, or a report it writes at once would be an older game's.
        let (started, since) = (Instant::now(), Utc::now());
        let child = spawn(&command)?;
        self.note_setup(id, backed_up, since);
        let game = RunningGame {
            started: since,
            player: match &player {
                Some(Player::Online(session)) => PlayingAs::Player {
                    name: session.profile.name.clone(),
                },
                Some(Player::Offline(profile)) => PlayingAs::Offline {
                    name: profile.name.clone(),
                },
                None => PlayingAs::Demo,
            },
            minecraft_version: instance.minecraft_version.clone(),
            loader: game.loader.as_ref().map(|loader| RunningLoader {
                kind: loader.kind,
                version: loader.version.clone(),
                is_fallback: loader.is_fallback,
            }),
            java: graphics.java.major,
        };
        // From here on there is a game, whatever else fails.
        let process = child.id().and_then(Process::of);
        let record = Record {
            process: process.unwrap_or_default(),
            game,
        };
        if let Err(error) = record.write(&run_folder) {
            log::warn!("Another Quadrant won't know that {id:?} runs: {error:#}");
        }
        if let Err(error) = self.edit(id, |instance| instance.played(record.game.started, 0)) {
            log::warn!("Couldn't note that {id:?} was played: {error:#}");
        }
        Ok(Running {
            child,
            record,
            started,
            command: Arc::new(command),
            options,
            hooks,
            recording,
            lines,
            following,
        })
    }

    async fn player(&self, who: PlayAs) -> Result<Player> {
        let player = self.inner.minecraft.player(who).await;
        player.map_err(|nobody| match nobody.error {
            MinecraftError::Failed(error) => PlayError::Failed(error),
            _ => PlayError::Account(nobody),
        })
    }

    /// Installs or finds everything the instance needs.
    async fn prepare(
        &self,
        slot: &Slot,
        instance: &Instance,
        options: &StartOptions,
        check: Check,
    ) -> Result<Prepared> {
        let shared = &self.inner.shared;
        let installing = self.lock_shared_files().await?;
        let report = |progress: InstallProgress| {
            *lock(&slot.job.state) = InstanceState::Installing {
                progress: Some(progress),
            };
            self.tell(&slot.id, InstanceChange::Installing(progress));
        };
        let (minecraft, loader) = (&instance.minecraft_version, instance.loader.as_ref());
        let vendor = options.java.vendor();
        let game = loaders::install(shared, minecraft, loader, vendor, check, &report).await?;
        let java = install_java(
            shared,
            &options.java,
            &game.game.version.java,
            &game.game.platform,
            check,
            &report,
        )
        .await?;
        let platform = &game.game.platform;
        let graphics =
            graphics::prepare(shared, options.graphics, &java, platform, check, &report).await?;
        Ok(Prepared {
            game,
            graphics,
            _installing: installing,
        })
    }

    /// Gives the game the resource packs and shaders of its modpack, and switches
    /// on the new ones, and its server. Returns those it still doesn't have, and starts all the
    /// same.
    async fn give_content(
        &self,
        instance: &Instance,
        game: &InstalledGame,
    ) -> quadrant_core::Result<AbsentContent> {
        let game_dir = self.game_dir(instance.id())?;
        let mc_folder = self.inner.config.minecraft_folder()?;
        let minecraft = instance.minecraft_version.clone();
        let client_jar = game.game.client_jar.clone();
        let loader = game.loader.as_ref().map(|loader| loader.kind);
        let (launcher, id) = (self.clone(), instance.id().to_string());
        // Half of one modpack and half of another shouldn't start. Another instance
        // can have it open.
        if let Some(modpack) = game_dir.applied_pack(&mc_folder)
            && self.require_stopped(&modpack).is_ok()
        {
            let pack = PackDir::open(&mc_folder, &modpack)?;
            tokio::task::spawn_blocking(move || finish(&pack)).await??;
        }
        let give = tokio::task::spawn_blocking(move || {
            launcher.give_server(&id);
            let version = GameVersion {
                minecraft: &minecraft,
                client_jar: &client_jar,
                loader,
            };
            if let Err(error) = game_dir.refresh_content(&mc_folder) {
                log::warn!("The game doesn't have all of its modpack: {error:#}");
            }
            if let Err(error) = game_dir.choose_new_content(&mc_folder, version) {
                log::warn!("What is new of the modpack isn't switched on: {error:#}");
            }
            game_dir.absent_content(&mc_folder)
        });
        Ok(give.await?.unwrap_or_else(|error| {
            log::warn!("Can't tell what the game has of its modpack: {error:#}");
            AbsentContent::default()
        }))
    }

    fn shared_lock(&self) -> std::io::Result<File> {
        std::fs::create_dir_all(self.shared().root())?;
        File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.shared().root().join(".lock"))
    }

    /// Any number of installs go on at the same time, but not while
    /// [`Self::tidy`] deletes something.
    async fn lock_shared_files(&self) -> Result<File> {
        let file = self.shared_lock().map_err(anyhow::Error::from)?;
        loop {
            match file.try_lock_shared() {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(TryLockError::Error(error)) => return Err(anyhow::Error::from(error).into()),
            }
        }
    }

    /// Deletes the loaders and Javas that updates have replaced, unless
    /// something is being installed or a game runs that could need them. The
    /// next game that ends gets another chance.
    pub(super) fn tidy(&self) -> quadrant_core::Result<()> {
        let file = self.shared_lock()?;
        if file.try_lock().is_err() {
            return Ok(());
        }
        let list = self.inner.instances.list()?;
        // What an unreadable instance wants isn't known.
        if !list.unreadable.is_empty() || gate::any(&self.inner.instances, &list, gate::has_a_game)?
        {
            return Ok(());
        }
        let instances = list.instances.iter().chain(&list.stand_ins);
        let used: Vec<_> = instances
            .filter_map(|instance| {
                let loader = instance.loader.as_ref()?;
                Some((instance.minecraft_version.as_str(), loader))
            })
            .collect();
        let shared = self.shared();
        let loaders = loaders::delete_replaced(shared, &used);
        let chosen = list.instances.iter().chain(&list.stand_ins);
        let mut chosen: Vec<_> = chosen
            .filter_map(|instance| instance.options.java.clone())
            .collect();
        chosen.push(self.inner.config.get(&LAUNCHER_JAVA)?);
        let javas = java::delete_replaced(shared, &chosen, &[]);
        // After the Javas, whose copies go with them.
        let mesa = graphics::delete_replaced(shared);
        shared.delete_unfinished();
        if loaders + javas + mesa > 0 {
            log::info!(
                "Deleted what updates replaced: {loaders} loaders, {javas} Javas, {mesa} of Mesa"
            );
        }
        Ok(())
    }
}

/// What the user should find in the log when the game doesn't work.
fn warnings(info: &InstanceInfo, options: &StartOptions, prepared: &Prepared) -> Vec<String> {
    let Prepared { game, graphics, .. } = prepared;
    let version = &game.game.version;
    let mut warnings = Vec::new();
    if let (Some(modpack), Some(made_for)) = (&info.modpack, &info.made_for) {
        warnings.push(format!("The modpack {modpack} is made for {made_for}"));
    }
    if let Some(loader) = game.loader.as_ref().filter(|loader| loader.is_fallback) {
        warnings.push(format!(
            "The newest loader couldn't be fetched, so this is the installed {}",
            loader.version
        ));
    }
    warnings.extend(wrong_java::warning(
        &version.minecraft,
        &version.java,
        &options.java,
        graphics.java.major,
    ));
    if options.graphics == GraphicsChoice::Zink
        && let Some(problem) = graphics::zink_problem(&game.game.platform)
    {
        warnings.push(format!("Zink may not work here: {problem:?}"));
    }
    if let Some(quick_play) = &options.quick_play
        && !command::supports_quick_play(version, &game.game.platform, quick_play)
    {
        warnings.push(format!(
            "Minecraft {} can't open a world or server by itself",
            version.minecraft
        ));
    }
    warnings
}

fn spawn(command: &GameCommand) -> quadrant_core::Result<Child> {
    let mut process = Command::new(&command.program);
    on_its_own(&mut process);
    outlives_its_reader(&mut process);
    java::forget_leftovers(process.as_std_mut());
    process
        .args(&command.arguments)
        .envs(
            command
                .env
                .iter()
                .map(|variable| (&variable.name, &variable.value)),
        )
        .current_dir(&command.folder)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("{} can't be run", command.program.display()))
}
