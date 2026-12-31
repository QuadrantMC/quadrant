use std::time::Instant;

use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

use quadrant_core::models::LogLevel;

use super::*;
use crate::test_app::{open_showing, wait_for};

fn line(level: LogLevel, text: impl Into<String>) -> LogLine {
    LogLine {
        level: Some(level),
        text: text.into(),
    }
}

fn numbered(count: usize) -> Vec<LogLine> {
    (0..count)
        .map(|at| match at % 10 {
            0 => line(LogLevel::Error, format!("bad {at}")),
            _ => line(LogLevel::Info, format!("line {at}")),
        })
        .collect()
}

/// A window with nothing but this log in it.
fn open(
    lines: Vec<LogLine>,
    dir: &std::path::Path,
    cx: &mut TestAppContext,
) -> (Entity<LogText>, VisualTestContext) {
    let (log, cx) = open_showing(&["launcher"], dir, cx, |_, cx| {
        let mut log = LogText::new(cx);
        log.show(lines, cx);
        log
    });
    cx.run_until_parked();
    (log, cx)
}

/// The middle of the left edge of a line that is on the screen.
fn start_of(log: &Entity<LogText>, number: u64, cx: &mut VisualTestContext) -> Point<Pixels> {
    cx.update(|_, cx| {
        let drawn = log.read(cx).drawn.borrow();
        let line = drawn.iter().find(|line| line.line == number);
        let bounds = line.expect("the line is on the screen").bounds;
        point(bounds.left() + px(0.5), bounds.center().y)
    })
}

fn on_screen(log: &Entity<LogText>, cx: &mut VisualTestContext) -> Vec<u64> {
    cx.update(|_, cx| {
        let drawn = log.read(cx).drawn.borrow();
        let mut lines: Vec<_> = drawn.iter().map(|line| line.line).collect();
        lines.sort();
        lines
    })
}

fn drag(from: Point<Pixels>, to: Point<Pixels>, cx: &mut VisualTestContext) {
    let none = Modifiers::default();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
}

fn copied(cx: &mut VisualTestContext) -> String {
    let copy = if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    };
    cx.write_to_clipboard(ClipboardItem::new_string("nothing".to_string()));
    cx.simulate_keystrokes(copy);
    cx.read_from_clipboard().unwrap().text().unwrap()
}

#[gpui::test]
fn a_part_is_selected_with_the_mouse_and_copied(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (log, cx) = &mut open(numbered(8), dir.path(), cx);
    let (from, to) = (start_of(log, 2, cx), start_of(log, 4, cx));
    drag(from, to, cx);
    assert_eq!(copied(cx), "line 2\nline 3\n");
    // Upwards it is the same.
    drag(to, from, cx);
    assert_eq!(copied(cx), "line 2\nline 3\n");
    // A click takes it away, and one with Shift stretches it.
    cx.simulate_click(from, Modifiers::default());
    assert_eq!(copied(cx), "nothing");
    let end = start_of(log, 5, cx);
    cx.simulate_click(end, Modifiers::shift());
    assert_eq!(copied(cx), "line 2\nline 3\nline 4\n");
    // Past the end of a line and below the last one is the end of the text.
    let last = start_of(log, 7, cx);
    drag(last, last + point(px(300.), px(200.)), cx);
    assert_eq!(copied(cx), "line 7");
}

#[gpui::test]
fn a_part_is_selected_with_the_keyboard(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (log, cx) = &mut open(numbered(8), dir.path(), cx);
    let start = start_of(log, 1, cx);
    cx.simulate_click(start, Modifiers::default());
    cx.simulate_keystrokes("shift-down shift-right shift-right");
    assert_eq!(copied(cx), "line 1\nli");
    cx.simulate_keystrokes("shift-left shift-end");
    assert_eq!(copied(cx), "line 1\nline 2");
    cx.simulate_keystrokes("escape");
    assert_eq!(copied(cx), "nothing");
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    assert!(copied(cx).starts_with("bad 0\nline 1") && copied(cx).ends_with("line 7"));
}

