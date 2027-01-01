//! The window beside the main one, as a user has both.

use gpui::{TestAppContext, VisualTestContext};
use quadrant_core::events::{
    GameEnd, HostEvent, InstanceChange, InstanceEvent, PlayingAs, RunningGame,
};
use quadrant_core::{launcher::logs, models::WhilePlaying};
use quadrant_host::launcher::LAST_RUN;
use tempfile::TempDir;

use super::*;
use crate::{
    app::QuadrantApp,
    backend::Backend,
    events, game_crash,
    i18n::{Locale, tests::in_locale},
    ops::InFlight,
    pages::EntryTab,
    route::Route,
    snackbar::SnackbarKind,
    test_app::{self, click, leave_game, make_survival, press_keys, wait_for},
};

const ID: &str = "Survival";
const OLDER: &str = "2026-12-30-1.log";
const LOG: &str = "[12:00:00] [main/INFO]: Loading\n[12:00:01] [main/ERROR]: a sound is missing";

struct Desk {
    _dir: TempDir,
    app: Entity<QuadrantApp>,
    main: VisualTestContext,
}

impl Desk {
    fn new(cx: &mut TestAppContext) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (app, mut main) =
            test_app::open_showing(&["launcher"], dir.path(), cx, |window, cx| {
                let host = Backend::global(cx).host();
                make_survival(&host);
                leave_game(&host, ID, LOG, None);
                QuadrantApp::new(Route::Settings, window, cx)
            });
        main.update(|window, cx| {
            window.activate_window();
            Instances::changed(cx);
        });
        wait_for(&mut main, "the instance", |cx| {
            cx.update(|_, cx| Instances::global(cx).read(cx).get(ID).is_some())
        });
        Self {
            _dir: dir,
            app,
            main,
        }
    }

    fn handle(&mut self) -> Option<WindowHandle<Root>> {
        self.main.run_until_parked();
        self.main
            .update(|_, cx| cx.try_global::<LogWindows>()?.open.get(ID).copied())
    }

    /// Opens the log's window, or brings it back, and answers it.
    #[track_caller]
    fn open(&mut self) -> VisualTestContext {
        self.main.update(|_, cx| open(ID.to_string(), cx));
        let window = self.handle().expect("the window of the log");
        let mut log = VisualTestContext::from_window(window.into(), &self.main);
        wait_for(&mut log, "the lines", |cx| {
            cx.debug_bounds("log-lines").is_some()
        });
        log
    }

    fn report(&mut self, change: InstanceChange) {
        let instance = ID.to_string();
        let event = HostEvent::Instance(InstanceEvent { instance, change });
        events::report(event, &mut self.main);
    }

    fn leave_older(&mut self, text: &str) {
        let host = self.main.update(|_, cx| Backend::global(cx).host());
        let game = leave_game(&host, ID, LOG, None);
        std::fs::create_dir_all(game.join("logs")).unwrap();
        std::fs::write(game.join("logs").join(OLDER), text).unwrap();
    }

    /// Waits until this is the whole log that is on show.
    #[track_caller]
    fn waits_for_copy(&mut self, log: &mut VisualTestContext, wanted: &str) {
        wait_for(log, "the other log", |log| {
            click(log, "copy-log");
            let copied = log.read_from_clipboard().and_then(|copied| copied.text());
            copied.is_some_and(|copied| copied == wanted)
        });
    }

    fn copied(&mut self) -> String {
        let copied = self.main.read_from_clipboard();
        copied.and_then(|copied| copied.text()).unwrap_or_default()
    }

    fn route(&self) -> Route {
        self.app.read_with(&self.main, |app, _| app.route())
    }
}

fn started() -> InstanceChange {
    InstanceChange::Started(RunningGame {
        started: chrono::Utc::now(),
        player: PlayingAs::Demo,
        minecraft_version: "1.21.1".into(),
        loader: None,
        java: 21,
    })
}

