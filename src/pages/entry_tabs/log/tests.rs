//! The tab over the files of games, as a user has it. What a game prints now
//! is told by the events that the host would send.

use std::time::{Duration, SystemTime};

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use gpui_component::WindowExt as _;
use httpmock::{
    Method::{DELETE, POST},
    Mock,
};
use quadrant_core::{
    events::{GameEnd, HostEvent, InstanceChange, InstanceEvent, PlayingAs, RunningGame},
    launcher::logs,
};
use quadrant_host::QuadrantHost;
use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::{
    events,
    ops::InFlight,
    snackbar,
    test_app::{self, click, leave_game, make_survival, press_keys, stand_in},
};

const ID: &str = "Survival";
const LOG: &str = "\
[12:00:00] [main/INFO]: Loading Minecraft
[12:00:01] [main/ERROR]: a sound is missing
\tat a.B.c(B.java:1)
[12:00:02] [main/INFO]: a sound is played";
const REPORT: &str = "\
---- Minecraft Crash Report ----
Description: Rendering overlay

java.lang.IllegalStateException: a shader failed
\tat net.minecraft.A.b(A.java:1)";

struct App {
    _dir: TempDir,
    tab: Entity<LogTab>,
    cx: VisualTestContext,
}

impl App {
    /// The tab of an instance whose files `leave` left.
    fn open(cx: &mut TestAppContext, leave: impl FnOnce(&QuadrantHost)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (tab, mut cx) = test_app::open_showing(&["launcher"], dir.path(), cx, |window, cx| {
            let host = Backend::global(cx).host();
            make_survival(&host);
            leave(&host);
            LogTab::new(ID.to_string(), window, cx)
        });
        cx.update(|window, cx| {
            window.activate_window();
            Instances::changed(cx);
        });
        cx.simulate_resize(size(px(1082.), px(660.)));
        let mut app = Self { _dir: dir, tab, cx };
        app.wait("the instance and its runs", |app| {
            let is_known = app
                .cx
                .update(|_, cx| Instances::global(cx).read(cx).is_ready());
            is_known
                && app.tab.read_with(&app.cx, |tab, _| {
                    let is_read = matches!(tab.lines, Loadable::Ready(_)) || tab.shown.is_none();
                    is_read && !matches!(tab.runs, Loadable::Loading)
                })
        });
        // What arrives while the runs are picked from would move the choice.
        app.wait("every answer", |app| test_app::has_answers(&mut app.cx));
        test_app::at_rest(&mut app.cx);
        app
    }

