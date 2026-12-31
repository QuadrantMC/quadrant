//! The arrow beside Play: the other ways to start a game, really started with a
//! script for Java.

use httpmock::Method::POST;
use quadrant_core::{account::minecraft::offline_name::OfflineName, events::PlayingAs};

use super::{
    games::{log, script},
    *,
};
use crate::{
    instances::Players,
    pages::minecraft::tests::{TOKEN, connection, notch, serve_xbox},
};

const NOTCH: &str = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
const JEB: &str = "853c80ef-3c37-49fd-aa49-938b674adae6";

impl App {
    /// Signs in to someone who plays as Notch by default, or as jeb_.
    fn has_accounts(&mut self, token: &'static str) {
        let second = json!({
            "id": "1d1b8a34-52c5-4a35-8d39-0a7f1c7f9b10", "is_default": false,
            "protection": "server", "revision": 7, "needs_reconnect": false,
            "uuid": JEB, "name": "jeb_", "connected_at": 1_796_083_300,
        });
        let mut status = on(connection("server", Some("Notch")));
        status["connections"].as_array_mut().unwrap().push(second);
        serve(token, GET, "/account/minecraft", 200, status);
        let tokens = json!({ "access_token": format!("ms-{token}"), "expires_in": 3600 });
        serve(token, POST, TOKEN, 200, tokens);
        serve_xbox(token, notch());
        test_app::sign_in(token, &["launcher"], &mut self.cx);
        events::report(HostEvent::AccountChanged, &mut self.cx);
        self.wait("the accounts", |app| app.players() == 2);
    }

    fn players(&mut self) -> usize {
        self.cx
            .update(|_, cx| Players::global(cx).read(cx).all().len())
    }

    /// Opens the arrow of the first entry and presses `row`.
    #[track_caller]
    fn start(&mut self, row: &'static str) {
        self.click("where-0");
        self.wait_shown(row);
        self.click(row);
    }

    #[track_caller]
    fn ends(&mut self) {
        self.click("stop-pack-0");
        self.wait_shown("play-pack-0");
    }
}

#[gpui::test]
fn an_entry_is_played_offline_and_always_with_the_account_that_was_pinned(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let options = script(&app);
    let id = app.make("Survival", options);
    app.click("where-0");
    app.wait_shown("play-recorded");
    assert!(!app.shows("play-offline"), "nobody is known to play as");
    app.press("escape");
    app.has_accounts("start-menu");

    app.start("play-offline");
    assert!(app.shows("play-offline"), "they never played here");
    app.press("escape");
    app.start("play-as-0");
    app.wait_shown("stop-pack-0");
    app.wait("its lines", |app| log(app).contains("ready"));
    assert!(log(&mut app).contains("--username Notch"));
    assert!(!app.shows("where-0"), "nothing looks into the game");
    app.ends();

    app.start("play-offline");
    app.wait_shown("stop-pack-0");
    let info = app.host().launcher().get(&id).unwrap();
    let quadrant_host::launcher::InstanceState::Running { game } = info.state else {
        panic!("{:?}", info.state);
    };
    let name = "Notch".to_string();
    assert_eq!(game.player, PlayingAs::Offline { name });
    app.ends();

    app.start("always-1");
    let account = |app: &mut App, uuid: Option<&str>| {
        let uuid = uuid.map(|uuid| uuid.parse().unwrap());
        app.wait("the account", |app| {
            app.shown(&id).unwrap().account == uuid && !app.shows("always-1")
        });
    };
    account(&mut app, Some(JEB));
    assert!(app.told().unwrap().contains("jeb_"));
    app.start("always-1");
    account(&mut app, None);
    app.cx.update(|_, cx| {
        let mut prefs = crate::prefs::Prefs::global(cx).clone();
        prefs.streamer_mode = true;
        cx.set_global(prefs);
    });
    app.start("always-0");
    account(&mut app, Some(NOTCH));
    let told = app.told().unwrap();
    assert!(
        told.contains("Account 1") && !told.contains("Notch"),
        "{told}"
    );
}

