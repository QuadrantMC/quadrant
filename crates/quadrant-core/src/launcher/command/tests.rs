use serde_json::{Value, json};
use uuid::Uuid;

use super::*;
use crate::{
    launcher::{
        assets::{Assets, Layout},
        files::Expected,
        files::FileJob,
        library::LibraryFile,
        version::VersionFile,
    },
    models::GameWindow,
};

mod variables;

const TOKEN: &str = "eyJ-secret";

/// The end of 26.4.1's file, and of 1.21.1's.
fn modern() -> Value {
    json!({
        "id": "26.4.1",
        "mainClass": MODERN_MAIN,
        "arguments": {
            "game": [
                "--username", "${auth_player_name}",
                "--version", "${version_name}",
                "--gameDir", "${game_directory}",
                "--accessToken", "${auth_access_token}",
                {"rules": [{"action": "allow", "features": {"is_demo_user": true}}], "value": "--demo"},
                {"rules": [{"action": "allow", "features": {"has_custom_resolution": true}}],
                 "value": ["--width", "${resolution_width}", "--height", "${resolution_height}"]},
                {"rules": [{"action": "allow", "features": {"is_quick_play_singleplayer": true}}],
                 "value": ["--quickPlaySingleplayer", "${quickPlaySingleplayer}"]},
                {"rules": [{"action": "allow", "features": {"is_quick_play_multiplayer": true}}],
                 "value": ["--quickPlayMultiplayer", "${quickPlayMultiplayer}"]},
            ],
            "jvm": ["-Djava.library.path=${natives_directory}", "-cp", "${classpath}"],
        },
    })
}

fn legacy() -> Value {
    json!({
        "id": "1.7.10",
        "mainClass": MODERN_MAIN,
        "minecraftArguments": "--username ${auth_player_name} --accessToken ${auth_access_token} --userProperties ${user_properties}",
    })
}

fn beta() -> Value {
    json!({
        "id": "b1.7.3",
        "mainClass": "net.minecraft.launchwrapper.Launch",
        "minecraftArguments": "${auth_player_name} ${auth_session} --gameDir ${game_directory}",
    })
}

fn version(files: &[Value]) -> Version {
    let chain = files.iter().map(|file| {
        let mut file = file.clone();
        let download = json!({"id": "17", "sha1": "da39a3ee5e6b4b0d3255bfef95601890afd80709", "size": 0, "url": "https://piston-meta.mojang.com/x"});
        file["assetIndex"] = download.clone();
        file["downloads"] = json!({"client": download});
        let file: VersionFile = serde_json::from_value(file).unwrap();
        (file.id.clone(), file)
    });
    Version::merge(chain.collect()).unwrap()
}

struct Given {
    version: Version,
    os: Os,
    libraries: usize,
    options: StartOptions,
    recording: Option<Recording>,
}

impl Given {
    fn new(files: &[Value]) -> Self {
        let mut options = super::super::options::InstanceOptions::default()
            .resolve(&Default::default())
            .unwrap();
        options.max_memory = Some(2048);
        Self {
            version: version(files),
            os: Os::Linux,
            libraries: 1,
            options,
            recording: None,
        }
    }

    fn start(&self, player: Player<'_>) -> Result<GameCommand> {
        let library = |index| LibraryFile {
            name: "a:b:1".parse().unwrap(),
            job: FileJob {
                url: None,
                also_at: Vec::new(),
                path: format!("/data/libraries/{index}.jar").into(),
                size: None,
                expected: Expected::Sidecar,
                executable: false,
            },
        };
        let game = Installed {
            version: self.version.clone(),
            platform: Platform {
                os: self.os,
                arch: Arch::X64,
                os_version: "10.0".to_string(),
            },
            libraries: (0..self.libraries).map(library).collect(),
            client_jar: "/data/game.jar".into(),
            natives: "/data/natives".into(),
            assets: Assets {
                root: "/data/assets".into(),
                index: "17".to_string(),
                layout: Layout::Objects,
            },
            log_config: None,
        };
        let java = Java {
            program: "/java/bin/java".into(),
            major: 21,
            version: "21".to_string(),
            vendor: None,
            arch: None,
            managed: true,
        };
        GameCommand::new(&Start {
            shared: &Shared::new(Path::new("/data")),
            game: &game,
            java: &java,
            env: &[EnvVar {
                name: "ZINK".into(),
                value: "1".into(),
            }],
            options: &self.options,
            player,
            instance: Named {
                name: "My game",
                id: "a",
                folder: Path::new("/my games"),
            },
            game_folder: Path::new("/my games/a"),
            recording: self.recording.as_ref(),
        })
    }