    #[track_caller]
    fn wait(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        for _ in 0..400 {
            self.cx.run_until_parked();
            if done(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("timed out waiting for {what}");
    }

    fn shows(&mut self, part: &'static str) -> bool {
        self.cx.run_until_parked();
        self.cx.debug_bounds(part).is_some()
    }

    #[track_caller]
    fn click(&mut self, part: &'static str) {
        click(&mut self.cx, part);
    }

    #[track_caller]
    fn choose(&mut self, item: &'static str) {
        self.click("log-menu");
        self.click(item);
    }

    /// Confirms the dialog, which waits for the text first.
    #[track_caller]
    fn share(&mut self) {
        self.wait("the text to be ready", |app| {
            if app.shows("confirm") {
                app.click("confirm");
            }
            let is_sent = |op: &op::Op| matches!(op, op::Op::Share { .. });
            app.cx.update(|_, cx| {
                InFlight::<op::Op>::is_any(cx, is_sent) || snackbar::text(cx).is_some()
            })
        });
    }

    fn report(&mut self, change: InstanceChange) {
        let instance = ID.to_string();
        let event = HostEvent::Instance(InstanceEvent { instance, change });
        events::report(event, &mut self.cx);
    }

    fn prints(&mut self, text: &str) {
        self.report(InstanceChange::Printed(logs::lines(text).into()));
    }

    fn copied(&mut self) -> String {
        self.cx.run_until_parked();
        let copied = self.cx.read_from_clipboard();
        copied.and_then(|copied| copied.text()).unwrap_or_default()
    }

    /// The whole log that is on show.
    fn log(&mut self) -> String {
        let tab = self.tab.clone();
        self.cx.update(|_, cx| {
            let text = tab.read(cx).text.clone();
            text.update(cx, |text, cx| text.copy_all(cx));
        });
        self.copied()
    }

    fn matches(&self) -> Option<(usize, usize)> {
        self.tab
            .read_with(&self.cx, |tab, cx| tab.text.read(cx).matches())
    }

    #[track_caller]
    fn is_told(&mut self, text: &str) {
        let mut told = None;
        self.wait("a message", |app| {
            told = app.cx.update(|_, cx| snackbar::text(cx));
            told.is_some()
        });
        assert!(told.as_ref().unwrap().contains(text), "{told:?}");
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

fn ended(exit_code: i32) -> InstanceChange {
    InstanceChange::Ended(GameEnd {
        exit_code: Some(exit_code),
        stopped: false,
        crash_report: None,
        seconds_played: 60,
    })
}

/// A tab is as wide as four spaces.
fn shown(text: &str) -> String {
    text.replace('\t', "    ")
}

fn lines(text: &str) -> Vec<LogLine> {
    logs::lines(text)
}

/// The site takes a log with `content` as `id`, and deletes it.
fn site(id: &str, content: &str) -> (Mock<'static>, Mock<'static>) {
    let taken = stand_in().mock(|when, then| {
        when.method(POST).path("/log").body_includes(content);
        then.status(200).json_body(json!({
            "success": true, "id": id, "token": format!("{id}token"), "expires": 1_900_000_000,
        }));
    });
    let deleted = stand_in().mock(|when, then| {
        when.method(DELETE)
            .path(format!("/log/{id}"))
            .header("authorization", format!("Bearer {id}token"));
        then.status(200).json_body(json!({"success": true}));
    });
    (taken, deleted)
}

#[test]
fn what_was_read_already_is_not_added_twice() {
    let added = |before: &str, newer: &str| {
        let mut all = lines(before);
        append(&mut all, &lines(newer));
        let texts: Vec<_> = all.into_iter().map(|line| line.text).collect();
        texts.join(" ")
    };
    assert_eq!(added("a\nb\nc", "b\nc\nd"), "a b c d");
    assert_eq!(added("a\nb", "a\nb"), "a b");
    assert_eq!(added("a\nb", "c"), "a b c");
    assert_eq!(added("a", ""), "a");
}

#[gpui::test]
fn the_lines_of_a_game_come_as_it_prints_them(cx: &mut TestAppContext) {
    let mut app = App::open(cx, |_| {});
    assert!(app.shows("no-log"));
    app.report(started());
    let host = app.cx.update(|_, cx| Backend::global(cx).host());
    // The host writes down what it tells, and the log may be read at any time.
    leave_game(&host, ID, "a\nb", None);
    app.prints("a\nb");
    app.wait("the first lines", |app| app.log() == "a\nb");
    leave_game(&host, ID, "a\nb\nc", None);
    app.prints("c");
    app.wait("the next line", |app| app.log() == "a\nb\nc");
    assert!(!app.shows("no-log"));

    // Another instance's lines stay out.
    let event = HostEvent::Instance(InstanceEvent {
        instance: "Other".to_string(),
        change: InstanceChange::Printed(lines("d").into()),
    });
    events::report(event, &mut app.cx);
    assert_eq!(app.log(), "a\nb\nc");
}

#[gpui::test]
fn an_older_run_stays_open_until_a_game_starts(cx: &mut TestAppContext) {
    let mut app = App::open(cx, |host| {
        let game = leave_game(host, ID, LOG, None);
        std::fs::create_dir_all(game.join("logs")).unwrap();
        let older = game.join("logs/2020-01-02-1.log");
        std::fs::write(&older, "[10:00:00] [main/INFO]: old").unwrap();
        let day = Duration::from_secs(86400);
        let file = std::fs::File::options().append(true).open(older).unwrap();
        file.set_modified(SystemTime::now() - day).unwrap();
    });
    assert_eq!(app.log(), shown(LOG));
    // By the keyboard alone, as every part of the tab.
    press_keys("tab enter", &mut app.cx);
    press_keys("down enter", &mut app.cx);
    app.wait("the older run", |app| app.log().contains("old"));
    app.prints("a new line of the game");
    assert_eq!(app.log(), "[10:00:00] [main/INFO]: old");

    app.report(started());
    app.wait("the new game", |app| {
        app.tab.read_with(&app.cx, |tab, _| {
            tab.shown.as_deref() == Some(LAST_RUN) && matches!(tab.lines, Loadable::Ready(_))
        })
    });
}

#[gpui::test]
fn a_log_is_searched_and_narrowed_to_its_errors(cx: &mut TestAppContext) {
    let mut app = App::open(cx, |host| {
        leave_game(host, ID, LOG, None);
    });
    let tab = app.tab.clone();
    app.cx.update(|window, cx| {
        tab.update(cx, |tab, cx| tab.focus_search(window, cx));
    });
    app.cx.simulate_input("sound");
    assert_eq!(app.matches().map(|(_, count)| count), Some(2));
    press_keys("enter", &mut app.cx);
    let first = app.matches().unwrap().0;
    press_keys("enter", &mut app.cx);
    assert_ne!(app.matches().unwrap().0, first);
    press_keys("shift-enter", &mut app.cx);
    assert_eq!(app.matches().unwrap().0, first);
    app.click("match-next");
    assert_ne!(app.matches().unwrap().0, first);

    app.click("log-errors");
    assert_eq!(app.matches().map(|(_, count)| count), Some(1));
    press_keys("escape", &mut app.cx);
    app.click("log-errors");
    assert!(app.shows("log-lines"));
}

#[gpui::test]
fn a_log_without_errors_says_so(cx: &mut TestAppContext) {
    let mut app = App::open(cx, |host| {
        leave_game(host, ID, "[12:00:00] [main/INFO]: a", None);
    });
    let tab = app.tab.clone();
    app.cx.update(|window, cx| {
        tab.update(cx, |tab, cx| tab.focus_search(window, cx));
    });
    press_keys("tab", &mut app.cx);
    press_keys("enter", &mut app.cx);
    assert!(app.shows("no-errors"), "the keyboard reaches the button");
    app.prints("[12:00:01] [main/ERROR]: b");
    assert!(!app.shows("no-errors"));
}

#[gpui::test]
fn a_crash_says_why_and_leads_to_its_report(cx: &mut TestAppContext) {
    let mut app = App::open(cx, |host| {
        leave_game(host, ID, LOG, Some(REPORT));
    });
    app.wait("the note", |app| app.shows("open-report"));
    app.click("open-report");
    app.wait("the report", |app| app.log() == shown(REPORT));
    app.click("log-errors");
    assert!(app.shows("log-lines"), "a report isn't narrowed to errors");
    assert!(app.shows("crash-note"), "the report is of the same crash");
    assert!(!app.shows("open-report"), "it is on show");
}

#[gpui::test]
fn a_game_that_fails_without_a_report_has_crashed_too(cx: &mut TestAppContext) {
    let mut app = App::open(cx, |host| {
        leave_game(host, ID, LOG, None);
    });
    assert!(!app.shows("crash-note"));
    app.report(started());
    app.report(ended(0));
    assert!(!app.shows("crash-note"));
    app.report(ended(1));
    app.wait("the note", |app| app.shows("crash-note"));
}

#[gpui::test]
fn a_log_that_cannot_be_read_is_tried_again(cx: &mut TestAppContext) {
    let mut app = App::open(cx, |host| {
        leave_game(host, ID, LOG, None);
    });
    let tab = app.tab.clone();
    tab.update(&mut app.cx, |tab, cx| {
        tab.show("gone.log".to_string(), cx);
        tab.runs = Loadable::Loading;
    });
    app.wait("the failure", |app| app.shows("log-again"));
    app.click("log-again");
    // It isn't among the runs, so the first one is opened.
    app.wait("the last run", |app| app.log() == shown(LOG));
}

#[gpui::test]
fn a_log_is_shared_after_a_look_and_can_be_taken_back(cx: &mut TestAppContext) {
    let (taken, deleted) = site("abc", "shared from the tab");
    let log = "[12:00:00] [main/INFO]: shared from the tab";
    let mut app = App::open(cx, |host| {
        leave_game(host, ID, log, Some(REPORT));
    });
    app.click("share-log");
    app.click("see-sent");
    app.wait("the preview", |app| app.shows("log-lines"));
    assert!(app.shows("share-preview") && app.shows("share-report"));
    assert_eq!(taken.calls(), 0, "nothing is sent for a preview");
    app.share();
    app.is_told("mclo.gs/abc");
    assert_eq!(app.copied(), "https://mclo.gs/abc");
    app.wait("the dialog to go", |app| {
        app.cx.update(|window, cx| !window.has_active_dialog(cx))
    });

    app.choose("menu-shared-logs");
    app.click("copy-shared-abc");
    assert_eq!(app.copied(), "https://mclo.gs/abc");
    app.click("delete-shared-abc");
    assert_eq!(deleted.calls(), 0, "it asks first");
    app.click("confirm");
    app.wait("it to go from the list", |app| {
        !app.shows("delete-shared-abc")
    });
    assert_eq!((taken.calls(), deleted.calls()), (1, 1));
}

#[gpui::test]
fn the_message_of_a_shared_log_takes_it_back(cx: &mut TestAppContext) {
    let (_, deleted) = site("def", "shared by mistake");
    let mut app = App::open(cx, |host| {
        leave_game(host, ID, "[12:00:00] [main/INFO]: shared by mistake", None);
    });
    app.click("share-log");
    assert!(!app.shows("share-report"), "there is none");
    app.share();
    app.is_told("mclo.gs/def");
    // The snackbar is the window's, which only the app draws.
    let asked = app
        .cx
        .update(|_, cx| InFlight::start(op::Op::Unshare("def".to_string()), cx));
    assert!(asked);
    app.wait("the site to be asked", |_| deleted.calls() == 1);
}

#[gpui::test]
fn the_button_copies_what_is_selected_or_else_the_log(cx: &mut TestAppContext) {
    let mut app = App::open(cx, |host| {
        leave_game(host, ID, LOG, None);
    });
    let log = LOG.replace('\t', "    ");
    let says_so =
        |app: &mut App| -> bool { app.tab.read_with(&app.cx, |tab, _| tab.copied.is_some()) };
    app.click("copy-log");
    assert_eq!(app.copied(), log);
    assert!(says_so(&mut app));
    app.cx.executor().advance_clock(COPIED);
    app.cx.run_until_parked();
    assert!(!says_so(&mut app));

    // Under the lines, so at the end of the last one.
    app.click("log-lines");
    press_keys("shift-home", &mut app.cx);
    app.click("copy-log");
    assert_eq!(app.copied(), LOG.lines().last().unwrap());
    press_keys("escape", &mut app.cx);
    app.click("copy-log");
    assert_eq!(app.copied(), log);
}

#[gpui::test]
fn a_recording_is_deleted_after_a_question(cx: &mut TestAppContext) {
    let mut app = App::open(cx, |host| {
        let game = leave_game(host, ID, LOG, None);
        let folder = game.with_file_name("run").join("recordings");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.jfr"), "recorded").unwrap();
    });
    let recording = |app: &App| {
        app.tab.read_with(&app.cx, |_, cx| {
            let host = Backend::global(cx).host();
            host.launcher().recordings(ID).unwrap().len()
        })
    };
    app.choose("menu-recordings");
    app.click("delete-recording-0");
    assert_eq!(recording(&app), 1);
    app.click("confirm");
    app.wait("the recording to go", |app| recording(app) == 0);
    app.wait("the row to go", |app| !app.shows("delete-recording-0"));
}

/// Everything of the bar is in one row in the window, in every language.
#[cfg(target_os = "linux")]
#[test]
fn the_bar_fits_every_window() {
    test_app::at_every_size(|locale, width: gpui::Pixels| {
        let mut cx = test_app::with_real_text();
        let mut app = App::open(&mut cx, |host| {
            leave_game(host, ID, LOG, Some(REPORT));
        });
        // The page has an edge on both sides.
        let width = width - px(76.);
        app.cx.simulate_resize(size(width, px(460.)));
        app.wait("the note", |app| app.shows("open-report"));
        test_app::at_rest(&mut app.cx);
        let parts = [
            "search-log",
            "log-errors",
            "share-log",
            "log-menu",
            "play-again",
        ];
        for part in parts {
            let bounds = app.cx.debug_bounds(part).expect(part);
            assert!(bounds.right() <= width, "{part} in {locale:?} at {width}");
        }
        let mut middle = |part| app.cx.debug_bounds(part).expect(part).center().y;
        let apart = (middle("log-menu") - middle("search-log")).abs();
        assert!(apart < px(4.), "two rows in {locale:?} at {width}");
        let lines = app.cx.debug_bounds("log-lines").expect("the log");
        assert!(
            lines.size.height >= px(100.),
            "the log has {} in {locale:?} at {width}",
            lines.size.height
        );
    });
}
