//! Installs real mod loaders from their real servers, next to the files that
//! `launcher_install` leaves, and starts their games' command line. Run it by
//! hand:
//!
//! `cargo test -p quadrant-core --features launcher --test launcher_loaders -- --ignored --nocapture --test-threads 1`
#![cfg(feature = "launcher")]

use std::{path::PathBuf, sync::Mutex, time::Instant};

use quadrant_core::{
    launcher::{
        command::{GameCommand, Player, Start},
        files::Check,
        install::{InstallProgress, install_java},
        instance::{InstanceLoader, LoaderVersion},
        loaders::{self, InstalledGame},
        manifest::{RECENT, VersionList},
        options::InstanceOptions,
        shared::Shared,
    },
    models::{
        JavaChoice,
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
    let installed = loaders::install(&shared, minecraft, Some(&wanted), Check::Quick, &report)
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
    assert!(!loader.is_fallback);
    installed
}

/// Installs it twice, the second time by its exact version and out of what is
/// there, and puts its command together.
async fn check(minecraft: &str, kind: ModLoader, version: LoaderVersion) {
    let InstalledGame { game, loader } = install(minecraft, kind, version).await;
    let version = loader.unwrap().version;
    let started = Instant::now();
    let again = install(minecraft, kind, LoaderVersion::Exact { version }).await;
    println!("  again in {:?}", started.elapsed());
    assert_eq!(again.game.version.id, game.version.id);

    let shared = Shared::new(&data_dir());
    let java = install_java(
        &shared,
        &JavaChoice::Automatic,
        &game.version.java,
        &game.platform,
        Check::Quick,
        &|_| {},
    )
    .await
    .unwrap();
    for library in &game.libraries {
        assert!(library.job.path.is_file(), "{}", library.name);
    }
    let options = InstanceOptions::default()
        .resolve(&Default::default())
        .unwrap();
    let command = GameCommand::new(&Start {
        shared: &shared,
        game: &game,
        java: &java,
        env: &[],
        options: &options,
        player: Player::Demo,
        game_folder: &data_dir().join("game"),
    });
    match command {
        Ok(command) => {
            let line = command.arguments.join(" ");
            assert!(!line.contains("${"), "{line}");
            println!(
                "  {} {}",
                command.program.display(),
                game.version.main_class
            );
        }
        // Only Babric's and other old games can't.
        Err(error) => assert!(
            minecraft.starts_with('b') || minecraft == "1.5.2",
            "{error:#}"
        ),
    }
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
