//! What is backed up before a game starts.

use chrono::TimeDelta;
use quadrant_core::{
    events::NotBackedUp,
    models::{LogLevel, Step},
};

use super::{files::level_played, *};

impl Games {
    fn game(&self) -> PathBuf {
        self.launcher.game_folder("a").unwrap()
    }

    /// Writes the world `folder` as Minecraft leaves it.
    fn plays_world(&self, folder: &str, played: DateTime<Utc>) {
        let world = self.game().join("saves").join(folder);
        fs::create_dir_all(world.join("region")).unwrap();
        fs::write(world.join("region/r.0.0.mca"), "chunks").unwrap();
        fs::write(world.join("level.dat"), level_played("1.21.1", played)).unwrap();
    }

    fn last_game(&self) -> DateTime<Utc> {
        let instance = self.launcher.inner.instances.get("a").unwrap();
        instance.last_played.unwrap()
    }

    fn has_mod(&self, name: &str) {
        let mods = self.game().join("mods");
        fs::create_dir_all(&mods).unwrap();
        fs::write(mods.join(name), "jar").unwrap();
    }

    fn follows_backups(&self, own: Option<bool>) {
        let edit = |instance: &mut Instance| instance.options.back_up_worlds = own;
        self.launcher.edit("a", edit).unwrap();
    }

    async fn plays_demo(&mut self) {
        self.demo().await.unwrap();
        self.end().await;
        self.launcher.over("a").await;
    }

    /// The worlds of the automatic backups, the newest first.
    async fn backed_up(&self) -> Vec<String> {
        let backups = self.launcher.world_backups("a", None).await.unwrap();
        assert!(backups.iter().all(|backup| backup.is_automatic));
        backups.into_iter().map(|backup| backup.world).collect()
    }