    fn line(&self, player: Player<'_>) -> String {
        self.start(player).unwrap().arguments.join(" ")
    }
}

fn session() -> MinecraftSession {
    MinecraftSession {
        access_token: Secret::new(TOKEN.to_string()),
        profile: profile(),
        expires_at: Default::default(),
    }
}

fn profile() -> Profile {
    Profile {
        uuid: Uuid::from_u128(7),
        name: "Steve".to_string(),
    }
}

#[test]
fn a_modern_version_says_everything_itself() {
    let given = Given::new(&[modern()]);
    assert_eq!(
        given.line(Player::Online(&session())),
        format!(
            "-Xmx2048M -Djava.library.path=/data/natives -cp /data/libraries/0.jar:/data/game.jar \
             -Dlog4j2.formatMsgNoLookups=true {MODERN_MAIN} --username Steve --version 26.4.1 \
             --gameDir /my games/a --accessToken {TOKEN}"
        )
    );
    let offline = given.line(Player::Offline(&profile()));
    assert!(offline.ends_with("--accessToken 0"), "{offline}");
}

#[test]
fn an_old_version_gets_what_its_file_does_not_say() {
    let mut given = Given::new(&[legacy()]);
    let line = given.line(Player::Demo);
    assert!(line.contains(" -cp /data/libraries/0.jar:/data/game.jar "));
    assert!(line.ends_with("--username Player --accessToken 0 --userProperties {} --demo"));

    given.options.window = GameWindow::Size {
        width: 800,
        height: 600,
    };
    given.options.quick_play = Some(QuickPlay::Server {
        address: "[::1]:7".to_string(),
    });
    let line = given.line(Player::Offline(&profile()));
    assert!(
        line.ends_with("--width 800 --height 600 --server ::1 --port 7"),
        "{line}"
    );
    given.options.window = GameWindow::Fullscreen;
    given.options.quick_play = Some(QuickPlay::World {
        folder: "New".to_string(),
    });
    let line = given.line(Player::Offline(&profile()));
    // It can't open a world, and still starts.
    assert!(line.ends_with("{} --fullscreen"), "{line}");
}

#[test]
fn old_forge_has_no_demo_and_loses_no_option() {
    let forge = json!({
        "id": "forge",
        "inheritsFrom": "1.7.10",
        "mainClass": LAUNCHWRAPPER,
    });
    let mut given = Given::new(&[forge, legacy()]);
    given.options.window = GameWindow::Fullscreen;
    let line = given.line(Player::Offline(&profile()));
    assert!(line.ends_with("{} --fullscreen --fullscreen"), "{line}");
    let error = given.start(Player::Demo).unwrap_err();
    assert_eq!(error.to_string(), "errorDemoUnavailable");
}

#[test]
fn versions_before_1_6_know_no_options() {
    let mut given = Given::new(&[beta()]);
    given.options.window = GameWindow::Fullscreen;
    given.options.quick_play = Some(QuickPlay::Server {
        address: "a".to_string(),
    });
    let line = given.line(Player::Online(&session()));
    let id = Uuid::from_u128(7).simple();
    let end = format!("Steve token:{TOKEN}:{id} --gameDir /my games/a");
    assert!(line.ends_with(&end), "{line}");
    // It would be the full game.
    let error = given.start(Player::Demo).unwrap_err();
    assert_eq!(error.to_string(), "errorDemoUnavailable");
}

