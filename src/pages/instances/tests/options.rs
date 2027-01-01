//! What a computer with several graphics cards or accounts is asked, what
//! happens while a game runs, and finding out what is slow.

use quadrant_core::models::{GraphicsCard, WhilePlaying};
use quadrant_host::launcher::Profiler;

use super::*;
use crate::{ops::Ended, pages::minecraft::tests::connection};

const JEB: &str = "853c80ef-3c37-49fd-aa49-938b674adae6";

fn defaults<V: Render>(app: &mut App<V>) -> InstanceOptions {
    InstanceOptions::defaults(&app.host().config_values().unwrap())
}

#[gpui::test]
fn the_card_is_a_question_only_with_several(cx: &mut TestAppContext) {
    let (mut app, id) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    app.cx.update(|_, cx| preview_cards(&CARDS[..1], cx));
    app.show(&id, Tab::GameSettings);
    app.click("follow-graphics");
    assert!(app.shows("zink") && !app.shows("graphics-card"));

    app.cx.update(|_, cx| preview_cards(&CARDS, cx));
    let id = app.make("Creative", InstanceOptions::default());
    app.show(&id, Tab::GameSettings);
    app.click("follow-graphics");
    app.pick("graphics-card", 1);
    app.wait("the card", |app| {
        app.instance(&id).options.graphics_card == Some(GraphicsCard::Fast)
    });

    // It can be taken back though the other card is gone.
    app.cx.update(|_, cx| preview_cards(&CARDS[..1], cx));
    app.go("back");
    app.show(&id, Tab::GameSettings);
    app.click("graphics-card");
    app.cx.simulate_keystrokes("up enter");
    app.wait("the usual card", |app| {
        app.instance(&id).options.graphics_card == Some(GraphicsCard::Automatic)
    });
}

#[gpui::test]
fn what_happens_while_it_runs_is_its_own_or_the_settings(cx: &mut TestAppContext) {
    let (mut app, id) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    assert!(app.shows("summary-while-playing"));
    app.click("follow-while-playing");
    app.pick("while-playing", 1);
    app.click("opens-log");
    app.wait("both", |app| {
        let options = app.instance(&id).options;
        options.while_playing == Some(WhilePlaying::Tray) && options.open_log == Some(true)
    });
    app.click("follow-while-playing");
    app.wait("the settings again", |app| {
        let options = app.instance(&id).options;
        options.while_playing.is_none() && options.open_log.is_none()
    });
}

#[gpui::test]
fn the_settings_say_what_happens_while_a_game_runs(cx: &mut TestAppContext) {
    let mut app = App::with(cx, |_, cx| {
        preview_cards(&CARDS, cx);
        LauncherDefaults::new(cx)
    });
    app.pick("while-playing", 1);
    app.click("opens-log");
    app.pick("graphics-card", 1);
    app.wait("the settings", |app| {
        let defaults = defaults(app);
        defaults.while_playing == Some(WhilePlaying::Tray)
            && defaults.open_log == Some(true)
            && defaults.graphics_card == Some(GraphicsCard::Fast)
    });
}

#[gpui::test]
fn who_has_several_accounts_chooses_one(cx: &mut TestAppContext) {
    let token = "options-accounts";
    let first = connection("server", Some("Notch"));
    let mut second = connection("server", Some("jeb_"));
    second["id"] = json!("1d1b8a34-52c5-4a35-8d39-0a7f1c7f9b10");
    second["is_default"] = json!(false);
    second["uuid"] = json!(JEB);
    let both = json!({"enabled": true, "connections": [first.clone(), second]});
    let (mut app, id) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    assert!(!app.shows("player"));
    let mut status = serve(token, GET, "/account/minecraft", 200, both);
    test_app::sign_in(token, &["launcher"], &mut app.cx);
    app.click("tabLog");
    app.click("tabGameSettings");
    app.wait_shown("player");
    app.pick("player", 2);
    let jeb = Some(JEB.parse().unwrap());
    app.wait("jeb_", |app| app.instance(&id).account == jeb);
    assert!(!app.shows("player-gone"));

    // It is disconnected on the website.
    status.delete();
    status = serve(token, GET, "/account/minecraft", 200, on(first));
    app.click("tabLog");
    app.click("tabGameSettings");
    app.wait_shown("player-gone");
    assert_eq!(app.instance(&id).account, jeb, "nobody plays in its place");
    app.click("player");
    app.cx.simulate_keystrokes("up up enter");
    app.wait("the default", |app| app.instance(&id).account.is_none());
    app.wait("no question", |app| !app.shows("player"));
    status.delete();
}

