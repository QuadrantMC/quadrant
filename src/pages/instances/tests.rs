//! The Play page as a user has it, with what it opens, over a server with two
//! releases of Minecraft, a snapshot, and Fabric.

use std::sync::LazyLock;

use gpui::{
    Context, Entity, Render, SharedString, TestAppContext, VisualTestContext, Window, px, size,
};
use gpui_component::WindowExt as _;
use httpmock::{Method::GET, MockServer};
use quadrant_core::{
    error::ErrorCode,
    events::{
        GameEnd, HostEvent, InstanceChange, InstanceEvent, NotBackedUp, RunningGame, RunningLoader,
    },
    launcher::{
        instance::{Instance, InstanceLoader, LoaderVersion, NewInstance},
        options::InstanceOptions,
    },
    models::{
        EnvVar, GameWindow, GraphicsChoice, InstallProgress, JavaChoice, JavaVendor, ModLoader,
        Step, Transfer,
    },
};
use quadrant_host::QuadrantHost;
use serde_json::{Value, json};
use sha1::{Digest as _, Sha1};

use super::{
    defaults::LauncherDefaults,
    dialogs::{delete, lost_worlds},
    options::preview_cards,
};
use crate::{
    app::QuadrantApp,
    backend::Backend,
    events,
    i18n::{describe, t, t_with},
    instances::{Change, Group, Instances, Op},
    local_packs::LocalPacks,
    mod_search::samples::make_pack,
    ops::InFlight,
    pages::{
        ModpacksPage,
        minecraft::tests::{on, serve},
        modpacks::Tab,
    },
    route::Route,
    snackbar::{self, SnackbarKind},
    test_app::{self, stand_in},
};

mod entry;
mod games_import;
mod listed;
mod off;
mod offered;
mod only;
mod options;
mod play;
mod rollout;
mod scroll;
#[cfg(unix)]
mod start;

const CARDS: [&str; 2] = ["Intel Iris Xe Graphics", "NVIDIA GeForce RTX 4070 Laptop"];

/// The server of every test here, which all ask it the same.
static SERVER: LazyLock<&MockServer> = LazyLock::new(|| {
    let server = stand_in();
    let has = |path: &str, body: String| {
        let hash = Sha1::digest(&body);
        let file = json!({
            "id": "1",
            "url": server.url(path),
            "size": body.len(),
            "sha1": hash.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
        });
        server.mock(|when, then| {
            when.method(GET).path(path);
            then.status(200).body(body);
        });
        file
    };
    let index = has("/index.json", json!({"objects": {}}).to_string());
    let client = has("/client.jar", "jar".to_string());
    let versions = [
        ("26.1-snapshot-1", "snapshot", "2026-01-08"),
        ("1.21.1", "release", "2024-08-08"),
        ("1.20.1", "release", "2023-06-12"),
    ];
    let versions = versions.map(|(id, kind, day)| {
        let version = json!({
            "id": id,
            "type": kind,
            "mainClass": "net.minecraft.client.main.Main",
            "arguments": {"game": ["--username", "${auth_player_name}"], "jvm": []},
            "javaVersion": {"component": "java-runtime-delta", "majorVersion": 21},
            "libraries": [],
            "assetIndex": index,
            "downloads": {"client": client},
        });
        let mut listed = has(&format!("/{id}.json"), version.to_string());
        listed["id"] = json!(id);
        listed["type"] = json!(kind);
        listed["releaseTime"] = json!(format!("{day}T12:00:00+00:00"));
        listed
    });
    let latest = json!({"release": "1.21.1", "snapshot": "26.1-snapshot-1"});
    let list = json!({"latest": latest, "versions": versions});
    has("/version_manifest_v2.json", list.to_string());
    let games = json!([{"version": "1.21.1"}, {"version": "1.20.1"}]);
    has("/fabric/versions/game", games.to_string());
    let loaders = json!([
        {"version": "0.18.0-beta.1"},
        {"version": "0.17.3"},
        {"version": "0.17.2"},
    ]);
    has("/fabric/versions/loader", loaders.to_string());
    let releases = ["jdk-21.0.9+10", "jdk-21.0.8+9"].map(|release| {
        let package = json!({"checksum": "", "link": "", "name": "", "size": 0});
        json!({"release_name": release, "binaries": [{"package": package}]})
    });
    let path = "/adoptium/v3/assets/feature_releases/21/ga";
    has(path, json!(releases).to_string());
    server
});

struct App<V = ModpacksPage> {
    dir: tempfile::TempDir,
    page: Entity<V>,
    cx: VisualTestContext,
}

impl App {
    fn open(cx: &mut TestAppContext) -> Self {
        let mut app = App::with(cx, ModpacksPage::new);
        app.wait("the list", |app| test_app::has_answers(&mut app.cx));
        assert!(
            app.cx
                .update(|_, cx| Instances::global(cx).read(cx).is_ready())
        );
        app
    }

