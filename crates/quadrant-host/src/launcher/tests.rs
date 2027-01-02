//! Whole games, with a script for Java and a stand-in for Mojang.

mod backups;
mod discord;
mod files;
mod logs;
mod mod_search;

use std::{fs, os::unix::fs::PermissionsExt as _, time::Duration};

use httpmock::prelude::*;
use quadrant_core::{
    account::minecraft::{MinecraftError, Protection, skins::Skins},
    error::user_facing,
    events::{GameEnd, HostEvent, PlayingAs},
    give_up::GiveUp,
    launcher::{files::Check, instance::GameId, sources::Sources},
    models::{EnvVar, InstalledMod, JavaChoice, ModType, QuickPlay},
};
use serde_json::json;
use tokio::sync::broadcast;

use super::*;
use crate::features::FeaturesOf;
use crate::{
    QuadrantHost,
    launcher::slot::Slot,
    minecraft::{Minecraft, PlayAs},
    testing::{FakeMinecraft, Fixture, Folders, JEB, NOTCH, PACK, next_event, serve_version, uuid},
};

mod starts;

fn demo() -> PlayOptions {
    PlayOptions {
        demo: true,
        ..Default::default()
    }
}

/// Answers as a Java does when it is asked, and else plays the game, in the way
/// that `$PLAY` says.
const JAVA: &str = r#"#!/bin/sh
case "$*" in *-XshowSettings*) echo ' java.version = 21.0.5' >&2; exit 0;; esac
echo "arguments: $*"
echo "variables: $PLAY $QUADRANT_TEST_LEAK$JAVA_OPTIONS"
echo "trouble" >&2
mkdir -p logs; echo log >logs/latest.log
case "$PLAY" in
  crash) mkdir -p crash-reports; echo why >crash-reports/crash-1.txt; exit 255;;
  wait) trap 'echo saved; exit 0' TERM; echo ready; while [ -e "$0" ]; do sleep 0.05; done;;
  java-crash) echo "java_command: Main --accessToken secret --x token:secret:id" >hs_err_pid1.log; exit 134;;
  bad-mod) if [ -e mods/bad.jar ]; then
    mkdir -p crash-reports
    printf -- '---- Minecraft Crash Report ----\nDescription: Ticking\n\njava.lang.IllegalStateException: Bad at %s\n\tat a.Mod.tick(Mod.java:1)\n' $$ >crash-reports/crash-$$.txt
    exit 255
  fi;;
  no-reason) exit 1;;
  stubborn) trap '' TERM; echo ready; while [ -e "$0" ]; do sleep 0.05; done;;
esac
"#;

struct Games {
    /// None for [`Self::other`], which downloads nothing.
    _server: Option<MockServer>,
    folders: Folders,
    minecraft: Arc<Minecraft>,
    launcher: Launcher,
    events: broadcast::Receiver<HostEvent>,
}

impl Games {
    fn new() -> Self {
        Self::on(Folders::new())
    }

    fn on(folders: Folders) -> Self {
        let server = MockServer::start();
        serve_version(&server);

        let java = folders.path().join("java");
        fs::write(&java, JAVA).unwrap();
        fs::set_permissions(&java, fs::Permissions::from_mode(0o755)).unwrap();
        let minecraft = Arc::new(Minecraft::new(
            Arc::new(folders.account()),
            folders.secrets(),
            folders.config.clone(),
            Skins::new(folders.path()),
            "Quadrant tests".to_string(),
        ));
        let events = Events::new();
        let games = Self {
            events: events.subscribe(),
            launcher: launcher(&folders, &server.base_url(), events, minecraft.clone()),
            minecraft,
            _server: Some(server),
            folders,
        };
        games.launcher.create(games.instance("quick")).unwrap();
        games
    }

    /// One named `a` whose game does what `play` says.
    fn instance(&self, play: &str) -> NewInstance {
        NewInstance {
            name: "a".to_string(),
            minecraft_version: "1.21.1".to_string(),
            loader: None,
            options: InstanceOptions {
                java: Some(JavaChoice::Path {
                    path: self.folders.path().join("java").to_str().unwrap().into(),
                }),
                env: Some(vec![EnvVar {
                    name: "PLAY".to_string(),
                    value: play.to_string(),
                }]),
                ..Default::default()
            },
        }
    }

    fn does(&self, play: &str) {
        let options = self.instance(play).options;
        self.launcher
            .edit("a", |instance| instance.options = options)
            .unwrap();
    }

    /// Another process on the same folders.
    fn other(&self) -> Self {
        let events = Events::new();
        Self {
            events: events.subscribe(),
            launcher: launcher(
                &self.folders,
                "http://127.0.0.1:1",
                events,
                self.minecraft.clone(),
            ),
            minecraft: self.minecraft.clone(),
            _server: None,
            folders: Folders::new(),
        }
    }

    async fn demo(&self) -> Result<RunningGame, PlayError> {
        self.launcher.play("a", demo()).await
    }