#[gpui::test]
fn a_game_has_one_window_which_closes_alone_and_comes_back_where_it_was(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let mut log = desk.open();
    let first = desk.handle();
    log.simulate_resize(size(px(700.), px(420.)));
    desk.open();
    assert_eq!(desk.handle(), first);

    log.update(|window, _| window.remove_window());
    assert_eq!(desk.handle(), None);
    assert_eq!(
        desk.main.update(|_, cx| cx.windows().len()),
        1,
        "Quadrant stays"
    );

    let mut log = desk.open();
    assert_ne!(desk.handle(), first);
    let bounds = log.update(|window, _| window.window_bounds().get_bounds());
    assert_eq!(bounds.size, size(px(700.), px(420.)));
    log.update(|window, _| window.activate_window());
    // It is gone before the key is up.
    log.simulate_keystrokes("ctrl-w");
    assert_eq!(desk.handle(), None);
    // Pressed in the main window, it closes nothing.
    desk.open();
    desk.main.update(|window, _| window.activate_window());
    press_keys("ctrl-w", &mut desk.main);
    assert!(desk.handle().is_some());
}

#[gpui::test]
fn the_window_follows_the_game_as_the_tab_does(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let mut log = desk.open();
    log.update(|window, _| window.activate_window());
    click(&mut log, "copy-log");
    assert_eq!(desk.copied(), LOG);
    click(&mut log, "log-errors");
    click(&mut log, "copy-log");
    assert_eq!(
        desk.copied(),
        LOG.lines().last().unwrap(),
        "what is on show"
    );
    click(&mut log, "log-errors");
    assert!(
        log.debug_bounds("log-window").is_none(),
        "it is one already"
    );
    press_keys("ctrl-f", &mut log);
    log.simulate_input("sound");
    assert!(log.debug_bounds("match-next").is_some());
    press_keys("escape", &mut log);
    log.run_until_parked();
    assert!(log.debug_bounds("match-next").is_none());

    desk.report(started());
    let lines = logs::lines("[12:01:00] [main/INFO]: once more");
    desk.report(InstanceChange::Printed(lines.into()));
    wait_for(&mut log, "the new game's line", |log| {
        click(log, "copy-log");
        let copied = log.read_from_clipboard().and_then(|copied| copied.text());
        copied.is_some_and(|copied| copied.contains("once more"))
    });
    desk.report(InstanceChange::Ended(GameEnd {
        exit_code: Some(1),
        stopped: false,
        crash_report: None,
        seconds_played: 60,
    }));
    wait_for(&mut log, "why it crashed", |log| {
        log.debug_bounds("crash-note").is_some()
    });
}

#[gpui::test]
fn the_window_goes_with_its_game(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open();
    let host = desk.main.update(|_, cx| Backend::global(cx).host());
    host.launcher()
        .edit(ID, |instance| instance.name = "Isles".into())
        .unwrap();
    desk.main.update(|_, cx| Instances::changed(cx));
    let window = desk.handle().unwrap();
    let title = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let view = window.read(cx).unwrap().view().clone();
            view.downcast::<LogWindow>().unwrap().read(cx).title.clone()
        })
    };
    wait_for(&mut desk.main, "the new name", |cx| {
        title(cx) == "Isles · Log"
    });
    // Choosing the language would change it in every other test too.
    in_locale(Locale::named("tr"), || {
        desk.main.update(|_, cx| {
            let prefs = Prefs::global(cx).clone();
            cx.set_global(prefs);
        });
        desk.main.run_until_parked();
        assert_eq!(title(&mut desk.main), "Isles · Günlük");
    });

    let op = crate::instances::Op::Delete {
        id: ID.to_string(),
        packs: Vec::new(),
    };
    desk.main.update(|_, cx| InFlight::start(op, cx));
    wait_for(&mut desk.main, "the window to close", |cx| {
        cx.update(|_, cx| cx.windows().len()) == 1
    });
}

