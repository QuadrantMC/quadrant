//! Installs real mod loaders from their real servers, next to the files that
//! `launcher_install` leaves, and puts their games' command lines together. Run
//! it by hand:
//!
//! `cargo test -p quadrant-core --features launcher --test launcher_loaders -- --ignored --nocapture --test-threads 1`
//!
//! `scripts/start-games-linux.sh` really starts the games.
#![cfg(feature = "launcher")]

use std::{
    io::{BufRead as _, BufReader, Read, Write as _},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::{Duration, Instant},
};

use quadrant_core::{
    Result,
    launcher::{
        command::{GameCommand, Named, Player, Start},
        files::Check,
        install::{Installed, install_java, install_version},
        instance::{InstanceLoader, LoaderVersion},
        loaders::{self, InstalledGame},
        log_config::LogReader,
        manifest::{RECENT, VersionList},
        options::{InstanceOptions, StartOptions},
        shared::Shared,
        version::Version,
    },
    models::{
        InstallProgress,
        ModLoader::{self, *},
    },
};

fn data_dir() -> PathBuf {
    let cache = dirs::cache_dir().expect("a cache folder");
    cache.join("quadrant-launcher").join("install-test")
}

async fn install(minecraft: &str, kind: ModLoader, version: LoaderVersion) -> InstalledGame {
    let shared = Shared::new(&data_dir());
    let started = Instant::now();
    let steps = Mutex::new(Vec::<InstallProgress>::new());
    let report = |progress: InstallProgress| {
        let mut steps = steps.lock().unwrap();
        match steps.last_mut().filter(|last| last.step == progress.step) {
            Some(last) => *last = progress,
            None => steps.push(progress),
        }
    };
    let wanted = InstanceLoader { kind, version };
    let wanted = Some(&wanted);
    let installed = loaders::install(&shared, minecraft, wanted, None, Check::Quick, &report)
        .await
        .unwrap_or_else(|error| panic!("{kind:?} for {minecraft}: {error:?}"));
    let loader = installed.loader.as_ref().unwrap();
    println!(
        "{} in {:?}: {loader:?}",
        installed.game.version.id,
        started.elapsed()
    );
    for progress in steps.into_inner().unwrap() {
        println!("  {progress:?}");
    }
    installed
}

/// Installs it twice, the second time by its exact version and out of what is
/// there, and puts its command together.
async fn check(minecraft: &str, kind: ModLoader, version: LoaderVersion) {
    let InstalledGame { game, loader } = install(minecraft, kind, version).await;
    let loader = loader.unwrap();
    assert!(!loader.is_fallback);
    let version = loader.version;
    let started = Instant::now();
    let again = install(minecraft, kind, LoaderVersion::Exact { version }).await;
    println!("  again in {:?}", started.elapsed());
    assert_eq!(again.game.version.id, game.version.id);

    for library in &game.libraries {
        assert!(library.job.path.is_file(), "{}", library.name);
    }
    let options = InstanceOptions::default()
        .resolve(&Default::default())
        .unwrap();
    match command(&game, &options, &data_dir().join("game")).await {
        Ok(command) => {
            let line = command.arguments.join(" ");
            assert!(!line.contains("${"), "{line}");
            println!(
                "  {} {}",
                command.program.display(),
                game.version.main_class
            );
        }
        // Old Forge refuses the demo, and Minecraft before 1.6 has none.
        Err(error) => {
            let main_class = &game.version.main_class;
            let is_old = main_class.contains("launchwrapper") || minecraft.starts_with('b');
            assert!(is_old, "{error:#}");
        }
    }
}

/// The command for the demo of `game`, with its Java installed.
async fn command(game: &Installed, options: &StartOptions, folder: &Path) -> Result<GameCommand> {
    let shared = Shared::new(&data_dir());
    let java = install_java(
        &shared,
        &options.java,
        &game.version.java,
        &game.platform,
        Check::Quick,
        &|_| {},
    )
    .await?;
    GameCommand::new(&Start {
        shared: &shared,
        game,
        java: &java,
        env: &[],
        options,
        player: Player::Demo,
        instance: Named {
            name: "A",
            id: "a",
            folder,
        },
        game_folder: folder,
        recording: None,
    })
}