#[gpui::test]
fn dragging_past_the_edge_moves_the_log(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (log, cx) = &mut open(numbered(3000), dir.path(), cx);
    let first = on_screen(log, cx)[0];
    let from = start_of(log, first + 3, cx);
    let none = Modifiers::default();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(point(from.x, px(-60.)), MouseButton::Left, none);
    wait_for(cx, "the log to move", |cx| {
        cx.executor().advance_clock(DRAG_EVERY);
        cx.update(|_, cx| log.read(cx).lines.selected().unwrap().start.line) + 100 < first
    });
    cx.simulate_mouse_up(point(from.x, px(-60.)), MouseButton::Left, none);
    // What has scrolled away is copied as well.
    assert!(copied(cx).lines().count() > 100);
    assert!(copied(cx).ends_with(&format!("line {}\n", first + 2)));
    let before = on_screen(log, cx);
    cx.executor().advance_clock(DRAG_EVERY * 5);
    cx.run_until_parked();
    assert_eq!(on_screen(log, cx), before);
}

#[gpui::test]
fn new_lines_leave_a_selection_where_it_is(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (log, cx) = &mut open(numbered(5000), dir.path(), cx);
    let add = |count, cx: &mut VisualTestContext| {
        log.update(cx, |log, cx| log.add(&numbered(count), cx));
        cx.run_until_parked();
    };
    add(5, cx);
    assert_eq!(on_screen(log, cx).last(), Some(&5004));

    let lines = on_screen(log, cx);
    let line = lines[lines.len() / 2];
    let (from, to) = (start_of(log, line, cx), start_of(log, line + 1, cx));
    drag(from, to, cx);
    let text = copied(cx);
    add(700, cx);
    assert_eq!(start_of(log, line, cx), from);
    assert_eq!(copied(cx), text);
    assert!(!cx.update(|_, cx| log.read(cx).is_following()));
    // It was only held.
    cx.simulate_keystrokes("escape");
    assert_eq!(on_screen(log, cx).last(), Some(&5704));

    // But who has scrolled up in the meantime wants to stay there.
    let line = on_screen(log, cx)[1];
    let from = start_of(log, line, cx);
    drag(from, from + point(px(200.), px(0.)), cx);
    cx.simulate_keystrokes("pageup escape");
    add(5, cx);
    assert!(!on_screen(log, cx).contains(&5709));
    log.update(cx, |log, cx| log.follow(cx));
    cx.run_until_parked();
    assert_eq!(on_screen(log, cx).last(), Some(&5709));
}

#[gpui::test]
fn pages_and_matches_far_away_come_onto_the_screen(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (log, cx) = &mut open(numbered(4000), dir.path(), cx);
    let lines = on_screen(log, cx);
    let second = start_of(log, lines[1], cx);
    cx.simulate_click(second, Modifiers::default());
    cx.simulate_keystrokes("pageup");
    let above = on_screen(log, cx);
    assert!(
        above[0] < lines[0] && above.last().unwrap() + 1 >= lines[0],
        "{above:?} {lines:?}"
    );
    cx.simulate_keystrokes("home");
    assert_eq!(on_screen(log, cx)[0], 0);

    log.update(cx, |log, cx| {
        log.search("LINE 2345", cx);
        log.go_to_match(true, cx);
        assert_eq!(log.matches(), Some((1, 1)));
    });
    cx.run_until_parked();
    assert!(on_screen(log, cx).contains(&2345));
    let more = |cx: &mut VisualTestContext| {
        log.update(cx, |log, cx| log.add(&[line(LogLevel::Info, "more")], cx));
        cx.run_until_parked();
    };
    more(cx);
    assert!(on_screen(log, cx).contains(&2345));
    log.update(cx, |log, cx| log.follow(cx));
    more(cx);
    more(cx);
    assert_eq!(on_screen(log, cx).last(), Some(&4002));
    log.update(cx, |log, cx| {
        log.search("", cx);
        log.show_errors_only(true, cx);
        assert_eq!(log.matches(), None);
    });
    cx.run_until_parked();
    let errors = on_screen(log, cx);
    assert_eq!(errors.last(), Some(&3990));
    assert!(errors.iter().all(|line| line % 10 == 0));
}