#[gpui::test]
fn the_window_goes_when_the_launcher_does(cx: &mut TestAppContext) {
    use quadrant_core::events::LauncherAccess;

    let mut desk = Desk::new(cx);
    for access in [LauncherAccess::NeedsQuadrantId, LauncherAccess::Hidden] {
        desk.open();
        desk.main.update(|_, cx| launcher::show(access, cx));
        assert_eq!(desk.handle(), None);
        desk.main
            .update(|_, cx| launcher::show(LauncherAccess::Shown, cx));
        wait_for(&mut desk.main, "the instance", |cx| {
            cx.update(|_, cx| Instances::global(cx).read(cx).get(ID).is_some())
        });
    }
    desk.main.update(|_, cx| {
        launcher::show(LauncherAccess::Hidden, cx);
        open(ID.to_string(), cx);
    });
    assert_eq!(desk.handle(), None, "nor does it open");
}

#[gpui::test]
fn what_needs_a_page_opens_it_in_the_main_window(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let mut log = desk.open();
    log.update(|window, _| window.activate_window());
    type Press = fn(&mut Window, &mut App);
    let presses: [(Press, Route); 3] = [
        (
            |window, cx| app::go_to(Route::QuadrantId, window, cx),
            Route::QuadrantId,
        ),
        (
            |window, cx| app::go_to_instance(ID.into(), EntryTab::Log, window, cx),
            Route::Modpacks,
        ),
        (
            |window, cx| {
                app::go_to(Route::Settings, window, cx);
                window.activate_window();
                app::go_to_modpack("Alpha".into(), window, cx);
            },
            Route::Modpacks,
        ),
    ];
    for (press, route) in presses {
        log.update(|window, _| window.activate_window());
        log.update(press);
        log.run_until_parked();
        assert_eq!(desk.route(), route);
        assert!(desk.main.update(|window, _| window.is_window_active()));
        assert!(desk.handle().is_some());
    }
}

#[gpui::test]
fn a_crash_is_told_where_the_log_does_not_say_it(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let mut log = desk.open();
    let known =
        |cx: &mut VisualTestContext| cx.update(|_, cx| snackbar::view(cx).read(cx).history().len());
    log.update(|window, _| window.activate_window());
    let before = known(&mut desk.main);
    desk.main
        .update(|_, cx| game_crash::tell(ID.into(), ID.into(), cx));
    wait_for(&mut desk.main, "the crash in the panel", |cx| {
        known(cx) > before
    });
    assert_eq!(desk.main.update(|_, cx| snackbar::text(cx)), None);
    assert!(log.debug_bounds("snackbar-openTheLog").is_none());

    // Told in the main window, it leads to the log that is open already.
    let older = "[11:00:00] [main/INFO]: an older game";
    desk.leave_older(older);
    log.update(|_, cx| open_run(ID.into(), OLDER.into(), cx));
    desk.waits_for_copy(&mut log, older);
    desk.main.update(|window, cx| {
        window.activate_window();
        game_crash::tell(ID.into(), ID.into(), cx);
    });
    wait_for(&mut desk.main, "the message", |cx| {
        cx.debug_bounds("snackbar-openTheLog").is_some()
    });
    click(&mut desk.main, "snackbar-openTheLog");
    log.run_until_parked();
    assert!(log.update(|window, _| window.is_window_active()));
    assert_eq!(desk.route(), Route::Settings);
    desk.waits_for_copy(&mut log, LOG);
}

#[gpui::test]
fn an_older_log_opens_in_the_window_too(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let older = "[11:00:00] [main/INFO]: an older game";
    desk.leave_older(older);
    desk.main
        .update(|_, cx| open_run(ID.into(), OLDER.into(), cx));
    let mut log = desk.open();
    desk.waits_for_copy(&mut log, older);
    // In the one that is open too.
    log.update(|_, cx| open_run(ID.into(), LAST_RUN.into(), cx));
    desk.waits_for_copy(&mut log, LOG);
}