    /// The page with the instance of `options` open on `tab`.
    fn details(options: InstanceOptions, tab: Tab, cx: &mut TestAppContext) -> (Self, String) {
        let mut app = Self::open(cx);
        let id = app.make("Survival", options);
        app.show(&id, tab);
        (app, id)
    }

    /// The page with the launch options of a new instance.
    fn launch_options(cx: &mut TestAppContext) -> (Self, String) {
        let (mut app, id) = Self::details(InstanceOptions::default(), Tab::GameSettings, cx);
        assert!(!app.shows("quick-play"), "few people change them");
        app.click("launch-options");
        (app, id)
    }

    fn show(&mut self, id: &str, tab: Tab) {
        let page = self.page.clone();
        self.cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                page.open_instance(id.to_string(), tab, window, cx);
            });
        });
        test_app::at_rest(&mut self.cx);
    }
}

impl<V: Render> App<V> {
    fn with(
        cx: &mut TestAppContext,
        build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
    ) -> Self {
        Self::showing(&["launcher"], cx, build)
    }

    fn showing(
        features: &[&str],
        cx: &mut TestAppContext,
        build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
    ) -> Self {
        LazyLock::force(&SERVER);
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = test_app::open_showing(features, dir.path(), cx, build);
        cx.update(|window, _| window.activate_window());
        cx.simulate_resize(size(px(1082.), px(2400.)));
        Self { dir, page, cx }
    }

    fn host(&mut self) -> QuadrantHost {
        self.cx.update(|_, cx| Backend::global(cx).host())
    }

    fn make(&mut self, name: &str, options: InstanceOptions) -> String {
        let new = NewInstance {
            name: name.into(),
            minecraft_version: "1.21.1".into(),
            loader: None,
            options,
        };
        let id = self.host().launcher().create(new).unwrap();
        let id = id.id().to_string();
        self.cx.update(|_, cx| Instances::changed(cx));
        self.wait("the instance", |app| {
            app.shown(&id).is_some() && test_app::has_answers(&mut app.cx)
        });
        id
    }

    /// Has the instance run the modpack's mods, without being bound to it.
    #[track_caller]
    fn apply(&mut self, id: &str, pack: &str, take_game: bool) {
        let apply = Op::ApplyModpack {
            id: id.into(),
            pack: pack.into(),
            take_game,
        };
        self.cx.update(|_, cx| InFlight::start(apply, cx));
        self.wait("its modpack", |app| {
            app.cx.update(|_, cx| {
                let instances = Instances::global(cx);
                let info = instances.read(cx).get(id).unwrap();
                info.modpack.as_deref() == Some(pack) && !InFlight::<Op>::is_any(cx, |_| true)
            })
        });
    }

    /// The instance as the app has it.
    fn shown(&mut self, id: &str) -> Option<Instance> {
        self.cx.update(|_, cx| {
            let instances = Instances::global(cx);
            let info = instances.read(cx).get(id);
            info.map(|info| info.instance.clone())
        })
    }

    fn instance(&mut self, id: &str) -> Instance {
        self.host().launcher().get(id).unwrap().instance
    }

    #[track_caller]
    fn wait(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        for _ in 0..400 {
            self.cx.run_until_parked();
            if done(self) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let told = self.told();
        panic!("timed out waiting for {what}, told {told:?}");
    }

    fn shows(&mut self, part: &'static str) -> bool {
        self.cx.run_until_parked();
        self.cx.debug_bounds(part).is_some()
    }

    #[track_caller]
    fn wait_shown(&mut self, part: &'static str) {
        self.wait(part, |app| app.shows(part));
    }

    #[track_caller]
    fn click(&mut self, part: &'static str) {
        test_app::click(&mut self.cx, part);
    }

    /// Presses what opens a page or goes back to the list.
    #[track_caller]
    fn go(&mut self, part: &'static str) {
        self.click(part);
        test_app::at_rest(&mut self.cx);
    }

    #[track_caller]
    fn write(&mut self, field: &'static str, text: &str) {
        self.click(field);
        self.cx.simulate_keystrokes("secondary-a backspace");
        self.cx.simulate_input(text);
        self.cx.run_until_parked();
    }

    /// Picks the row that is `down` below the chosen one.
    #[track_caller]
    fn pick(&mut self, picker: &'static str, down: usize) {
        self.click(picker);
        for _ in 0..down {
            self.cx.simulate_keystrokes("down");
        }
        self.cx.simulate_keystrokes("enter");
        self.cx.run_until_parked();
    }

    /// Presses `key` as a keyboard does, which lets it go too.
    fn press(&mut self, key: &'static str) {
        let keystroke = gpui::Keystroke::parse(key).unwrap();
        self.cx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        self.cx.simulate_event(gpui::KeyUpEvent { keystroke });
        self.cx.run_until_parked();
    }

    fn dialog_open(&mut self) -> bool {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.has_active_dialog(cx))
    }