/// The newest Minecraft version that `kind` has.
async fn newest(kind: ModLoader) -> String {
    let shared = Shared::new(&data_dir());
    let list = VersionList::load(&shared, RECENT).await.unwrap();
    for version in &list.versions {
        let listed = loaders::versions(&shared, kind, &version.id, RECENT).await;
        if !listed.unwrap().is_empty() {
            return version.id.clone();
        }
    }
    panic!("{kind:?} has no version");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads the game"]
async fn the_newest_loaders_install() {
    for kind in [Fabric, Quilt, Forge, NeoForge] {
        check(&newest(kind).await, kind, LoaderVersion::Latest).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads the game"]
async fn older_loaders_install() {
    for (minecraft, kind) in [
        ("1.12.2", Forge),
        ("1.7.10", Forge),
        ("1.21.1", NeoForge),
        ("1.20.1", NeoForge),
        ("1.20.1", Forge),
        ("1.21.11", Forge),
        ("1.20.4", Forge),
        ("1.17.1", Forge),
        ("1.16.5", Forge),
        ("1.13.2", Forge),
        ("1.6.4", Forge),
        ("1.5.2", Forge),
        ("1.8.9", LegacyFabric),
        ("1.8.9", Ornithe),
        ("b1.7.3", Babric),
    ] {
        check(minecraft, kind, LoaderVersion::Recommended).await;
    }
    // The last one with an installer of the first kind.
    let version = "14.23.5.2847".to_string();
    check("1.12.2", Forge, LoaderVersion::Exact { version }).await;
}

/// Starts the demo of every `loader:version` in `QUADRANT_TEST_GAMES` until its
/// title screen should be there, and leaves its output and a picture in
/// `QUADRANT_TEST_OUTPUT`. Does nothing without them, so that no game appears on
/// the desktop of somebody who runs all of these tests.
/// Sets up the newest server of each kind of installer that Forge had, and one
/// of each other loader. Nothing starts them.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads the servers"]
async fn servers_are_set_up() {
    let shared = Shared::new(&data_dir());
    for (minecraft, kind) in [
        ("1.5.2", Forge),
        ("1.6.4", Forge),
        ("1.7.10", Forge),
        ("1.12.2", Forge),
        ("1.20.1", Forge),
        ("1.21.1", NeoForge),
        ("1.21.1", Fabric),
        ("1.21.1", Quilt),
    ] {
        let wanted = InstanceLoader {
            kind,
            version: LoaderVersion::Latest,
        };
        let pinned = loaders::pin(&shared, minecraft, &wanted).await.unwrap();
        let game = Version::load(&shared, minecraft).await.unwrap();
        let folder = data_dir().join(format!("servers/{minecraft}-{kind}"));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let start = loaders::put_server(&shared, &game, &pinned, &folder, &|_| {}).await;
        println!("{minecraft} {pinned:?}: {start:?}");
        start.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts the game"]
async fn games_start() {
    let (Ok(games), Ok(output)) = (
        std::env::var("QUADRANT_TEST_GAMES"),
        std::env::var("QUADRANT_TEST_OUTPUT"),
    ) else {
        return;
    };
    let mut failed = Vec::new();
    for game in games.split_whitespace() {
        if !starts(game, Path::new(&output)).await {
            failed.push(game);
        }
    }
    assert!(failed.is_empty(), "didn't start: {failed:?}");
}

async fn starts(name: &str, output: &Path) -> bool {
    let (loader, minecraft) = name.split_once(':').unwrap();
    let kind = loaders::OFFERED
        .into_iter()
        .find(|kind| kind.modrinth_slug() == Some(loader));
    let game = match kind {
        Some(kind) => {
            install(minecraft, kind, LoaderVersion::Recommended)
                .await
                .game
        }
        None => install_version(&Shared::new(&data_dir()), minecraft, Check::Quick, &|_| {})
            .await
            .unwrap(),
    };
    let folder = data_dir()
        .join("games")
        .join(format!("{loader}-{minecraft}"));
    std::fs::create_dir_all(&folder).unwrap();
    // Otherwise the first screen asks about the narrator.
    std::fs::write(
        folder.join("options.txt"),
        "onboardAccessibility:false\nmaxFps:10\n",
    )
    .unwrap();
    game.assets.place(&folder).await.unwrap();
    let mut options = InstanceOptions::default()
        .resolve(&Default::default())
        .unwrap();
    options.max_memory = Some(2048);
    let command = command(&game, &options, &folder).await.unwrap();
    let mut child = std::process::Command::new(&command.program)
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
        .unwrap();

    let (send, lines) = std::sync::mpsc::channel();
    let pipes: [Box<dyn Read + Send>; 2] = [
        Box::new(child.stdout.take().unwrap()),
        Box::new(child.stderr.take().unwrap()),
    ];
    for pipe in pipes {
        let send = send.clone();
        std::thread::spawn(move || {
            let mut reader = LogReader::default();
            for line in BufReader::new(pipe).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line);
                for line in reader.read(&line) {
                    let _ = send.send(line);
                }
            }
        });
    }
    drop(send);

    let file = output.join(format!("{loader}-{minecraft}"));
    let mut log = std::fs::File::create(file.with_added_extension("log")).unwrap();
    let started = Instant::now();
    // The sounds are among the last things that load.
    let mut until = started + Duration::from_secs(300);
    let mut has_sound = false;
    while let Ok(line) = lines.recv_timeout(until.saturating_duration_since(Instant::now())) {
        writeln!(log, "{:?} {}", line.level, line.text).unwrap();
        let is_sound = [
            "Sound engine started",
            "OpenAL initialized",
            "Starting up SoundSystem",
        ]
        .iter()
        .any(|sign| line.text.contains(sign));
        if is_sound && !has_sound {
            has_sound = true;
            println!("{name} has sound after {:?}", started.elapsed());
            until = Instant::now() + Duration::from_secs(30);
        }
    }
    let ended = child.try_wait().unwrap();
    println!("{name}: {ended:?}");
    let picture = std::process::Command::new("ffmpeg")
        .args(["-loglevel", "error", "-y", "-f", "x11grab"])
        .args(["-i", &std::env::var("DISPLAY").unwrap()])
        .args(["-frames:v", "1"])
        .arg(file.with_added_extension("png"))
        .status();
    println!("  picture: {picture:?}");
    let _ = child.kill();
    let _ = child.wait();
    has_sound && ended.is_none()
}