#[test]
fn a_world_or_server_opens_where_the_version_can() {
    let mut given = Given::new(&[modern()]);
    // A name isn't read as a placeholder or split.
    let folder = "${classpath} b".to_string();
    given.options.quick_play = Some(QuickPlay::World { folder });
    let command = given.start(Player::Demo).unwrap();
    let last = &command.arguments[command.arguments.len() - 3..];
    assert_eq!(
        last,
        ["--demo", "--quickPlaySingleplayer", "${classpath} b"]
    );
    given.options.quick_play = Some(QuickPlay::Server {
        address: "mc.example:1".to_string(),
    });
    let line = given.line(Player::Demo);
    assert!(
        line.ends_with("--demo --quickPlayMultiplayer mc.example:1"),
        "{line}"
    );

    let linux = Platform {
        os: Os::Linux,
        arch: Arch::X64,
        os_version: String::new(),
    };
    let world = QuickPlay::World {
        folder: "a".to_string(),
    };
    let server = QuickPlay::Server {
        address: "a".to_string(),
    };
    for (file, opens_world, joins) in [
        (modern(), true, true),
        (legacy(), false, true),
        (beta(), false, false),
    ] {
        let version = version(&[file]);
        assert_eq!(supports_quick_play(&version, &linux, &world), opens_world);
        assert_eq!(supports_quick_play(&version, &linux, &server), joins);
    }
}

#[test]
fn an_address_may_have_a_port() {
    for (address, host, port) in [
        ("mc.example", "mc.example", "25565"),
        (" mc.example:1 ", "mc.example", "1"),
        ("mc.example:", "mc.example", "25565"),
        ("[::1]:2", "::1", "2"),
        ("[::1]", "::1", "25565"),
        ("fe80::1", "fe80::1", "25565"),
    ] {
        assert_eq!(host_and_port(address), (host, port));
    }
}

/// From 1.20.1's Forge.
#[test]
fn forges_module_path_and_the_games_jar_are_named_right() {
    let forge = json!({
        "id": "forge-47.4.32-1.20.1",
        "inheritsFrom": "26.4.1",
        "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
        "arguments": {
            "game": ["--launchTarget", "forgeclient"],
            "jvm": [
                "-DignoreList=bootstraplauncher,client-extra,${version_name}.jar",
                "-DlibraryDirectory=${library_directory}",
                "-p",
                "${library_directory}/a.jar${classpath_separator}${library_directory}/b.jar",
            ],
        },
    });
    let line = Given::new(&[forge, modern()]).line(Player::Demo);
    let libraries = Shared::new(Path::new("/data")).libraries();
    let libraries = libraries.display();
    assert!(
        line.contains("-DignoreList=bootstraplauncher,client-extra,26.4.1.jar "),
        "{line}"
    );
    assert!(line.contains(&format!("-p {libraries}/a.jar:{libraries}/b.jar ")));
    assert!(line.contains(" cpw.mods.bootstraplauncher.BootstrapLauncher --username"));
    // It knows the options of the game it starts.
    assert!(line.contains("--version forge-47.4.32-1.20.1"));
    assert!(line.contains(" --demo --launchTarget forgeclient"));
}

#[test]
fn memory_is_the_users_or_the_versions_or_a_guess() {
    let mut given = Given::new(&[modern()]);
    given.options.min_memory = Some(512);
    assert!(given.line(Player::Demo).starts_with("-Xms512M -Xmx2048M "));
    given.options.min_memory = None;
    given.options.max_memory = None;
    assert!(given.line(Player::Demo).starts_with("-Xmx"));
    let mut file = modern();
    file["arguments"]["default-user-jvm"] = json!(["-Xmx3G", "-XX:+UseZGC"]);
    given.version = version(&[file]);
    assert!(given.line(Player::Demo).starts_with("-Xmx3G -XX:+UseZGC "));
    given.options.jvm_args = vec!["-XX:+UseG1GC".to_string()];
    let line = given.line(Player::Demo);
    assert!(!line.contains("ZGC") && line.starts_with("-Xmx"), "{line}");
}