    fn told(&mut self) -> Option<SharedString> {
        self.cx.update(|_, cx| snackbar::text(cx))
    }

    fn report(&mut self, instance: &str, change: InstanceChange) {
        let instance = instance.to_string();
        let event = HostEvent::Instance(InstanceEvent { instance, change });
        events::report(event, &mut self.cx);
    }

    /// Writes a modpack for 1.20.1 with Fabric.
    fn has_pack(&mut self, name: &str) {
        self.has_pack_with(name, json!([]));
    }

    fn has_pack_with(&mut self, name: &str, mods: Value) {
        let folder = self.dir.path().join("mc/modpacks").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let manifest = json!({
            "modConfigVersion": "2", "quadrantVersion": "", "name": name,
            "version": "1.20.1", "modLoader": "Fabric", "mods": mods,
        });
        std::fs::write(folder.join("modConfigV2.json"), manifest.to_string()).unwrap();
        let packs = self.cx.update(|_, cx| {
            let packs = LocalPacks::global(cx);
            packs.update(cx, |packs, cx| packs.refresh(cx));
            packs
        });
        self.wait("the modpack", |app| {
            packs.read_with(&app.cx, |packs, _| packs.named(name).is_some())
                && test_app::has_answers(&mut app.cx)
        });
    }
}

fn sodium() -> Value {
    json!({"id": "AANobbMI", "source": "ModSource.modRinth", "downloadUrl": "https://x/sodium.jar"})
}

fn fabric(version: LoaderVersion) -> InstanceLoader {
    let kind = ModLoader::Fabric;
    InstanceLoader { kind, version }
}

#[gpui::test]
fn a_beta_of_a_loader_is_called_one(cx: &mut TestAppContext) {
    let (mut app, id) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    app.wait("the loaders", |app| !app.shows("loader-status"));
    app.pick("loader", 1);
    app.wait_shown("loader-version");
    assert!(!app.shows("loader-beta"), "the latest is a stable one");
    app.pick("loader-version", 1);
    app.wait_shown("loader-beta");
    app.click("save-game");
    let version = "0.18.0-beta.1".to_string();
    let chosen = Some(fabric(LoaderVersion::Exact { version }));
    app.wait("the change", |app| app.instance(&id).loader == chosen);
    app.wait("the page to follow", |app| !app.shows("save-game"));
}

#[gpui::test]
fn an_older_minecraft_warns_of_the_worlds(cx: &mut TestAppContext) {
    let (mut app, id) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    app.wait("the versions", |app| !app.shows("loader-status"));
    assert!(!app.shows("save-game"), "nothing is changed yet");
    app.pick("version", 1);
    app.wait_shown("older-version");
    app.click("save-game");
    app.wait("the change", |app| {
        app.instance(&id).minecraft_version == "1.20.1"
    });
}

#[gpui::test]
fn without_an_account_play_offers_the_demo(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.make("Survival", InstanceOptions::default());
    app.click("play-pack-0");
    app.wait_shown("play-demo");
    app.click("cancel");
    assert!(!app.dialog_open());
    app.wait_shown("play-pack-0");
}

fn assets() -> InstallProgress {
    InstallProgress {
        step: Step::Assets,
        transfer: Transfer {
            files_done: 1,
            files: 2,
            bytes_done: 1,
            bytes: 2,
        },
    }
}

/// Games that really start, with a script for Java.
#[cfg(unix)]
mod games {
    use std::os::unix::fs::PermissionsExt as _;

    use httpmock::Method::{POST, PUT};
    use quadrant_host::test_support;

    use super::*;
    use crate::pages::minecraft::tests::{
        SEALED, TOKEN, connection, notch, serve_locked, serve_xbox,
    };