    async fn until_printed(&self, text: &str) {
        while !printed(&self.launcher).contains(text) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn end(&mut self) -> GameEnd {
        let ended = |event: &HostEvent| matches!(event, HostEvent::Instance(event) if matches!(event.change, InstanceChange::Ended(_)));
        match next_event(&mut self.events, ended).await {
            HostEvent::Instance(InstanceEvent {
                change: InstanceChange::Ended(end),
                ..
            }) => end,
            _ => unreachable!(),
        }
    }

    /// What was told so far, without the lines.
    fn told(&mut self) -> Vec<&'static str> {
        let mut told: Vec<_> = std::iter::from_fn(|| self.events.try_recv().ok())
            .filter_map(|event| match event {
                HostEvent::Instance(event) => Some(match event.change {
                    InstanceChange::Installing(_) => "installing",
                    InstanceChange::NotInstalling => "not installing",
                    InstanceChange::Started(_) => "started",
                    InstanceChange::Printed(_) => "printed",
                    InstanceChange::Ended(_) => "ended",
                    InstanceChange::NotBackedUp(_) => "not backed up",
                }),
                _ => None,
            })
            .collect();
        told.dedup();
        told
    }

    fn state(&self) -> InstanceState {
        self.launcher.state("a").unwrap()
    }
}

fn launcher(folders: &Folders, base: &str, events: Events, minecraft: Arc<Minecraft>) -> Launcher {
    let shared = Shared::with_sources(&folders.path().join("data"), Sources::at(base));
    let features = ["launcher".to_string()];
    let features = Arc::new(Features::new(
        folders.config.clone(),
        events.clone(),
        &features,
    ));
    Launcher::new(
        Instances::new(&folders.path().join("data")),
        shared,
        folders.config.clone(),
        events,
        minecraft,
        features,
        Discord::new(None),
    )
}

fn printed(launcher: &Launcher) -> String {
    let lines = launcher.log("a").unwrap().into_iter();
    lines.map(|line| line.text + "\n").collect()
}