/// What is copied by the entry `name` of the menu at `at`.
fn chosen(at: Point<Pixels>, name: &'static str, cx: &mut VisualTestContext) -> String {
    let none = Modifiers::default();
    cx.simulate_mouse_move(at, None, none);
    cx.simulate_mouse_down(at, MouseButton::Right, none);
    cx.simulate_mouse_up(at, MouseButton::Right, none);
    let entry = cx.debug_bounds(name).expect(name).center();
    cx.simulate_click(entry, none);
    cx.read_from_clipboard().unwrap().text().unwrap()
}

#[gpui::test]
fn the_menu_copies_from_the_line_it_was_opened_on(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (log, cx) = &mut open(numbered(8), dir.path(), cx);
    let (second, fifth) = (start_of(log, 2, cx), start_of(log, 5, cx));
    assert_eq!(chosen(fifth, "copy-log-line", cx), "line 5");
    assert_eq!(
        chosen(fifth, "copy-log-from-here", cx),
        "line 5\nline 6\nline 7"
    );
    assert!(chosen(fifth, "copy-whole-log", cx).starts_with("bad 0\n"));
    drag(second, fifth, cx);
    // Elsewhere too, since the menu says what it copies.
    assert_eq!(
        chosen(fifth + point(px(0.), px(20.)), "copy-selection", cx),
        "line 2\nline 3\nline 4\n"
    );
}

#[gpui::test]
fn long_and_empty_lines_are_drawn_and_copied(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let long = "я".repeat(200_000);
    let lines = vec![
        line(LogLevel::Info, long.clone()),
        line(LogLevel::Info, ""),
        line(LogLevel::Info, "end"),
    ];
    let (log, cx) = &mut open(lines, dir.path(), cx);
    let end = start_of(log, 2, cx);
    assert!(start_of(log, 1, cx).y < end.y);
    cx.simulate_click(end, Modifiers::default());
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "shift-cmd-up"
    } else {
        "shift-ctrl-up"
    });
    assert!(copied(cx) == long + "\n\n");

    // A press between two frames, when the lines on the screen are gone.
    log.update(cx, |log, cx| {
        log.show(numbered(1), cx);
        assert!(
            log.place_at(end - point(px(0.), px(200.)), Find::Nearest)
                .is_some()
        );
    });
}

/// How long a frame takes with a log of 5,000 lines, and what is done to all of
/// them at once.
#[gpui::test]
#[ignore = "only prints times"]
fn a_full_log_is_fast(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for count in [5_000, 250_000] {
        let lines = (0..count).map(|at| {
            let text = format!(
                "[12:01:07] [Render thread/INFO] [net.irisshaders.iris/]: Loaded {at} of the shader"
            );
            line(LogLevel::Info, text)
        });
        let (log, cx) = &mut open(lines.collect(), dir.path(), cx);
        let mut time = |what: &str, each: &mut dyn FnMut(&mut VisualTestContext)| {
            const TIMES: u32 = 50;
            let started = Instant::now();
            for _ in 0..TIMES {
                each(cx);
            }
            println!("{count} lines, {what}: {:?}", started.elapsed() / TIMES);
        };
        let frame = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
        };
        time("a frame", &mut |cx| frame(cx));
        time("20 new lines and a frame", &mut |cx| {
            log.update(cx, |log, cx| log.add(&numbered(20), cx));
            frame(cx);
        });
        time("a search and a frame", &mut |cx| {
            log.update(cx, |log, cx| log.search("iris", cx));
            frame(cx);
        });
        time("only errors and back", &mut |cx| {
            log.update(cx, |log, cx| {
                log.show_errors_only(true, cx);
                log.show_errors_only(false, cx);
            });
            frame(cx);
        });
        time("all selected, and a frame", &mut |cx| {
            log.update(cx, |log, cx| {
                log.lines.select_all();
                cx.notify();
            });
            frame(cx);
        });
        time("all copied", &mut |cx| {
            log.update(cx, |log, _| log.lines.selected_text().unwrap().len());
        });
    }
}