    const JAVA: &str = r#"#!/bin/sh
case "$*" in *-XshowSettings*) echo ' java.version = 21.0.5' >&2; exit 0;; esac
echo "arguments: $*"
trap 'echo saved; exit 0' TERM
echo ready
# Until the test is over, even if it failed.
while [ -e "$0" ]; do sleep 0.05; done
"#;

    pub fn script(app: &App) -> InstanceOptions {
        let java = app.dir.path().join("java");
        std::fs::write(&java, JAVA).unwrap();
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        InstanceOptions {
            java: Some(JavaChoice::Path {
                path: java.to_str().unwrap().into(),
            }),
            ..Default::default()
        }
    }

    pub fn log(app: &mut App) -> String {
        let lines = app.host().launcher().log("Survival").unwrap();
        lines.into_iter().map(|line| line.text + "\n").collect()
    }

    #[gpui::test]
    fn the_demo_is_played_and_stopped(cx: &mut TestAppContext) {
        let mut app = App::open(cx);
        let options = script(&app);
        let id = app.make("Survival", options);
        app.click("play-pack-0");
        app.click("play-demo");
        app.wait_shown("stop-pack-0");
        app.show(&id, Tab::Log);
        app.wait("its lines", |app| log(app).contains("ready"));
        assert!(log(&mut app).contains("--demo"));
        app.click("copy-log");
        let copied = app.cx.read_from_clipboard().unwrap().text().unwrap();
        assert!(copied.contains("ready"), "{copied}");
        app.click("stop-pack-open");
        app.wait_shown("play-pack-open");
        assert!(log(&mut app).contains("saved"));
        assert!(app.shown(&id).unwrap().last_played.is_some());
        assert_eq!(app.told(), None, "it is no crash");
    }

    #[gpui::test]
    fn the_demo_of_a_modpack_has_its_mods(cx: &mut TestAppContext) {
        let mut app = App::open(cx);
        let options = script(&app);
        let id = app.shares(options);
        app.click("more-0");
        app.click("menu-demo");
        app.click("keep-game");
        app.wait_shown("stop-pack-0");
        app.wait("its lines", |app| log(app).contains("--demo"));
        assert_eq!(app.runs(&id).as_deref(), Some("Alpha"));
        app.click("stop-pack-0");
        app.wait_shown("play-pack-0");
    }

    /// The modpacks share the instance, which only knows when it was played.
    #[gpui::test]
    fn a_try_to_play_takes_nothing_from_what_was_played(cx: &mut TestAppContext) {
        let mut app = App::open(cx);
        let options = script(&app);
        app.shares(options);
        app.click("more-1");
        app.click("menu-demo");
        app.click("keep-game");
        app.wait_shown("stop-pack-0");
        app.wait("its lines", |app| log(app).contains("ready"));
        app.click("stop-pack-0");
        app.wait_shown("play-pack-0");

        app.click("play-pack-1");
        app.click("keep-game");
        app.wait_shown("play-demo");
        app.click("cancel");
        app.wait_idle();
        assert_eq!(app.runs("Survival").as_deref(), Some("Alpha"));
        app.cx.update(|_, cx| {
            let instances = Instances::global(cx);
            let instances = instances.read(cx);
            assert_eq!(instances.last_played("Alpha"), None);
            assert!(instances.last_played("Beta").is_some());
            let on_top = instances.on_top(None);
            assert_eq!(on_top, Some(&instances.entry_for("Beta")));
        });
    }

    #[gpui::test]
    fn the_default_account_can_take_over_from_one_that_is_gone(cx: &mut TestAppContext) {
        let mut app = App::open(cx);
        let options = script(&app);
        let id = app.make("Survival", options);
        let token = "launcher-gone";
        let connected = connection("server", Some("Notch"));
        serve(token, GET, "/account/minecraft", 200, on(connected));
        let tokens = json!({ "access_token": format!("ms-{token}"), "expires_in": 3600 });
        serve(token, POST, TOKEN, 200, tokens);
        serve_xbox(token, notch());
        let host = app.host();
        test_support::sign_in(&host, token).unwrap();
        let jeb = "853c80ef-3c37-49fd-aa49-938b674adae6".parse().unwrap();
        host.launcher()
            .edit(&id, |instance| instance.account = Some(jeb))
            .unwrap();

        app.click("play-pack-0");
        app.wait_shown("play-default");
        app.click("play-default");
        app.wait_shown("stop-pack-0");
        app.wait("its lines", |app| log(app).contains("ready"));
        assert!(log(&mut app).contains("--username Notch"));
        assert_eq!(app.instance(&id).account, None, "from now on");
        app.click("stop-pack-0");
        app.wait_shown("play-pack-0");
    }

    #[gpui::test]
    fn a_locked_account_asks_for_its_password_and_plays(cx: &mut TestAppContext) {
        let mut app = App::open(cx);
        let options = script(&app);
        app.make("Survival", options);
        let token = "launcher-locked";
        let connected = connection("password", Some("Notch"));
        serve(token, GET, "/account/minecraft", 200, on(connected.clone()));
        let account = json!({
            "id": "user-1", "name": "Alex", "email": "", "login": "alex",
            "quadrant_sync_limit": 1, "quadrant_share_limit": 1, "notifications": [],
        });
        serve(token, GET, "/account/info/get", 200, account);
        serve_locked(token, "hunter22");
        let tokens = json!({
            "access_token": format!("ms-{token}"), "expires_in": 3600, "refresh_token": "r",
        });
        // As the real one: without the password there is no sign-in to use.
        for (has_it, status, body) in [(true, 200, tokens), (false, 409, json!(null))] {
            stand_in().mock(|when, then| {
                when.method(POST)
                    .path(TOKEN)
                    .header("authorization", format!("Bearer {token}"))
                    .is_true(move |request| {
                        request.body_string().contains("\"refresh\"") == has_it
                    });
                then.status(status)
                    .header("x-quadrant-error-code", "minecraft_password_required")
                    .json_body(body);
            });
        }
        serve(token, PUT, SEALED, 200, connected);
        serve_xbox(token, notch());
        let host = app.host();
        test_support::sign_in(&host, token).unwrap();

        app.click("play-pack-0");
        app.write("minecraft-current-password", "hunter22");
        app.click("confirm");
        app.wait_shown("stop-pack-0");
        app.wait("its lines", |app| log(app).contains("ready"));
        assert!(log(&mut app).contains("--username Notch"));
        app.click("stop-pack-0");
        app.wait_shown("play-pack-0");
    }
}