#[gpui::test]
fn a_start_is_recorded_and_the_last_recording_shown(cx: &mut TestAppContext) {
    let (mut app, id) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    app.click("performance");
    assert!(app.shows("play-and-record") && !app.shows("show-recording"));
    let ended = std::rc::Rc::<std::cell::RefCell<Vec<Op>>>::default();
    app.cx.update(|_, cx| {
        let ended = ended.clone();
        let ops = InFlight::<Op>::global(cx);
        cx.subscribe(&ops, move |_, op: &Ended<Op>, _| {
            ended.borrow_mut().push(op.op.clone())
        })
        .detach();
    });
    app.click("play-and-record");
    app.wait_shown("play-demo");
    let ended = ended.borrow();
    let play = ended.first().unwrap();
    assert!(matches!(play, Op::Play { how, .. } if how.record));
    app.click("cancel");

    let game = app.host().launcher().game_folder(&id).unwrap();
    let recordings = game.parent().unwrap().join("run/recordings");
    std::fs::create_dir_all(&recordings).unwrap();
    std::fs::write(recordings.join("1.jfr"), "events").unwrap();
    app.click("tabLog");
    app.click("tabGameSettings");
    app.wait_shown("show-recording");
}

#[gpui::test]
fn a_profiler_that_left_its_place_is_said(cx: &mut TestAppContext) {
    let mut app = App::with(cx, |_, cx| LauncherDefaults::new(cx));
    app.click("performance");
    assert!(app.shows("choose-VisualVM") && !app.shows("forget-VisualVM"));
    let program = app.dir.path().join("visualvm");
    std::fs::write(&program, "").unwrap();
    let path = Some(program.to_string_lossy().into_owned());
    let choose = Op::ProfilerAt(Profiler::VisualVm, path.clone());
    app.cx.update(|_, cx| Instances::change(choose, cx));
    app.wait_shown("forget-VisualVM");
    assert!(!app.shows("missing-VisualVM") && !app.shows("forget-JProfiler"));
    let chosen = |app: &mut App<LauncherDefaults>| {
        let values = app.host().config_values().unwrap();
        Profiler::VisualVm.setting().read(&values)
    };
    assert_eq!(chosen(&mut app), path);

    std::fs::remove_file(&program).unwrap();
    app.page.update(&mut app.cx, |page, cx| page.revalidate(cx));
    app.wait_shown("missing-VisualVM");
    app.click("forget-VisualVM");
    app.wait("nothing chosen", |app| chosen(app).is_none());
    app.wait("its place", |app| !app.shows("missing-VisualVM"));
}

#[gpui::test]
fn the_search_finds_game_settings(cx: &mut TestAppContext) {
    let (mut app, _) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    let page = app.page.clone();
    page.update_in(&mut app.cx, |page, window, cx| {
        page.focus_search(window, cx)
    });
    app.cx.simulate_input("JAVA provider");
    assert!(app.shows("follow-java"));
    assert!(!app.shows("follow-memory") && !app.shows("launch-options"));

    // Of the folded ones it shows what it finds.
    app.write("find-setting", "wrapper");
    assert!(app.shows("follow-commands") && !app.shows("follow-arguments"));
    app.write("find-setting", "launch options");
    assert!(app.shows("follow-commands") && app.shows("follow-arguments"));

    app.write("find-setting", "zzz");
    app.click("clear-search");
    assert!(app.shows("follow-java") && app.shows("launch-options"));
    assert!(!app.shows("follow-commands") && !app.shows("settings-not-found"));
}