#[test]
fn zink_has_minecraft_26_draw_with_opengl() {
    let with_java = |major: u32| {
        let mut file = modern();
        file["javaVersion"] = json!({"component": "java-runtime", "majorVersion": major});
        let mut given = Given::new(&[file]);
        given.options.graphics = GraphicsChoice::Zink;
        given
    };
    let mut newest = with_java(25);
    let line = newest.line(Player::Demo);
    assert!(line.ends_with("--demo --graphicsBackend opengl"), "{line}");
    newest.options.game_args = ["--graphicsBackend", "vulkan"].map(String::from).into();
    let line = newest.line(Player::Demo);
    assert!(line.ends_with("--demo --graphicsBackend vulkan"), "{line}");
    newest.options = with_java(25).options;
    newest.options.graphics = GraphicsChoice::Default;
    for given in [newest, with_java(21)] {
        assert!(!given.line(Player::Demo).contains("--graphicsBackend"));
    }
}

#[test]
fn what_the_user_typed_comes_last_and_wins() {
    let mut given = Given::new(&[modern()]);
    given.options.jvm_args = vec!["-Da=b c".to_string()];
    given.options.game_args = vec!["--mine".to_string()];
    given.options.wrapper = ["gamemoderun", "--x"].map(String::from).into();
    let variable = |name: &str, value: &str| EnvVar {
        name: name.into(),
        value: value.into(),
    };
    given.options.env = vec![variable("zink", "0"), variable("A", "b")];
    let command = given.start(Player::Demo).unwrap();
    assert_eq!(command.program, Path::new("gamemoderun"));
    assert_eq!(command.arguments[..2], ["--x", "/java/bin/java"]);
    let main = command
        .arguments
        .iter()
        .position(|argument| argument == MODERN_MAIN);
    assert_eq!(command.arguments[main.unwrap() - 1], "-Da=b c");
    assert_eq!(command.arguments.last().unwrap(), "--mine");
    assert!(command.env.ends_with(&given.options.env));
    assert!(!command.env.iter().any(|variable| variable.name == "ZINK"));
    assert_eq!(command.folder, Path::new("/my games/a"));
}

#[test]
fn a_long_classpath_moves_to_the_environment_on_windows() {
    let mut given = Given::new(&[modern()]);
    given.os = Os::Windows;
    let short = given.start(Player::Demo).unwrap();
    assert!(
        short
            .arguments
            .contains(&"/data/libraries/0.jar;/data/game.jar".to_string())
    );
    assert_ne!(short.env[0].name, "CLASSPATH");
    given.libraries = 2000;
    let long = given.start(Player::Demo).unwrap();
    assert!(length(&long.arguments) < MAX_WINDOWS && !long.arguments.contains(&"-cp".to_string()));
    assert_eq!(long.env[0].name, "CLASSPATH");
    assert!(long.env[0].value.ends_with("1999.jar;/data/game.jar"));
    given.os = Os::Linux;
    let elsewhere = given.start(Player::Demo).unwrap();
    assert_ne!(elsewhere.env[0].name, "CLASSPATH");
}

#[test]
fn the_token_stays_out_of_what_people_see() {
    let command = Given::new(&[beta()])
        .start(Player::Online(&session()))
        .unwrap();
    assert!(
        command
            .arguments
            .iter()
            .any(|argument| argument.contains(TOKEN))
    );
    let shown = format!("{command:?}");
    assert!(
        !shown.contains(TOKEN) && shown.contains("token:********:"),
        "{shown}"
    );
    assert_eq!(command.redact(&format!("a {TOKEN} b")), "a ******** b");
    assert_eq!(command.redact("nothing"), "nothing");
}