#[gpui::test]
fn deleting_names_the_worlds_that_go_too(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let id = app.make("Survival", InstanceOptions::default());
    let saves = app.host().launcher().game_folder(&id).unwrap();
    for world in ["Castle", "Farm"] {
        let world = saves.join("saves").join(world);
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), "world").unwrap();
    }
    app.click("more-0");
    app.click("menu-delete");
    app.wait_shown("lost-worlds");
    app.click("cancel");
    assert!(app.shown(&id).is_some());
    app.click("more-0");
    app.click("menu-delete");
    app.wait_shown("lost-worlds");
    app.click("confirm");
    app.wait("it to go", |app| app.shown(&id).is_none());
    assert!(!saves.exists());
}

#[gpui::test]
fn worlds_that_cant_be_looked_for_are_no_reason_to_keep_an_instance(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let id = app.make("Survival", InstanceOptions::default());
    let game = app.host().launcher().game_folder(&id).unwrap();
    std::fs::write(game.join("saves"), "no folder").unwrap();
    app.click("more-0");
    app.click("menu-delete");
    app.wait_shown("lost-worlds");
    app.click("confirm");
    app.wait("it to go", |app| app.shown(&id).is_none());
}

/// Its page or its menu can be older than what plays with it.
#[gpui::test]
fn deleting_an_instance_names_the_modpacks_that_lose_it(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let id = app.shares(InstanceOptions::default());
    let info = app.host().launcher().get(&id).unwrap();
    app.cx.update(|window, cx| delete(&info, None, window, cx));
    app.wait_shown("lost-for-others");
    app.click("confirm");
    app.wait("it to go", |app| app.shown(&id).is_none());
}

#[test]
fn many_worlds_are_counted_after_the_first() {
    let worlds: Vec<_> = (1..=7).map(|n| format!("W{n}")).collect();
    let text = lost_worlds(&worlds);
    assert!(text.contains("7") && text.contains("W5"), "{text}");
    assert!(!text.contains("W6") && text.contains("2"), "{text}");
    assert!(lost_worlds(&worlds[..1]).contains("W1"));
}

#[gpui::test]
fn an_instance_is_renamed_and_copied(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let id = app.make("Survival", InstanceOptions::default());
    app.click("more-0");
    app.click("menu-look");
    app.write("entry-name", "Home");
    app.click("confirm");
    app.wait("the name", |app| app.shown(&id).unwrap().name == "Home");
    app.click("more-0");
    app.click("menu-duplicate");
    app.write("copy-name", "Away");
    app.click("confirm");
    app.wait("the copy", |app| app.shown("Away").is_some());
}

#[gpui::test]
fn the_game_settings_follow_the_instance(cx: &mut TestAppContext) {
    let (mut app, id) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    app.has_pack("Pack");
    app.wait("the loaders", |app| !app.shows("loader-status"));
    app.apply(&id, "Pack", true);
    assert_eq!(app.shown(&id).unwrap().minecraft_version, "1.20.1");
    app.wait("the loaders", |app| {
        app.shows("loader-version") && !app.shows("loader-status")
    });
    assert!(!app.shows("save-game"), "it would undo the modpack's game");
    assert!(app.shows("tabMods"), "the page is the modpack's now");
}

/// It was made while the instances were read, so that read doesn't have it.
#[gpui::test]
fn an_instance_the_list_lacks_yet_stays_open(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let new = NewInstance {
        name: "Pack".into(),
        minecraft_version: "1.20.1".into(),
        loader: Some(fabric(LoaderVersion::Latest)),
        options: InstanceOptions {
            jvm_args: Some("-Xss4m".into()),
            ..Default::default()
        },
    };
    app.host().launcher().create(new).unwrap();
    app.show("Pack", Tab::GameSettings);
    app.cx.update(|_, cx| {
        Instances::global(cx).update(cx, |_, cx| cx.notify());
    });
    // Its form has read the versions, of which it would choose the newest.
    app.cx.run_until_parked();
    app.cx.update(|_, cx| Instances::changed(cx));
    app.wait_shown("play-pack-open");
    app.wait("the loaders", |app| {
        app.shows("loader-version") && !app.shows("loader-status")
    });
    assert!(!app.shows("save-game"));
    app.click("launch-options");
    assert!(app.shows("jvmArguments"), "these are its own");
}