#[gpui::test]
fn the_keyboard_is_at_the_lines_first(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let mut log = desk.open();
    log.update(|window, _| window.activate_window());
    log.simulate_keystrokes("secondary-a secondary-c");
    assert_eq!(desk.copied(), LOG);
}

#[gpui::test]
fn a_larger_ui_has_a_larger_window(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let mut log = desk.open();
    log.simulate_resize(MIN_SIZE);
    log.update(|window, _| window.remove_window());
    let sizes_at = |ui_scale, desk: &mut Desk| {
        desk.main.update(|_, cx| {
            cx.set_global(Prefs {
                ui_scale,
                ..Prefs::global(cx).clone()
            });
            sizes(cx)
        })
    };
    assert_eq!(sizes_at(80, &mut desk), (SIZE, MIN_SIZE));
    assert_eq!(sizes_at(100, &mut desk), (SIZE, MIN_SIZE));
    let (size, least) = sizes_at(150, &mut desk);
    assert_eq!(least, MIN_SIZE.map(|side| side * 1.5));
    // The screen is 1920 by 1080.
    assert_eq!(size, gpui::size(px(1440.), px(864.)));
    let mut log = desk.open();
    let bounds = log.update(|window, _| window.window_bounds().get_bounds());
    assert_eq!(bounds.size, least, "it was smaller when it was closed");
}

#[gpui::test]
fn a_message_shows_in_the_window_that_was_used_last(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let mut log = desk.open();
    let says = |nth: usize, active: &mut VisualTestContext, other: &mut VisualTestContext| {
        active.update(|window, _| window.activate_window());
        active.run_until_parked();
        active.update(|_, cx| snackbar::show(cx, SnackbarKind::Success, "Done"));
        active.run_until_parked();
        let clear = format!("snackbar-clear-{nth}").leak() as &'static str;
        assert!(active.debug_bounds(clear).is_some());
        assert!(other.debug_bounds(clear).is_none());
        click(active, clear);
        test_app::at_rest(active);
    };
    says(1, &mut log, &mut desk.main);
    let mut main = desk.main.clone();
    says(1, &mut main, &mut log);
    log.update(|window, _| window.remove_window());
    desk.main.run_until_parked();
    desk.main
        .update(|_, cx| snackbar::show(cx, SnackbarKind::Success, "Said still"));
    assert_eq!(
        desk.main.update(|_, cx| snackbar::text(cx)),
        Some("Said still".into())
    );
}

#[gpui::test]
fn a_game_that_starts_opens_the_window_where_that_is_wanted(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let host = desk.main.update(|_, cx| Backend::global(cx).host());
    host.set_config_value("launcherOpenLog", true.into())
        .unwrap();
    let quit = serde_json::to_value(WhilePlaying::Quit).unwrap();
    host.set_config_value("launcherWhilePlaying", quit).unwrap();
    desk.report(started());
    wait_for(&mut desk.main, "the window", |cx| {
        cx.update(|_, cx| cx.windows().len()) == 2
    });
    assert_eq!(
        desk.route(),
        Route::Settings,
        "the main window stays as it is"
    );
}

/// Everything on the bar can be pressed in the smallest window, in every
/// language and theme.
#[cfg(target_os = "linux")]
#[test]
fn the_smallest_window_has_room_for_the_whole_bar() {
    test_app::at_every_size(|locale, _| {
        let mut cx = test_app::with_real_text();
        let mut desk = Desk::new(&mut cx);
        let mut log = desk.open();
        log.simulate_resize(MIN_SIZE);
        test_app::at_rest(&mut log);
        for part in [
            "search-log",
            "log-errors",
            "share-log",
            "copy-log",
            "log-menu",
        ] {
            let bounds = log.debug_bounds(part).expect(part);
            assert!(bounds.right() <= MIN_SIZE.width, "{part} in {locale:?}");
            assert!(bounds.left() >= px(0.));
        }
        let lines = log.debug_bounds("log-lines").unwrap();
        assert!(lines.size.height >= px(60.), "{locale:?}: {lines:?}");
    });
}