fn code<T>(result: Result<T, impl Into<anyhow::Error>>) -> String {
    match result {
        Ok(_) => "it worked".to_string(),
        Err(error) => user_facing(error.into()).to_string(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_game_is_installed_played_and_counted() {
    unsafe {
        std::env::set_var("QUADRANT_TEST_LEAK", "leaked");
        std::env::set_var("JAVA_OPTIONS", "leaked");
    }
    let mut games = Games::new();
    games
        .launcher
        .edit("a", |instance| {
            let options = &mut instance.options;
            options.pre_launch = Some(r#"sh -c "echo before $INST_ID $PLAY""#.to_string());
            options.post_exit = Some("sh -c 'echo after; exit 4'".to_string());
        })
        .unwrap();

    let game = games.demo().await.unwrap();
    assert_eq!((&game.player, game.java), (&PlayingAs::Demo, 21));
    let end = games.end().await;

    assert_eq!(
        (end.exit_code, end.stopped, end.is_crash()),
        (Some(0), false, false)
    );
    assert_eq!(games.state(), InstanceState::Idle);
    let info = games.launcher.get("a").unwrap();
    assert_eq!(info.instance.last_played, Some(game.started));
    let text = printed(&games.launcher);
    let order = [
        "before a quick",
        "arguments: ",
        "after",
        "ended with Some(4)",
    ];
    let places: Vec<_> = order.map(|part| text.find(part).expect(part)).into();
    assert!(places.is_sorted(), "{text}");
    assert!(
        text.contains("--demo") && text.contains("trouble"),
        "{text}"
    );
    assert!(!text.contains("leaked"), "{text}");
    let left_out = text.find("has set for Java: ").map(|at| &text[at..]);
    let left_out = left_out.and_then(|rest| rest.lines().next()).unwrap();
    assert!(left_out.contains("JAVA_OPTIONS"), "{text}");
    // Another process reads the same out of the file.
    assert_eq!(printed(&games.other().launcher), text);

    // The next one finds everything there, without a network.
    let mut offline = games.other();
    offline.demo().await.unwrap();
    assert_eq!(offline.end().await.exit_code, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_happens_is_told_in_order() {
    let mut games = Games::new();
    games.demo().await.unwrap();
    games.launcher.over("a").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let told = games.told();
    // A computer with variables for Java has a line about them first.
    let is_in_order = told.starts_with(&["installing"])
        && told.ends_with(&["started", "printed", "ended"])
        && told.len() <= 5;
    assert!(is_in_order, "{told:?}");
    games.launcher.install("a", Check::Full).await.unwrap();
    assert_eq!(games.told(), ["installing", "not installing"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_comes_with_its_report() {
    let mut games = Games::new();
    games.does("crash");
    games.demo().await.unwrap();
    let end = games.end().await;
    assert!(end.is_crash());
    assert_eq!(end.exit_code, Some(255));
    assert!(
        end.crash_report
            .unwrap()
            .ends_with("crash-reports/crash-1.txt")
    );

    // Java's own report has the command line.
    games.does("java-crash");
    tokio::time::sleep(Duration::from_millis(20)).await;
    games.demo().await.unwrap();
    let report = games.end().await.crash_report.unwrap();
    assert_eq!(
        fs::read_to_string(&report).unwrap(),
        "java_command: Main --accessToken ******** --x token:********:id\n"
    );

    // An older report isn't this game's.
    games.does("quick");
    tokio::time::sleep(Duration::from_millis(20)).await;
    games.demo().await.unwrap();
    assert_eq!(games.end().await.crash_report, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_command_before_the_game_keeps_it_from_starting() {
    let mut games = Games::new();
    let before = |line: &str| {
        let line = Some(line.to_string());
        games
            .launcher
            .edit("a", |instance| instance.options.pre_launch = line)
            .unwrap();
    };
    before("sh -c 'exit 3'");
    let failed = games.demo().await;
    assert!(
        matches!(failed, Err(PlayError::PreLaunch(Some(3)))),
        "{failed:?}"
    );
    before("no-such-program");
    let failed = games.demo().await.unwrap_err();
    assert!(failed.to_string().contains("no-such-program"), "{failed}");
    assert_eq!(games.state(), InstanceState::Idle);
    assert!(!games.told().contains(&"started"));
    assert!(!printed(&games.launcher).contains("arguments"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_modpack_is_left_alone_while_its_game_runs() {
    let mut games = Games::new();
    let applied = games.launcher.apply_modpack("a", PACK, false).await;
    applied.unwrap();
    games.launcher.require_stopped(PACK).unwrap();
    games.does("wait");
    games.demo().await.unwrap();
    games.until_printed("ready").await;
    let refused = games.launcher.require_stopped(PACK);
    assert_eq!(code(refused), "errorInstanceRunning");
    games.launcher.stop("a", Stop::Politely).await.unwrap();
    games.end().await;
    games.launcher.require_stopped(PACK).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_instance_does_one_thing_at_a_time_and_is_stopped() {
    let mut games = Games::new();
    games.does("wait");
    games.demo().await.unwrap();
    games.until_printed("ready").await;
    assert!(matches!(games.state(), InstanceState::Running { .. }));
    let busy = "errorInstanceRunning";
    for launcher in [&games.launcher, &games.other().launcher] {
        assert_eq!(code(launcher.play("a", demo()).await), busy);
        assert_eq!(code(launcher.erase("a").await), busy);
        assert_eq!(
            code(launcher.duplicate("a", "b".to_string(), true).await),
            busy
        );
        assert_eq!(code(launcher.apply_modpack("a", PACK, false).await), busy);
    }

    games.launcher.stop("a", Stop::Politely).await.unwrap();
    let end = games.end().await;
    assert!(end.stopped && !end.is_crash());
    assert!(printed(&games.launcher).contains("saved"));

    games.does("stubborn");
    games.demo().await.unwrap();
    games.until_printed("ready").await;
    let launcher = games.launcher.clone();
    let asked = tokio::spawn(async move { launcher.stop("a", Stop::Politely).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!asked.is_finished());
    games.launcher.stop("a", Stop::ByForce).await.unwrap();
    asked.await.unwrap().unwrap();
    assert_eq!(games.end().await.exit_code, None);

    games.launcher.erase("a").await.unwrap();
    assert_eq!(code(games.launcher.get("a")), "errorInstanceMissing");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_mods_of_a_modpack_that_is_played_stay_as_they_are() {
    let mut games = Games::new();
    games.folders.write_pack(&[] as &[InstalledMod]);
    let launcher = games.launcher.clone();
    launcher.apply_modpack("a", PACK, false).await.unwrap();
    launcher.require_stopped(PACK).unwrap();

    games.does("wait");
    games.demo().await.unwrap();
    games.until_printed("ready").await;
    assert_eq!(code(launcher.require_stopped(PACK)), "errorInstanceRunning");
    launcher.require_stopped("another").unwrap();
    let went = games.folders.host().go_back(PACK, 1).await;
    assert_eq!(code(went), "errorInstanceRunning");
    // Not even one that was cut short goes on.
    let history = games.folders.pack_file(".quadrantHistory");
    std::fs::create_dir(&history).unwrap();
    std::fs::write(history.join("goingBack.json"), "{").unwrap();
    let host = games.folders.host();
    host.tidy_histories().await.unwrap();
    let added = host
        .register_mod(crate::testing::named_mod("new"), PACK.into())
        .await;
    assert_eq!(code(added), "errorInstanceRunning");

    launcher.stop("a", Stop::Politely).await.unwrap();
    games.end().await;
    launcher.require_stopped(PACK).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_modpacks_resource_packs_are_there_and_on_before_its_game_starts() {
    let mut games = Games::new();
    let has = |names: &[&str]| games.folders.write_resource_packs(names);
    has(&["Look.zip"]);
    let launcher = games.launcher.clone();
    launcher.apply_modpack("a", PACK, false).await.unwrap();
    let game = launcher.game_folder("a").unwrap();
    let options = || fs::read_to_string(game.join("options.txt")).unwrap_or_default();
    let is_there = |name: &str| game.join("resourcepacks").join(name).is_file();
    assert!(is_there("Look.zip"));
    assert_eq!(options(), "");

    games.does("wait");
    games.demo().await.unwrap();
    games.until_printed("ready").await;
    assert_eq!(options(), "resourcePacks:[\"file/Look.zip\"]\n");

    // Nothing of a game that runs changes, whoever changed the modpack.
    fs::write(game.join("resourcepacks/Both.zip"), "the player's").unwrap();
    has(&["Look.zip", "New.zip", "Both.zip"]);
    let content = games.folders.content();
    content.refresh(PACK).await;
    assert!(!is_there("New.zip"));
    let deleted = games.folders.host().delete_modpack(PACK.to_string()).await;
    assert_eq!(code(deleted), "errorInstanceRunning");
    let host = games.folders.host();
    for (from, to) in [(PACK, "renamed"), ("renamed", PACK)] {
        let renamed = host.update_modpack(from.into(), Some(to.into()), None, None);
        renamed.await.unwrap();
        let runs = launcher.get("a").unwrap().modpack;
        assert_eq!(runs.as_deref(), Some(to));
        assert!(!is_there("New.zip"));
    }
    launcher.stop("a", Stop::Politely).await.unwrap();
    games.end().await;
    content.refresh(PACK).await;
    assert!(is_there("New.zip"));
    assert_eq!(options(), "resourcePacks:[\"file/Look.zip\"]\n");

    // The player turned the first one off.
    fs::write(game.join("options.txt"), "resourcePacks:[]\n").unwrap();
    games.does("quick");
    games.demo().await.unwrap();
    games.end().await;
    assert_eq!(options(), "resourcePacks:[\"file/New.zip\"]\n");
    let kept_out = "The game has another resourcepacks/Both.zip than its modpack";
    assert!(printed(&launcher).contains(kept_out));
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_a_game_from_another_process_is_no_crash() {
    let mut games = Games::new();
    games.does("wait");
    games.demo().await.unwrap();
    games.until_printed("ready").await;
    let other = games.other();
    other.launcher.stop("a", Stop::Politely).await.unwrap();
    let end = games.end().await;
    assert!(end.stopped && !end.is_crash(), "{end:?}");

    games.does("crash");
    games.demo().await.unwrap();
    assert!(games.end().await.is_crash());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_install_is_cancelled() {
    let mut games = Games::new();
    let folders = std::mem::replace(&mut games.folders, Folders::new());
    // A server that takes the request and never answers.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", silent.local_addr().unwrap());
    games.launcher = launcher(&folders, &base, Events::new(), games.minecraft.clone());
    let stop = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(matches!(games.state(), InstanceState::Installing { .. }));
        games.launcher.stop("a", Stop::Politely).await.unwrap();
        assert_eq!(games.state(), InstanceState::Idle);
    };
    let (played, ()) = tokio::join!(games.demo(), stop);
    assert!(matches!(played, Err(PlayError::Cancelled)), "{played:?}");
}

#[test]
fn a_wrapper_can_print_after_quadrant_closed() {
    let first = tokio::runtime::Runtime::new().unwrap();
    let games = first.block_on(async {
        let games = Games::new();
        let path = games.folders.path().join("wrapper");
        // The shell's own `echo`, which the signal would end.
        let script = "#!/bin/sh\n\"$@\" &\necho ready\n\
            for i in 1 2 3 4 5 6 7 8; do sleep 0.1; echo more; done 2>/dev/null\n\
            touch survived\n";
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        let wrapper = Some(path.to_str().unwrap().to_string());
        games
            .launcher
            .edit("a", |instance| instance.options.wrapper = wrapper)
            .unwrap();
        games.demo().await.unwrap();
        games.until_printed("ready").await;
        games
    });
    first.shutdown_background();
    let survived = games.launcher.game_folder("a").unwrap().join("survived");
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !survived.exists() {
        assert!(std::time::Instant::now() < until, "the wrapper was ended");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_game_outlives_quadrant_and_the_next_one_takes_over() {
    let runtime = || tokio::runtime::Runtime::new().unwrap();
    let first = runtime();
    let games = first.block_on(async {
        let games = Games::new();
        games.does("wait");
        games.demo().await.unwrap();
        games.until_printed("ready").await;
        games
    });
    // Everything that was going on in it stops, as when a process ends.
    first.shutdown_background();
    let log = games
        .launcher
        .game_folder("a")
        .unwrap()
        .join("logs/latest.log");

    runtime().block_on(async {
        // The pipes and the lock close a moment later.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut next = games.other();
        assert!(matches!(next.state(), InstanceState::Running { .. }));
        let later = std::time::SystemTime::now() + Duration::from_secs(600);
        fs::File::options()
            .append(true)
            .open(log)
            .unwrap()
            .set_modified(later)
            .unwrap();
        next.launcher.stop("a", Stop::Politely).await.unwrap();
        assert_eq!(next.state(), InstanceState::Idle);
        assert!(next.end().await.stopped);
        let played = next.launcher.get("a").unwrap().instance.seconds_played;
        let folder = next.launcher.inner.instances.folder("a").unwrap();
        let setups = fs::read_to_string(folder.join("setups.json")).unwrap();
        assert!(setups.contains("until"), "{setups}");
        assert!((590..=601).contains(&played), "{played}");
        // Counted once.
        next.launcher.list().unwrap();
        let again = next.launcher.get("a").unwrap().instance.seconds_played;
        assert_eq!(again, played);
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_game_itself_gets_the_access_token() {
    let fixture = Fixture::new();
    let fake = FakeMinecraft::on(&fixture.server);
    let folders = Folders::new();
    folders.sign_in();
    let mut games = Games::on(folders);
    let account = |played: Result<RunningGame, PlayError>| match played {
        Err(PlayError::Account(nobody)) => nobody.error.to_string(),
        other => panic!("{other:?}"),
    };
    let play = || games.launcher.play("a", PlayOptions::default());
    assert!(account(play().await).contains("no Minecraft account"));
    fake.cloud()
        .connect(Protection::Password, "envelope".to_string());
    assert!(play().await.is_err());

    fake.cloud()
        .connect(Protection::Server, "refresh".to_string());
    let token = format!("minecraft-{}", fake.cloud().tokens + 1);
    let game = play().await.unwrap();
    let name = "Notch".to_string();
    assert_eq!(game.player, PlayingAs::Player { name: name.clone() });
    let mut told = String::new();
    loop {
        let event = games.events.recv().await.unwrap();
        told += &format!("{event:?}");
        if told.contains("Ended") {
            break;
        }
    }
    assert!(told.contains("--accessToken ********"), "{told}");
    let run = fs::read_dir(games.launcher.inner.instances.run_folder("a").unwrap()).unwrap();
    let files = run.map(|file| fs::read_to_string(file.unwrap().path()).unwrap());
    let kept = files.collect::<String>() + &printed(&games.launcher) + &told;
    assert!(!kept.contains(&token), "{kept}");

    // Nor do those who get to read a shared log hear who played.
    let own = games.launcher.game_folder("a").unwrap().join("logs");
    let uuid = games.minecraft.known_players()[0].1;
    fs::write(
        own.join("old.log"),
        format!("{name} is {uuid}, or {}", uuid.simple()),
    )
    .unwrap();
    let preview = games.launcher.preview_share("a", "old.log", true).await;
    let preview = preview.unwrap();
    assert_eq!(preview.text(), "<player> is <player id>, or <player id>\n");

    // The session is only in memory, so after a restart it takes the network.
    fake.cloud().microsoft_down = true;
    let next = Games::on(std::mem::replace(&mut games.folders, Folders::new()));
    let game = next
        .launcher
        .play("a", PlayOptions::default())
        .await
        .unwrap();
    assert_eq!(game.player, PlayingAs::Offline { name });
    next.launcher.over("a").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_instance_is_played_by_the_account_it_names() {
    let fixture = Fixture::new();
    let fake = FakeMinecraft::on(&fixture.server);
    let folders = Folders::new();
    folders.sign_in();
    let mut games = Games::on(folders);
    let notch = fake.cloud().connect_another(NOTCH);
    let jeb = fake.cloud().connect_another(JEB);
    let instances = games.launcher.inner.instances.clone();
    let name = |player| {
        let named = instances.edit("a", |instance| instance.account = player);
        named.unwrap();
    };
    let mut play = async |player: PlayAs| {
        let options = PlayOptions {
            player,
            ..PlayOptions::default()
        };
        let game = games.launcher.play("a", options).await?;
        games.end().await;
        Ok::<_, PlayError>(game.player)
    };
    let online = |name: &str| PlayingAs::Player { name: name.into() };
    let once = |account| PlayAs {
        account: Some(uuid(account)),
        offline: false,
    };

    assert_eq!(play(PlayAs::default()).await.unwrap(), online("Notch"));
    name(Some(uuid(JEB)));
    assert_eq!(play(PlayAs::default()).await.unwrap(), online("jeb_"));
    assert_eq!(play(once(NOTCH)).await.unwrap(), online("Notch"));
    let offline = PlayAs {
        account: None,
        offline: true,
    };
    let expected = PlayingAs::Offline {
        name: "jeb_".to_string(),
    };
    assert_eq!(play(offline).await.unwrap(), expected);

    // Nobody else plays without being asked.
    fake.cloud().rows.retain(|row| row.id != jeb);
    let Err(PlayError::Account(nobody)) = play(PlayAs::default()).await else {
        panic!("somebody else played");
    };
    assert!(matches!(nobody.error, MinecraftError::AccountGone));
    assert_eq!(fake.row().id, notch);
    assert_eq!(play(once(NOTCH)).await.unwrap(), online("Notch"));
}

#[tokio::test]
async fn a_modpack_finds_its_instance_and_keeps_it() {
    let folders = Folders::new();
    folders.write_pack(&[] as &[InstalledMod]);
    let host = folders.host();
    let launcher = host.launcher();
    let instance = launcher.for_modpack(PACK).unwrap();
    assert_eq!(
        (instance.name.as_str(), instance.minecraft_version.as_str()),
        (PACK, "1.21.1")
    );
    assert_eq!(instance.loader, Some(newest(ModLoader::Fabric)));
    assert_eq!(launcher.for_modpack(PACK).unwrap().id(), instance.id());

    let game_folder = launcher.game_folder(instance.id()).unwrap();
    let dirs = folders.content().games_of(Some(PACK), None).unwrap();
    let dirs: Vec<_> = dirs.iter().map(|dir| dir.root().to_path_buf()).collect();
    assert_eq!(dirs, std::slice::from_ref(&game_folder));
    let locations = host.get_installed_content(true).unwrap();
    assert_eq!(locations[1].id, format!("instance:{}", instance.id()));
    let folder = host
        .content_folder(&locations[1].id, ModType::ResourcePack)
        .unwrap();
    assert_eq!(folder, game_folder.join("resourcepacks"));

    let applied = || launcher.get(instance.id()).unwrap().modpack;
    host.update_modpack(PACK.to_string(), Some("renamed".to_string()), None, None)
        .await
        .unwrap();
    assert_eq!(applied().as_deref(), Some("renamed"));
    // A name that is taken changes nothing.
    fs::create_dir_all(quadrant_core::models::modpack_path(
        &folders.mc_folder,
        "taken",
    ))
    .unwrap();
    host.update_modpack("renamed".to_string(), Some("taken".to_string()), None, None)
        .await
        .unwrap_err();
    assert_eq!(applied().as_deref(), Some("renamed"));

    host.delete_modpack("renamed".to_string()).await.unwrap();
    assert_eq!(applied(), None);
    let mods = game_folder.join("mods");
    assert!(mods.is_dir() && !mods.is_symlink());
}

#[tokio::test]
async fn a_bound_modpack_is_played_with_its_instance() {
    let folders = Folders::new();
    folders.write_pack(&[] as &[InstalledMod]);
    let host = folders.host();
    let launcher = host.launcher();
    let applied = launcher.for_modpack(PACK).unwrap();
    let bound = launcher.new_for_modpack(PACK).unwrap();
    assert_ne!(applied.id(), bound.id());
    launcher.detach_modpack(bound.id()).await.unwrap();
    launcher.bind_modpack(PACK, Some(bound.id())).unwrap();

    // Though the other one has it.
    assert_eq!(launcher.for_modpack(PACK).unwrap().id(), bound.id());
    let get = || launcher.get(bound.id()).unwrap();
    assert_eq!(get().modpack, None);
    launcher
        .place_modpack(bound.id(), PACK, false)
        .await
        .unwrap();
    assert_eq!(get().modpack.as_deref(), Some(PACK));

    host.update_modpack(PACK.to_string(), Some("renamed".to_string()), None, None)
        .await
        .unwrap();
    assert_eq!(launcher.for_modpack("renamed").unwrap().id(), bound.id());
    assert!(launcher.bind_modpack("gone", Some(bound.id())).is_err());
    host.delete_modpack("renamed".to_string()).await.unwrap();
    assert!(get().instance.bound_modpacks().is_empty());
}

#[tokio::test]
async fn a_modpack_doesnt_take_the_worlds_of_another() {
    let folders = Folders::new();
    folders.write_pack(&[] as &[InstalledMod]);
    let host = folders.host();
    let launcher = host.launcher();
    let other = quadrant_core::models::modpack_path(&folders.mc_folder, "Other");
    fs::create_dir_all(&other).unwrap();
    let id = launcher.for_modpack(PACK).unwrap().id().to_string();
    launcher.bind_modpack("Other", Some(&id)).unwrap();
    assert_ne!(launcher.for_modpack(PACK).unwrap().id(), id);
}

/// A file manager changed the case of its name, which only counts on Linux.
#[tokio::test]
async fn a_modpack_isnt_taken_for_another_by_its_old_case() {
    let folders = Folders::new();
    folders.write_pack(&[] as &[InstalledMod]);
    let host = folders.host();
    let launcher = host.launcher();
    let id = launcher.for_modpack(PACK).unwrap().id().to_string();
    launcher.bind_modpack(PACK, Some(&id)).unwrap();
    let path = |name| quadrant_core::models::modpack_path(&folders.mc_folder, name);
    fs::rename(path(PACK), path("between")).unwrap();
    fs::rename(path("between"), path("Pack")).unwrap();
    launcher.apply_modpack(&id, "Pack", false).await.unwrap();
    assert_eq!(launcher.for_modpack("Pack").unwrap().id(), id);
}

#[tokio::test]
async fn a_modpack_gets_no_second_worlds_while_its_own_cant_be_read() {
    let folders = Folders::new();
    folders.write_pack(&[] as &[InstalledMod]);
    let host = folders.host();
    let launcher = host.launcher();
    let id = launcher.for_modpack(PACK).unwrap().id().to_string();
    launcher.bind_modpack(PACK, Some(&id)).unwrap();
    launcher.detach_modpack(&id).await.unwrap();
    let file = launcher.game_folder(&id).unwrap();
    let file = file.parent().unwrap().join("instance.json");
    let kept = fs::read(&file).unwrap();
    fs::write(&file, "{").unwrap();
    let played = launcher.for_modpack(PACK);
    assert_eq!(code(played), "errorModpackWorldsUnknown");
    assert!(launcher.list().unwrap().instances.is_empty());

    fs::write(&file, kept).unwrap();
    assert_eq!(launcher.for_modpack(PACK).unwrap().id(), id);
}

#[tokio::test]
async fn a_modpack_gives_its_game_only_when_asked() {
    let folders = Folders::new();
    folders.write_pack(&[] as &[InstalledMod]);
    let host = folders.host();
    let launcher = host.launcher();
    launcher
        .create(NewInstance {
            name: "a".to_string(),
            minecraft_version: "1.20.1".to_string(),
            loader: Some(InstanceLoader {
                kind: ModLoader::Fabric,
                version: LoaderVersion::Exact {
                    version: "0.1".to_string(),
                },
            }),
            options: InstanceOptions::default(),
        })
        .unwrap();
    let get = || launcher.get("a").unwrap();
    launcher.apply_modpack("a", PACK, false).await.unwrap();
    assert_eq!(get().modpack.as_deref(), Some(PACK));
    assert_eq!(get().instance.minecraft_version, "1.20.1");
    launcher.apply_modpack("a", PACK, true).await.unwrap();
    assert_eq!(get().instance.minecraft_version, "1.21.1");
    assert_eq!(get().instance.loader, Some(newest(ModLoader::Fabric)));
    launcher.detach_modpack("a").await.unwrap();
    assert_eq!(get().modpack, None);
}

#[tokio::test]
async fn an_instance_tells_when_its_modpack_moved_on_or_is_gone() {
    let folders = Folders::new();
    folders.write_pack(&[] as &[InstalledMod]);
    let host = folders.host();
    let launcher = host.launcher();
    let id = launcher.for_modpack(PACK).unwrap().id().to_string();
    let get = || launcher.get(&id).unwrap();
    assert_eq!((get().made_for, get().stray_mods), (None, None));

    let game = (Some("1.20.1".to_string()), Some(ModLoader::Forge));
    host.update_modpack(PACK.to_string(), None, game.0, game.1)
        .await
        .unwrap();
    let made_for = get().made_for.unwrap();
    assert_eq!(made_for.to_string(), "Forge 1.20.1");
    // Its worlds are in there, so it isn't changed behind the user's back.
    assert_eq!(launcher.for_modpack(PACK).unwrap().id(), id);
    launcher.apply_modpack(&id, PACK, true).await.unwrap();
    assert_eq!(get().made_for, None);

    // Deleted in a file manager.
    let pack = quadrant_core::models::modpack_path(&folders.mc_folder, PACK);
    fs::remove_dir_all(&pack).unwrap();
    let info = get();
    let stray = info.stray_mods.unwrap();
    assert_eq!((info.modpack, stray.is_there), (None, false));
    assert_eq!(stray.target, pack);
    let played = launcher.play(&id, demo()).await;
    assert_eq!(code(played), "errorInstanceModpackMissing");
    launcher.detach_modpack(&id).await.unwrap();
    assert_eq!(get().stray_mods, None);
}

/// Another process on the same folders, as a release starts it.
fn release(games: &Games) -> Launcher {
    let events = games.launcher.inner.events.clone();
    let features = Features::new(games.folders.config.clone(), events.clone(), &[]);
    Launcher::new(
        games.launcher.inner.instances.clone(),
        games.launcher.shared().clone(),
        games.folders.config.clone(),
        events,
        games.minecraft.clone(),
        Arc::new(features),
        Discord::new(None),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_waits_for_the_game_that_runs() {
    let mut games = Games::new();
    games.does("wait");
    let hidden = release(&games);
    assert!(!hidden.is_shown());
    let granted = ["launcher".to_string()];
    hidden
        .inner
        .features
        .keep(FeaturesOf::ACCOUNT, None, 0, &granted, || true)
        .unwrap();
    games.launcher = release(&games);
    assert!(games.launcher.is_shown());
    games.demo().await.unwrap();
    games.until_printed("ready").await;

    games.launcher.inner.features.forget().unwrap();
    games.launcher.decide();
    assert!(games.launcher.is_shown());
    // The next Quadrant finds the game that this one started.
    let next = release(&games);
    assert!(next.is_shown());

    next.stop("a", Stop::Politely).await.unwrap();
    let hidden = |event: &HostEvent| *event == HostEvent::LauncherShown(LauncherAccess::Hidden);
    next_event(&mut games.events, hidden).await;
    next_event(&mut games.events, hidden).await;
    assert!(!games.launcher.is_shown() && !next.is_shown());

    let refused = games.demo().await.unwrap_err().into();
    assert_eq!(user_facing(refused).to_string(), "errorLauncherUnavailable");
    assert!(!games.launcher.is_shown());
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_it_off_waits_for_the_game_that_runs() {
    let mut games = Games::new();
    games.does("wait");
    games.demo().await.unwrap();
    games.until_printed("ready").await;
    let config = &games.folders.config;
    config
        .edit(|values| quadrant_core::settings::LAUNCHER.write(values, false))
        .unwrap();
    games.launcher.settings_changed();
    assert!(games.launcher.is_shown(), "the game can be stopped");

    games.launcher.stop("a", Stop::Politely).await.unwrap();
    let off = |event: &HostEvent| *event == HostEvent::LauncherShown(LauncherAccess::TurnedOff);
    next_event(&mut games.events, off).await;
    assert!(!games.launcher.is_shown());
}

/// Everybody has it, and nobody is signed in.
#[tokio::test(flavor = "multi_thread")]
async fn without_a_quadrant_id_nothing_starts_or_is_made() {
    let mut games = Games::new();
    games.does("wait");
    games.demo().await.unwrap();
    games.until_printed("ready").await;
    let all = ["launcher".to_string()];
    release(&games)
        .inner
        .features
        .keep(FeaturesOf::ALL, None, 0, &all, || true)
        .unwrap();
    let launcher = release(&games);
    assert_eq!(launcher.access(), LauncherAccess::NeedsQuadrantId);

    let needs_one = |refused: anyhow::Error| {
        assert_eq!(user_facing(refused).to_string(), "errorQuadrantIdNeeded");
    };
    for options in [demo(), PlayOptions::default()] {
        needs_one(launcher.play("a", options).await.unwrap_err().into());
    }
    let installed = launcher.install("a", Check::Full).await;
    needs_one(installed.unwrap_err().into());
    needs_one(launcher.create(games.instance("quick")).unwrap_err());
    needs_one(launcher.duplicate("a", "b".into(), true).await.unwrap_err());
    let nowhere = PathBuf::from("nowhere");
    let give_up = GiveUp::default();
    let refused = launcher.import_games(vec![GameId::Prism("a".into())], give_up.clone());
    needs_one(refused.await.unwrap_err());
    let refused = launcher.import_prism_archive(nowhere.clone(), give_up.clone());
    needs_one(refused.await.unwrap_err());
    let refused = launcher.import_prism_folder(nowhere, give_up);
    needs_one(refused.await.unwrap_err());

    // What is there can still be seen, stopped, changed and deleted.
    assert_eq!(launcher.list().unwrap().instances.len(), 1);
    assert!(!launcher.log("a").unwrap().is_empty());
    launcher.stop("a", Stop::Politely).await.unwrap();
    games.end().await;
    assert_eq!(launcher.access(), LauncherAccess::NeedsQuadrantId);
    assert!(launcher.worlds("a").unwrap().is_empty());
    launcher
        .edit("a", |instance| instance.name = "Isles".into())
        .unwrap();
    launcher.erase("a").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn hidden_or_turned_off_nothing_starts_or_is_made() {
    let games = Games::new();
    let hidden = release(&games);
    assert!(!hidden.is_shown());
    let unavailable = |refused: anyhow::Error| {
        assert_eq!(user_facing(refused).to_string(), "errorLauncherUnavailable");
    };
    unavailable(hidden.play("a", demo()).await.unwrap_err().into());
    unavailable(hidden.create(games.instance("quick")).unwrap_err());
    let give_up = GiveUp::default();
    unavailable(
        hidden
            .import_games(vec![GameId::Prism("a".into())], give_up)
            .await
            .unwrap_err(),
    );

    games.folders.set(&quadrant_core::settings::LAUNCHER, false);
    games.launcher.decide();
    assert_eq!(games.launcher.access(), LauncherAccess::TurnedOff);
    unavailable(games.launcher.play("a", demo()).await.unwrap_err().into());
}

/// From the button on, before there is a game or a download to see.
#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_waits_for_what_another_process_installs() {
    let mut games = Games::new();
    games.does("wait");
    let prepares = "sh -c 'until [ -e go ]; do sleep 0.05; done'";
    games
        .launcher
        .edit("a", |instance| {
            instance.options.pre_launch = Some(prepares.to_string());
        })
        .unwrap();
    let other = release(&games);
    assert!(!other.is_shown());
    let starts = tokio::spawn({
        let launcher = games.launcher.clone();
        async move {
            launcher
                .play(
                    "a",
                    PlayOptions {
                        demo: true,
                        ..PlayOptions::default()
                    },
                )
                .await
        }
    });
    let installing = |event: &HostEvent| matches!(event, HostEvent::Instance(event) if matches!(event.change, InstanceChange::Installing(_)));
    next_event(&mut games.events, installing).await;
    let is_shown = || {
        other.decide();
        other.is_shown()
    };
    assert!(is_shown());
    let go = games.launcher.game_folder("a").unwrap().join("go");
    fs::write(go, "").unwrap();
    // Not for a moment between the install and its game.
    while !starts.is_finished() {
        assert!(is_shown());
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    starts.await.unwrap().unwrap();
    assert!(is_shown());
    games.launcher.stop("a", Stop::ByForce).await.unwrap();
    assert!(!is_shown());

    // Changing an instance is neither.
    let _changes = games.launcher.claim("a").await.unwrap();
    assert!(!is_shown());
}

/// Nobody asks for the account then, and no background work looks around.
#[tokio::test(flavor = "multi_thread")]
async fn signed_out_it_goes_when_the_other_process_is_done() {
    let fixture = Fixture::new();
    fixture.serve_account("access", &["launcher"]);
    let terminal = fixture.folders.host();
    let instance = terminal.launcher().for_modpack(PACK).unwrap();
    let installs = async || {
        let mut slot = terminal.launcher().claim(instance.id()).await.unwrap();
        slot.begin_install().unwrap();
        slot
    };
    let is_hidden_after = async |app: &QuadrantHost, install: Slot| {
        let mut events = app.subscribe_events();
        app.stop_background_workers().await.unwrap();
        assert!(app.shows_launcher());
        drop(install);
        let hidden = |event: &HostEvent| *event == HostEvent::LauncherShown(LauncherAccess::Hidden);
        next_event(&mut events, hidden).await;
        assert!(!app.shows_launcher());
    };

    let app = fixture.folders.host_with(&[]);
    app.get_account_info().await.unwrap();
    app.start_background_workers().await.unwrap();
    let install = installs().await;
    app.clear_account_token().await.unwrap();
    is_hidden_after(&app, install).await;

    // The app makes its host before its runtime.
    let install = installs().await;
    let app = std::thread::scope(|scope| {
        let starts = scope.spawn(|| fixture.folders.host_with(&[]));
        starts.join().unwrap()
    });
    app.get_account_info().await.unwrap_err();
    is_hidden_after(&app, install).await;
}