#[gpui::test]
fn a_modpack_goes_straight_into_a_server_once(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    let options = script(&app);
    let id = app.make("Survival", options);
    app.apply(&id, "Pack", false);
    app.host()
        .launcher()
        .bind_modpack("Pack", Some(&id))
        .unwrap();
    let launcher = app.host().launcher().clone();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for name in ["home", "other", "third"] {
        let address = format!("{name}.example.org");
        runtime
            .block_on(launcher.add_server(&id, name, &address))
            .unwrap();
    }
    app.click("where-0");
    app.wait_shown("go-to-1");
    assert!(!app.shows("go-to-2"), "the others are on its page");
    assert!(app.shows("place-minecraft"));
    app.click("go-to-1");
    // It is for another game than the modpack's.
    app.click("keep-game");
    app.click("play-demo");
    app.wait_shown("stop-pack-0");
    app.wait("its lines", |app| log(app).contains("ready"));
    assert!(log(&mut app).contains("--server other.example.org"));
    app.click("where-0");
    app.wait_shown("place-minecraft");
    assert!(!app.shows("go-to-0") && !app.shows("play-recorded"));
    app.press("escape");
    app.ends();
    assert_eq!(app.instance(&id).options.quick_play, None);
}

#[gpui::test]
fn a_running_game_is_opened_in_the_programs_that_are_set(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let options = script(&app);
    app.make("Survival", options);
    app.click("play-pack-0");
    app.click("play-demo");
    app.wait_shown("stop-pack-0");
    assert!(!app.shows("where-0"), "there is nothing in it");
    app.ends();
    assert!(app.shows("where-0"));

    let nowhere = app.dir.path().join("jprofiler");
    app.host()
        .set_config_value("launcherJprofiler", nowhere.to_str().into())
        .unwrap();
    app.click("play-pack-0");
    app.click("play-demo");
    app.wait_shown("stop-pack-0");
    app.wait_shown("where-0");
    app.start("open-JProfiler");
    let missing = t("errorProfilerMissing");
    app.wait("why it can't", |app| app.told() == Some(missing.clone()));
    app.click("where-0");
    app.wait_shown("open-JProfiler");
    assert!(!app.shows("open-VisualVM"));
    app.press("escape");
    app.ends();
}

#[gpui::test]
fn an_entry_is_played_with_a_made_up_name(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let options = script(&app);
    let id = app.make("Survival", options);
    app.has_accounts("made-up");
    let name = OfflineName::new("Herobrine").unwrap();
    let (host, uuid) = (app.host(), name.uuid());
    app.cx.update(|_, cx| {
        let add = Backend::global(cx).run(cx, |host| async move {
            Ok(host.minecraft().add_offline_name(name).await?)
        });
        cx.spawn(async move |cx| {
            add.await.unwrap();
            cx.update(Players::changed)
        })
        .detach();
    });
    app.wait("the name", |app| app.players() == 3);

    app.start("play-as-2");
    app.wait_shown("stop-pack-0");
    app.wait("its lines", |app| log(app).contains("ready"));
    assert!(log(&mut app).contains("--username Herobrine"));
    app.ends();

    app.start("always-2");
    app.wait("the player", |app| {
        host.launcher().get(&id).unwrap().instance.account == Some(uuid) && !app.shows("always-2")
    });
    app.click("where-0");
    app.wait_shown("play-as-2");
    assert!(!app.shows("play-offline"), "they never play online");
}

#[gpui::test]
fn a_removed_name_makes_way_for_the_default_account(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let options = script(&app);
    let id = app.make("Survival", options);
    app.has_accounts("removed-name");
    let gone = OfflineName::new("Herobrine").unwrap().uuid();
    let change = Op::Edit {
        id: id.clone(),
        change: Change::Account(Some(gone)),
    };
    app.cx.update(|_, cx| Instances::change(change, cx));
    app.wait("the player", |app| {
        app.shown(&id).unwrap().account == Some(gone)
    });
    app.click("play-pack-0");
    app.wait_shown("play-default");
    app.click("play-default");
    app.wait_shown("stop-pack-0");
    assert_eq!(app.shown(&id).unwrap().account, None);
    app.ends();
}