#[gpui::test]
fn what_is_wrong_with_the_modpack_is_said_and_mended(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    let id = app.make("Survival", InstanceOptions::default());
    app.apply(&id, "Pack", false);
    app.show(&id, Tab::Mods);
    app.wait_shown("other-game");
    app.click("take-game");
    assert!(app.shows("older-version"), "its worlds may not survive it");
    app.click("confirm");
    app.wait("its game", |app| {
        app.instance(&id).minecraft_version == "1.20.1"
    });
    app.wait("no note", |app| !app.shows("other-game"));

    std::fs::remove_dir_all(app.dir.path().join("mc/modpacks/Pack")).unwrap();
    app.cx.update(|_, cx| {
        LocalPacks::changed(cx);
        Instances::changed(cx);
    });
    app.go("entry-0");
    app.click("own-mods");
    app.wait("no note", |app| !app.shows("own-mods"));
    let info = app.host().launcher().get(&id).unwrap();
    assert_eq!(info.stray_mods, None);
}

/// The CLI can set one option of a group.
#[gpui::test]
fn a_group_that_is_half_its_own_shows_the_rest_as_it_is(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.host()
        .change_settings(|values| {
            let defaults = InstanceOptions {
                jvm_args: Some("-Xss4m".into()),
                ..Default::default()
            };
            defaults.save_as_defaults(values);
        })
        .unwrap();
    let own = InstanceOptions {
        game_args: Some("--first".into()),
        ..Default::default()
    };
    let id = app.make("Survival", own);
    app.show(&id, Tab::GameSettings);
    app.click("launch-options");
    app.write("gameArguments", "--second");
    app.wait("the arguments", |app| {
        let options = app.instance(&id).options;
        options.game_args.as_deref() == Some("--second")
            && options.jvm_args.as_deref() == Some("-Xss4m")
    });
}

#[gpui::test]
fn worlds_made_meanwhile_are_offered(cx: &mut TestAppContext) {
    let (mut app, id) = App::launch_options(cx);
    let saves = app.host().launcher().game_folder(&id).unwrap();
    let world = saves.join("saves/Castle");
    std::fs::create_dir_all(&world).unwrap();
    std::fs::write(world.join("level.dat"), "world").unwrap();
    app.click("tabLog");
    app.click("tabGameSettings");
    app.pick("quick-play", 1);
    app.wait("the world", |app| {
        app.instance(&id).options.quick_play
            == Some(quadrant_core::models::QuickPlay::World {
                folder: "Castle".into(),
            })
    });
}

#[gpui::test]
fn whose_java_it_is_can_be_chosen_with_and_without_a_version(cx: &mut TestAppContext) {
    let (mut app, id) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    app.click("follow-java");
    app.wait_shown("java-provider");
    let chosen = |app: &mut App, java: JavaChoice| {
        app.wait("the Java", |app| {
            app.instance(&id).options.java.as_ref() == Some(&java)
        });
    };
    // Below Quadrant's own choice and Temurin.
    app.pick("java-provider", 2);
    let zulu = JavaVendor::Zulu;
    chosen(&mut app, JavaChoice::Automatic { vendor: Some(zulu) });

    // The newest version, once they are listed, still from the same vendor.
    app.wait_shown("java-listed");
    app.pick("java-choice", 1);
    chosen(
        &mut app,
        JavaChoice::Managed {
            vendor: zulu,
            major: 25,
            version: None,
        },
    );
    app.pick("java-provider", 1);
    let vendor = JavaVendor::Semeru;
    chosen(
        &mut app,
        JavaChoice::Managed {
            vendor,
            major: 25,
            version: None,
        },
    );

    // It is still the preferred one after a path, which has no vendor.
    app.pick("java-choice", 5);
    app.write("java-path", "/x/java");
    let path = "/x/java".into();
    chosen(&mut app, JavaChoice::Path { path });
    app.click("java-choice");
    app.cx.simulate_keystrokes("up up up up up up enter");
    let vendor = Some(vendor);
    chosen(&mut app, JavaChoice::Automatic { vendor });
}