    fn not_backed_up(&mut self) -> Vec<NotBackedUp> {
        let events = std::iter::from_fn(|| self.events.try_recv().ok());
        let told = events.filter_map(|event| match event {
            HostEvent::Instance(event) => match event.change {
                InstanceChange::NotBackedUp(failed) => Some(failed),
                _ => None,
            },
            _ => None,
        });
        told.collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_world_is_backed_up_before_other_mods_open_it() {
    let mut games = Games::new();
    games.has_mod("one.jar");
    games.plays_demo().await;
    games.plays_world("Home", games.last_game());
    games.plays_world("Away", games.last_game());
    games.plays_demo().await;
    assert!(games.backed_up().await.is_empty(), "nothing changed");

    games.has_mod("two.jar");
    games.plays_demo().await;
    let mut both = games.backed_up().await;
    both.sort();
    assert_eq!(both, ["Away", "Home"]);
    let text = printed(&games.launcher);
    assert!(text.contains("The world Home was last played"), "{text}");

    // Only one of them was played meanwhile, and the other one is as it was.
    games.plays_world("Home", games.last_game());
    games.has_mod("three.jar");
    games.plays_demo().await;
    let backups = games.backed_up().await;
    assert_eq!(backups.len(), 3, "{backups:?}");
    assert_eq!(backups[0], "Home");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_world_from_elsewhere_is_backed_up_too() {
    let mut games = Games::new();
    games.has_mod("one.jar");
    games.plays_demo().await;
    games.plays_world("Home", games.last_game());
    tokio::time::sleep(Duration::from_millis(5)).await;
    games.plays_world("Elsewhere", Utc::now());
    games.plays_demo().await;
    assert_eq!(games.backed_up().await, ["Elsewhere"]);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn mods_that_the_command_before_the_game_changes_count() {
    let mut games = Games::new();
    games.has_mod("one.jar");
    games.plays_demo().await;
    games.plays_world("Home", games.last_game());
    let add = |instance: &mut Instance| {
        instance.options.pre_launch = Some("sh -c 'echo jar >mods/two.jar'".to_string());
    };
    games.launcher.edit("a", add).unwrap();
    games.plays_demo().await;
    assert_eq!(games.backed_up().await, ["Home"]);
    assert!(printed(&games.launcher).contains("The world Home was last played"));

    games.plays_world("Home", games.last_game());
    games.plays_demo().await;
    assert_eq!(games.backed_up().await.len(), 1, "nothing changed");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_instance_or_one_start_can_go_without_backups() {
    let mut games = Games::new();
    games.plays_world("Home", Utc::now() - TimeDelta::days(1));
    games.has_mod("one.jar");
    let without = PlayOptions {
        skip_backups: true,
        ..demo()
    };
    games.launcher.play("a", without).await.unwrap();
    games.end().await;
    games.launcher.over("a").await;
    assert!(games.backed_up().await.is_empty());

    games.follows_backups(Some(false));
    games.has_mod("two.jar");
    games.plays_demo().await;
    assert!(games.backed_up().await.is_empty());

    let setting = &quadrant_core::settings::LAUNCHER_BACK_UP_WORLDS;
    games.folders.set(setting, false);
    games.follows_backups(None);
    games.plays_demo().await;
    assert!(games.backed_up().await.is_empty());
    games.folders.set(setting, true);
    games.plays_demo().await;
    assert_eq!(games.backed_up().await, ["Home"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_that_fails_is_told_and_the_game_starts() {
    let mut games = Games::new();
    games.plays_world("Home", Utc::now() - TimeDelta::days(1));
    games.has_mod("one.jar");
    // Where the backups go there is a file.
    fs::create_dir_all(games.game().join("backups")).unwrap();
    fs::write(games.game().join("backups/automatic"), "").unwrap();
    games.demo().await.unwrap();
    let failed = NotBackedUp {
        worlds: vec!["Home".to_string()],
        no_room: false,
    };
    assert_eq!(games.not_backed_up(), [failed]);
    games.launcher.over("a").await;
    let warned = games.launcher.log("a").unwrap().into_iter();
    let mut warned = warned.filter(|line| line.level == Some(LogLevel::Warning));
    assert!(warned.any(|line| line.text.contains("couldn't be backed up")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_pass_that_fails_is_told_and_the_game_can_start() {
    let mut games = Games::new();
    games.plays_world("Home", Utc::now() - TimeDelta::days(1));
    games.has_mod("one.jar");
    let slot = games.launcher.claim("a").await.unwrap();
    let instance = games.launcher.inner.instances.get("a").unwrap();
    let folder = games.launcher.inner.instances.folder("a").unwrap();
    fs::remove_file(folder.join("instance.json")).unwrap();

    let backed = games
        .launcher
        .back_up_changed(&slot, &instance, true, Default::default())
        .await;

    assert!(
        backed
            .notes
            .iter()
            .any(|(_, text)| text.contains("couldn't be backed up"))
    );
    assert_eq!(
        games.not_backed_up(),
        [NotBackedUp {
            worlds: Vec::new(),
            no_room: false,
        }]
    );
    fs::write(folder.join("instance.json"), "{}").unwrap();
}

/// A world that takes long enough to do something meanwhile.
fn big_world(games: &Games) {
    games.plays_world("Home", Utc::now() - TimeDelta::days(1));
    games.has_mod("one.jar");
    let region = fs::File::create(games.game().join("saves/Home/region/r.1.0.mca")).unwrap();
    region.set_len(4 << 30).unwrap();
}

async fn until_backing_up(launcher: &Launcher) {
    loop {
        if let InstanceState::Installing {
            progress: Some(progress),
        } = launcher.state("a").unwrap()
            && progress.step == Step::Backup
        {
            assert!(progress.transfer.bytes > 4 << 30);
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_backups_are_skipped_while_they_run() {
    let mut games = Games::new();
    big_world(&games);
    let launcher = games.launcher.clone();
    let (game, ()) = tokio::join!(launcher.play("a", demo()), async {
        until_backing_up(&launcher).await;
        launcher.skip_backups("a");
    });
    game.unwrap();
    games.end().await;
    assert!(games.backed_up().await.is_empty());
    let left = fs::read_dir(games.game().join("backups/automatic")).unwrap();
    assert_eq!(left.count(), 0);
    assert!(games.not_backed_up().is_empty());
    assert!(printed(&games.launcher).contains("that was skipped"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_is_stopped_while_it_backs_up() {
    let games = Games::new();
    big_world(&games);
    let launcher = games.launcher.clone();
    let (game, ()) = tokio::join!(launcher.play("a", demo()), async {
        until_backing_up(&launcher).await;
        launcher.stop("a", Stop::Politely).await.unwrap();
    });
    assert!(matches!(game, Err(PlayError::Cancelled)));
    assert_eq!(games.state(), InstanceState::Idle);
    assert!(games.backed_up().await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_world_comes_back_from_its_backup() {
    let mut games = Games::new();
    games.plays_world("Home", Utc::now() - TimeDelta::days(1));
    games.has_mod("one.jar");
    games.plays_demo().await;
    let region = games.game().join("saves/Home/region/r.0.0.mca");
    fs::write(&region, "ruined").unwrap();
    let launcher = &games.launcher;
    let backup = launcher.world_backups("a", Some("Home")).await.unwrap();
    let backup = &backup[0].file;

    let beside = launcher.restore_world_as_new("a", backup, Some("Before"));
    assert_eq!(beside.await.unwrap(), "Before");
    let back = launcher.restore_world("a", backup).await.unwrap();
    assert_eq!(fs::read_to_string(&region).unwrap(), "chunks");
    assert!(back.replaced.is_some());
    assert_eq!(launcher.worlds("a").unwrap(), ["Before", "Home"]);
    let _game = launcher.claim("a").await.unwrap();
    for refused in [
        code(launcher.restore_world("a", backup).await),
        code(launcher.restore_world_as_new("a", backup, None).await),
    ] {
        assert_eq!(refused, "errorInstanceRunning");
    }
}
