//! The question whether to only play in Quadrant, and the import after it.

use quadrant_core::{
    launcher::instance::GameId,
    settings::{LAUNCHER_ONLY, LAUNCHER_ONLY_OFFERED},
};

use super::{
    rollout::{release, sign_in, wait_until},
    *,
};
use crate::{
    instances::{Import, Players},
    launcher, only_offer,
    pages::minecraft::tests::connection,
};

const API: &str = "/account/minecraft";
const GAME: &str = r#"{"uid":"net.minecraft","version":"1.20.1"}"#;

/// The app of somebody with this connection, asked as the user's run asks.
fn open(token: &str, connected: Value, cx: &mut TestAppContext) -> App<QuadrantApp> {
    let mut app = release(cx);
    serve(token, GET, API, 200, on(connected));
    sign_in(&mut app, token, &["launcher"]);
    wait_until(true, &mut app);
    app.cx.update(only_offer::follow);
    test_app::at_rest(&mut app.cx);
    app
}

fn notch() -> Value {
    connection("server", Some("Notch"))
}

fn setting(app: &mut App<QuadrantApp>) -> (bool, bool) {
    let host = app.host();
    let is_only = host.setting(&LAUNCHER_ONLY).unwrap();
    (is_only, host.setting(&LAUNCHER_ONLY_OFFERED).unwrap())
}

fn write_profiles(app: &App<QuadrantApp>) {
    let profile = |name: &str, day: u8| {
        json!({
            "name": name, "type": "custom", "lastVersionId": "1.21.1",
            "lastUsed": format!("2026-05-0{day}T10:00:00.000Z"),
        })
    };
    let profiles = json!({"profiles": {"new": profile("New", 2), "old": profile("Old", 1)}});
    let mc = app.dir.path().join("mc");
    std::fs::write(mc.join("launcher_profiles.json"), profiles.to_string()).unwrap();
    std::fs::create_dir_all(mc.join("saves/World")).unwrap();
    std::fs::write(mc.join("saves/World/level.dat"), "world").unwrap();
}

#[gpui::test]
fn a_yes_brings_the_games_of_both_launchers(cx: &mut TestAppContext) {
    let mut app = open("offer-yes", notch(), cx);
    let prism = app.dir.path().join("prism");
    test_app::write_instance(&prism, "other", GAME);
    write_profiles(&app);
    app.wait("the question", App::dialog_open);
    app.click("confirm");
    app.wait_shown("games-offer");
    assert!(app.cx.update(|_, cx| launcher::is_only(cx)));
    assert!(app.shows("prism-other") && app.shows("minecraft-new") && app.shows("minecraft-old"));
    app.click("confirm");
    app.wait("the import", |app| {
        let is_running = app
            .cx
            .update(|_, cx| InFlight::<Import>::is_any(cx, |_| true));
        let made = app.host().launcher().list().unwrap().instances.len();
        !is_running && made > 1
    });
    let made = app.host().launcher().list().unwrap().instances.into_iter();
    let mut made: Vec<_> = made.filter_map(|info| info.instance.copy_of()).collect();
    made.sort_by_key(GameId::to_string);
    // The other profile has the same worlds, so it isn't ticked by itself.
    let expected = [
        GameId::Minecraft("new".into()),
        GameId::Prism("other".into()),
    ];
    assert_eq!(made, expected);
    assert!(!app.dialog_open());
}

#[gpui::test]
fn a_no_is_for_good(cx: &mut TestAppContext) {
    let mut app = open("offer-no", notch(), cx);
    app.wait("the question", App::dialog_open);
    test_app::write_instance(&app.dir.path().join("prism"), "other", GAME);
    app.click("cancel");
    app.wait("the note", |app| setting(app) == (false, true));
    assert!(!app.dialog_open());
    app.cx.update(only_offer::follow);
    test_app::at_rest(&mut app.cx);
    assert!(!app.dialog_open());
}

#[gpui::test]
fn without_games_elsewhere_there_is_only_one_question(cx: &mut TestAppContext) {
    let mut app = open("offer-empty", notch(), cx);
    app.wait("the question", App::dialog_open);
    app.click("confirm");
    app.wait("the switch", |app| {
        app.cx.update(|_, cx| launcher::is_only(cx))
    });
    test_app::at_rest(&mut app.cx);
    assert!(!app.dialog_open());
}

#[gpui::test]
fn who_has_no_account_is_not_asked(cx: &mut TestAppContext) {
    let mut app = open("offer-nobody", json!(null), cx);
    assert!(!app.dialog_open());
    assert_eq!(setting(&mut app), (false, false));
}

#[gpui::test]
fn who_only_plays_here_already_is_not_asked(cx: &mut TestAppContext) {
    let mut app = release(cx);
    let only = LAUNCHER_ONLY.key;
    app.host().set_config_value(only, true.into()).unwrap();
    serve("offer-only", GET, API, 200, on(notch()));
    sign_in(&mut app, "offer-only", &["launcher"]);
    wait_until(true, &mut app);
    app.cx.update(only_offer::follow);
    app.wait("the account", |app| {
        app.cx
            .update(|_, cx| !Players::global(cx).read(cx).all().is_empty())
    });
    test_app::at_rest(&mut app.cx);
    assert!(!app.dialog_open());
    assert_eq!(setting(&mut app), (true, false));
}