#[gpui::test]
fn options_follow_the_settings_until_they_are_its_own(cx: &mut TestAppContext) {
    let (mut app, id) = App::launch_options(cx);
    assert!(app.shows("summary-arguments") && !app.shows("jvmArguments"));
    app.click("follow-arguments");
    app.write("jvmArguments", "-XX:+UseZGC");
    app.wait("the arguments", |app| {
        app.instance(&id).options.jvm_args.as_deref() == Some("-XX:+UseZGC")
    });
    // What can't be read isn't saved.
    app.write("jvmArguments", "-Dname='open");
    let saved = app.instance(&id).options.jvm_args.unwrap();
    assert!(!saved.contains('\''), "{saved}");

    app.click("follow-window");
    app.wait("the window", |app| {
        app.instance(&id).options.window == Some(GameWindow::Default)
    });
    app.pick("window-kind", 1);
    app.write("window-width", "1920");
    app.write("window-height", "1080");
    let full = GameWindow::Size {
        width: 1920,
        height: 1080,
    };
    app.wait("its size", |app| {
        app.instance(&id).options.window == Some(full)
    });

    app.click("follow-environment");
    app.click("add-variable");
    app.write("variable-name", "MANGOHUD");
    app.write("variable-value", "1");
    let variable = EnvVar {
        name: "MANGOHUD".into(),
        value: "1".into(),
    };
    app.wait("the variable", |app| {
        app.instance(&id).options.env == Some(vec![variable.clone()])
    });
    app.click("remove-variable-0");
    app.wait("no variable", |app| {
        app.instance(&id).options.env == Some(Vec::new())
    });

    app.click("follow-arguments");
    app.wait("the settings again", |app| {
        app.instance(&id).options.jvm_args.is_none()
    });
    assert!(app.shows("summary-arguments"));
}

#[gpui::test]
fn zink_is_turned_on_and_off(cx: &mut TestAppContext) {
    let (mut app, id) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    app.click("follow-graphics");
    app.click("zink");
    app.wait("Zink", |app| {
        app.instance(&id).options.graphics == Some(GraphicsChoice::Zink)
    });
    app.click("zink");
    app.wait("no Zink", |app| {
        app.instance(&id).options.graphics == Some(GraphicsChoice::Default)
    });
}

#[gpui::test]
fn own_memory_is_a_number(cx: &mut TestAppContext) {
    let (mut app, id) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    app.click("follow-memory");
    app.wait("the memory", |app| {
        app.instance(&id).options.max_memory.is_some()
    });
    app.click("memory-min");
    app.wait("both", |app| {
        let options = app.instance(&id).options;
        options.min_memory.is_some() && options.min_memory <= options.max_memory
    });
}

#[gpui::test]
fn memory_can_be_typed(cx: &mut TestAppContext) {
    let (mut app, id) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    app.click("follow-memory");
    let saved = |app: &mut App<_>| {
        let options = app.instance(&id).options;
        (options.min_memory, options.max_memory)
    };
    app.wait("the memory", |app| saved(app).1.is_some());
    app.write("memory-max-typed", "1500");
    app.cx.simulate_keystrokes("enter");
    app.wait("1500 MB", |app| saved(app) == (None, Some(1500)));
    // Leaving the field is enough, and the other one gives way.
    app.write("memory-min-typed", "1700");
    app.click("memory-max-typed");
    app.wait("both", |app| saved(app) == (Some(1700), Some(1700)));
    // An instance with memory of its own has to have a number.
    app.write("memory-max-typed", "");
    app.cx.simulate_keystrokes("enter");
    app.write("memory-min-typed", "");
    app.cx.simulate_keystrokes("enter");
    app.wait("only the most", |app| saved(app) == (None, Some(1700)));
}

/// The notice of a crash gives the game more memory, for example.
#[gpui::test]
fn options_changed_elsewhere_show_on_the_page(cx: &mut TestAppContext) {
    let (mut app, id) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    app.click("follow-memory");
    app.wait("the memory", |app| {
        app.instance(&id).options.max_memory.is_some()
    });
    app.wait_idle();
    let changed = InstanceOptions::default();
    let change = Op::Edit {
        id: id.clone(),
        change: Change::Options(Group::Memory, Box::new(changed)),
    };
    assert!(app.shows("memory-min"));
    app.cx.update(|_, cx| Instances::change(change, cx));
    app.wait("the settings again", |app| !app.shows("memory-min"));
    assert_eq!(app.instance(&id).options.max_memory, None);
}

#[gpui::test]
fn the_settings_have_what_every_instance_follows(cx: &mut TestAppContext) {
    let mut app = App::with(cx, |_, cx| LauncherDefaults::new(cx));
    assert!(!app.shows("jvmArguments"));
    app.click("launcher-defaults");
    app.write("jvmArguments", "-Xss4m");
    app.click("zink");
    let defaults = |app: &mut App<LauncherDefaults>| {
        let values = app.host().config_values().unwrap();
        InstanceOptions::defaults(&values)
    };
    app.wait("the settings", |app| {
        let defaults = defaults(app);
        defaults.jvm_args.as_deref() == Some("-Xss4m")
            && defaults.graphics == Some(GraphicsChoice::Zink)
    });
    assert_eq!(defaults(&mut app).max_memory, None, "it stays automatic");
}

