//! What a start does with Java, the user's commands and the settings, and
//! moving the instances.

use quadrant_core::{
    error::ErrorCode,
    launcher::java::WrongJava,
    models::{Transfer, WhilePlaying},
    settings::{
        INSTANCES_FOLDER, LAUNCHER_JAVA, LAUNCHER_OPEN_LOG, LAUNCHER_VISUALVM,
        LAUNCHER_WHILE_PLAYING,
    },
};

use super::*;

impl Games {
    /// Has the instance use a Java of another version.
    fn with_java(&self, version: &str) {
        let path = self.folders.path().join("another-java");
        write_program(&path, &JAVA.replace("21.0.5", version));
        self.launcher
            .edit("a", |instance| {
                instance.options.java = Some(JavaChoice::Path {
                    path: path.to_str().unwrap().into(),
                });
            })
            .unwrap();
    }

    fn change(&self, change: impl FnOnce(&mut InstanceOptions)) {
        self.launcher
            .edit("a", |instance| change(&mut instance.options))
            .unwrap();
    }
}

fn write_program(path: &std::path::Path, script: &str) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn refused(played: Result<RunningGame, PlayError>) -> WrongJava {
    match played {
        Err(PlayError::WrongJava(wrong)) => wrong,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_java_that_is_too_old_is_asked_about_before_a_download() {
    let mut games = Games::new();
    games.with_java("17.0.1");
    let wrong = refused(games.demo().await);
    assert_eq!((wrong.needed, wrong.chosen), (21, 17));
    assert_eq!(games.state(), InstanceState::Idle);
    let jar = fs::read_dir(games.folders.path().join("data/launcher/versions"));
    let has_jar = jar
        .is_ok_and(|mut files| files.any(|file| file.unwrap().path().join("1.21.1.jar").exists()));
    assert!(!has_jar, "the game was downloaded");

    let anyway = PlayOptions {
        any_java: true,
        ..demo()
    };
    games.launcher.play("a", anyway).await.unwrap();
    games.end().await;
    let text = printed(&games.launcher);
    assert!(text.contains("may not work with Java 17"), "{text}");
    refused(games.demo().await);

    games.launcher.accept_java("a", wrong).unwrap();
    games.demo().await.unwrap();
    games.end().await;
    // Only this one was accepted.
    games.with_java("16.0.1");
    assert_eq!(refused(games.demo().await).chosen, 16);

    // The settings' Java is one that the user chose, too.
    let path = games.folders.path().join("another-java");
    let path = path.to_str().unwrap().to_string();
    games.folders.set(&LAUNCHER_JAVA, JavaChoice::Path { path });
    games.change(|options| options.java = None);
    assert_eq!(refused(games.demo().await).chosen, 16);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_java_starts_with_a_warning() {
    let mut games = Games::new();
    games.with_java("25.0.1");
    games.demo().await.unwrap();
    games.end().await;
    let text = printed(&games.launcher);
    assert!(text.contains("made for Java 21"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_commands_know_the_instance_and_how_it_went() {
    let mut games = Games::new();
    games.does("crash");
    let wrapper = games.folders.path().join("wrapper");
    write_program(
        &wrapper,
        "#!/bin/sh\necho \"wrapped $1 $INST_ID\"\nshift\nexec \"$@\"\n",
    );
    let before = games.folders.path().join("before");
    write_program(&before, "#!/bin/sh\necho \"$1 in $INST_MC_DIR\"\n");
    let after = games.folders.path().join("after");
    write_program(&after, "#!/bin/sh\necho \"after $INST_EXIT_CODE $1\"\n");
    games.change(|options| {
        options.env.get_or_insert_default().push(EnvVar {
            name: "JAVA_OPTIONS".to_string(),
            value: "mine".to_string(),
        });
        options.game_args = Some("--named ${INST_NAME}".to_string());
        options.wrapper = Some(format!("{} $INST_NAME", wrapper.display()));
        options.pre_launch = Some(format!("{} $INST_ID", before.display()));
        options.post_exit = Some(format!("{} ${{INST_PLAYED}}s", after.display()));
    });
    games.demo().await.unwrap();
    games.end().await;
    let text = printed(&games.launcher);
    let folder = games.launcher.game_folder("a").unwrap();
    for said in [
        format!("a in {}", folder.display()),
        "wrapped a a".to_string(),
        "--named a".to_string(),
        "after 255 0s".to_string(),
        "variables: crash mine".to_string(),
    ] {
        assert!(text.contains(&said), "{said} isn't in {text}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_is_recorded_when_java_can() {
    let mut games = Games::new();
    let record = || PlayOptions {
        record: true,
        ..demo()
    };
    // This one says nothing of its modules.
    let failed = games.launcher.play("a", record()).await;
    assert_eq!(code(failed), ErrorCode::RecordingUnavailable.to_string());

    let home = games.folders.path().join("home");
    fs::create_dir_all(home.join("bin")).unwrap();
    fs::create_dir_all(home.join("lib/jfr")).unwrap();
    let profile = r#"<configuration version="2.0"></configuration>"#;
    fs::write(home.join("lib/jfr/profile.jfc"), profile).unwrap();
    let java = home.join("bin/java");
    write_program(&java, JAVA);
    games.change(|options| {
        options.java = Some(JavaChoice::Path {
            path: java.to_str().unwrap().into(),
        });
    });
    games.launcher.play("a", record()).await.unwrap();
    games.end().await;
    let text = printed(&games.launcher);
    assert!(text.contains("Java left no recording"), "{text}");
    assert!(games.launcher.recordings("a").unwrap().is_empty());

    let records = "case \"$*\" in *filename=*) a=\"$*\"; f=\"${a#*filename=}\"; echo it >\"${f%%,*}\";; esac\n";
    write_program(&java, &(JAVA.to_string() + records));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    games.launcher.play("a", record()).await.unwrap();
    games.end().await;
    let recorded = games.launcher.recordings("a").unwrap();
    assert_eq!(recorded.len(), 1);
    let text = printed(&games.launcher);
    let said = format!("The recording is {}", recorded[0].path.display());
    assert!(text.contains(&said), "{text}");
    // It is only for the one start.
    games.demo().await.unwrap();
    games.end().await;
    assert_eq!(games.launcher.recordings("a").unwrap().len(), 1);

    let settings = recorded[0].path.with_file_name("settings.jfc");
    for other in [&settings, &java, &home.join("other.jfr")] {
        let refused = games.launcher.delete_recording("a", other);
        assert_eq!(code(refused), ErrorCode::InvalidRequest.to_string());
        assert_eq!(other.exists(), !other.ends_with("other.jfr"));
    }
    for _ in 0..2 {
        let deleted = games.launcher.delete_recording("a", &recorded[0].path);
        deleted.unwrap();
        assert!(games.launcher.recordings("a").unwrap().is_empty());
    }
}

#[cfg_attr(
    target_os = "macos",
    ignore = "a script has the name of its shell there, so it is no Java"
)]
#[tokio::test(flavor = "multi_thread")]
async fn a_profiler_is_opened_on_the_running_game() {
    let mut games = Games::new();
    let open = |launcher: &Launcher| {
        let launcher = launcher.clone();
        async move { code(launcher.profile("a", Profiler::VisualVm).await) }
    };
    assert_eq!(open(&games.launcher).await, "errorProfilerMissing");
    assert!(games.launcher.profilers().unwrap().is_empty());

    let program = games.folders.path().join("visualvm");
    write_program(&program, "#!/bin/sh\necho \"$@\" >\"$0.said\"\n");
    let place = program.to_str().unwrap().to_string();
    games.folders.set(&LAUNCHER_VISUALVM, Some(place));
    assert_eq!(games.launcher.profilers().unwrap(), [Profiler::VisualVm]);
    assert_eq!(open(&games.launcher).await, "errorGameNotRunning");

    games.does("wait");
    games.demo().await.unwrap();
    games.until_printed("ready").await;
    assert_eq!(open(&games.launcher).await, "it worked");
    let said = fs::read_to_string(program.with_extension("said")).unwrap();
    assert!(said.starts_with("--openpid "), "{said}");
    write_program(&program, "#!/bin/sh\nexit 3\n");
    assert_eq!(open(&games.launcher).await, "errorProfilerFailed");
    games.launcher.stop("a", Stop::ByForce).await.unwrap();
    games.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_instance_says_what_quadrant_does_meanwhile() {
    let games = Games::new();
    let get = || games.launcher.while_playing("a").unwrap();
    assert_eq!((get().app, get().open_log), (WhilePlaying::Stay, false));
    games
        .folders
        .set(&LAUNCHER_WHILE_PLAYING, WhilePlaying::Tray);
    games.folders.set(&LAUNCHER_OPEN_LOG, true);
    assert_eq!((get().app, get().open_log), (WhilePlaying::Tray, true));
    games.change(|options| {
        options.while_playing = Some(WhilePlaying::Quit);
        options.open_log = Some(false);
    });
    assert_eq!((get().app, get().open_log), (WhilePlaying::Quit, false));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_instances_move_unless_one_of_them_plays() {
    let mut games = Games::new();
    // As in a real start, where the setting says where they are.
    let real = |games: &Games| {
        let data = games.folders.path().join("data");
        Launcher::new(
            instances(&data, games.folders.config.clone()),
            games.launcher.shared().clone(),
            games.folders.config.clone(),
            games.launcher.inner.events.clone(),
            games.minecraft.clone(),
            games.launcher.inner.features.clone(),
            Discord::new(None),
        )
    };
    games.launcher = real(&games);
    let other = real(&games);
    let to = games.folders.path().join("elsewhere");
    let go_on = |_: Transfer| true;

    games.does("wait");
    games.demo().await.unwrap();
    games.until_printed("ready").await;
    for launcher in [&games.launcher, &other] {
        let moved = launcher.move_instances(to.clone(), go_on).await;
        assert_eq!(code(moved), "errorInstanceRunning");
    }
    assert!(!to.exists());
    games.launcher.stop("a", Stop::ByForce).await.unwrap();
    games.launcher.over("a").await;

    let world = games.launcher.game_folder("a").unwrap().join("saves/World");
    fs::create_dir_all(&world).unwrap();
    let from = games.launcher.instances_folder().unwrap();
    assert_eq!(from, games.launcher.default_instances_folder());
    let moved = games.launcher.move_instances(to.clone(), go_on).await;
    assert_eq!(moved.unwrap().unwrap().to, to);
    assert_eq!(
        INSTANCES_FOLDER.read(&games.folders.config.entries().unwrap()),
        Some(to.to_str().unwrap().to_string())
    );
    // The other process looks at the setting again.
    for launcher in [&games.launcher, &other] {
        let folder = launcher.game_folder("a").unwrap();
        assert!(folder.starts_with(&to) && folder.join("saves/World").is_dir());
    }

    // It works there, and back again.
    games.does("quick");
    games.demo().await.unwrap();
    games.launcher.over("a").await;
    games
        .launcher
        .move_instances(from.clone(), go_on)
        .await
        .unwrap();
    assert!(other.game_folder("a").unwrap().starts_with(&from));
    assert_eq!(
        INSTANCES_FOLDER.read(&games.folders.config.entries().unwrap()),
        None
    );
}