/// A start that backs up worlds can go on without, and says what it couldn't.
#[gpui::test]
fn a_start_can_skip_its_backups(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let id = app.make("Survival", InstanceOptions::default());
    let skip: &'static str = format!("skip-backup-{id}").leak();
    app.report(&id, InstanceChange::Installing(assets()));
    assert!(!app.shows(skip));
    let step = Step::Backup;
    app.report(
        &id,
        InstanceChange::Installing(InstallProgress { step, ..assets() }),
    );
    assert!(app.shows(skip));
    app.click(skip);

    for (no_room, said) in [(false, "log"), (true, "space")] {
        let worlds = vec!["Home".to_string(), "Away".to_string()];
        let failed = NotBackedUp { worlds, no_room };
        app.report(&id, InstanceChange::NotBackedUp(failed));
        let told = app.told().unwrap();
        assert!(told.contains("Home, Away") && told.contains(said), "{told}");
    }
    assert!(app.shows("cancel-pack-0"), "it is still being started");
}

#[gpui::test]
fn what_a_game_does_is_shown_as_it_happens(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let id = app.make("Survival", InstanceOptions::default());
    app.report(&id, InstanceChange::Installing(assets()));
    assert!(app.shows("cancel-pack-0") && !app.shows("play-pack-0"));
    app.report(&id, InstanceChange::NotInstalling);
    assert!(app.shows("play-pack-0"));

    let game = RunningGame {
        started: chrono::Utc::now(),
        player: quadrant_core::events::PlayingAs::Demo,
        minecraft_version: "1.21.1".into(),
        loader: Some(RunningLoader {
            kind: ModLoader::Fabric,
            version: "0.17.2".into(),
            is_fallback: true,
        }),
        java: 21,
    };
    app.report(&id, InstanceChange::Started(game));
    let told = app.told().unwrap();
    assert!(
        told.contains("Survival") && told.contains("0.17.2"),
        "{told}"
    );

    let end = GameEnd {
        exit_code: Some(255),
        stopped: false,
        seconds_played: 5,
        crash_report: None,
    };
    app.report(&id, InstanceChange::Ended(end));
    // It looks for the reason first.
    app.wait("the crash", |app| {
        let told = app.told().unwrap();
        told.contains("Survival") && !told.contains("0.17.2")
    });
    assert!(app.shows("play-pack-0"));
}

/// In every language nothing leaves the page, and the dialog's buttons are in
/// the smallest window.
#[cfg(target_os = "linux")]
#[test]
fn everything_fits_the_page() {
    test_app::at_every_size(|locale, page| {
        let mut cx = test_app::with_real_text();
        let mut app = App::open(&mut cx);
        app.cx.update(|_, cx| preview_cards(&CARDS, cx));
        let own = InstanceOptions {
            max_memory: Some(4096),
            jvm_args: Some(String::new()),
            env: Some(vec![EnvVar {
                name: "NAME".into(),
                value: "value".into(),
            }]),
            window: Some(GameWindow::Size {
                width: 1280,
                height: 720,
            }),
            ..Default::default()
        };
        let id = app.make("Survival", own);
        app.cx.simulate_resize(size(page, px(5000.)));
        let fits = |app: &mut App, part: &'static str| {
            app.wait_shown(part);
            test_app::at_rest(&mut app.cx);
            let bounds = app.cx.debug_bounds(part).unwrap();
            let inside = px(0.) <= bounds.left() && bounds.right() <= page;
            assert!(inside, "{locale:?} {page}: {part} is at {bounds:?}");
        };
        for part in ["create", "more-0", "play-pack-0"] {
            fits(&mut app, part);
        }
        app.show(&id, Tab::Worlds);
        for part in ["tabLog", "play-pack-open", "more-open", "import-world"] {
            fits(&mut app, part);
        }
        app.click("tabGameSettings");
        for part in [
            "follow-java",
            "follow-graphics",
            "follow-while-playing",
            "launch-options",
            "follow-commands",
            "performance",
        ] {
            app.click(part);
        }
        for part in [
            "graphics-card",
            "zink",
            "while-playing",
            "opens-log",
            "wrapperCommand",
            "play-and-record",
            "choose-JProfiler",
            "version",
            "loader",
            "snapshots",
            "java-choice",
            "memory-max",
            "memory-max-typed",
            "window-height",
            "remove-variable-0",
            "quick-play",
            "follow-graphics",
            "follow-while-playing",
        ] {
            fits(&mut app, part);
        }
        app.click("tabLog");
        for part in ["log-menu", "log-tab"] {
            fits(&mut app, part);
        }
        app.go("back");
        app.has_pack("Pack with a name that is rather long");
        app.go("pack-0");
        app.click("tabWorlds");
        for part in ["where-open", "more-open", "change-worlds"] {
            fits(&mut app, part);
        }
        app.go("back");
        app.cx.simulate_resize(size(page, px(500.)));
        app.click("create");
        app.click("new-minecraft");
        fits(&mut app, "loader");
        let confirm = app.cx.debug_bounds("confirm").unwrap();
        assert!(
            confirm.bottom() <= px(500.),
            "{locale:?} {page}: {confirm:?}"
        );
    });
}
