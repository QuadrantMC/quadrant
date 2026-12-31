use chrono::{DateTime, Local, TimeDelta, TimeZone as _, Utc};
use gpui::{ClipboardEntry, TestAppContext};
use gpui_component::WindowExt as _;

use super::*;
use crate::{
    pages::entry_tabs::{samples, tests},
    test_app::{self, press_keys, wait_for},
};

type Tab = tests::Tab<Screenshots>;

/// Noon so many days ago, so that no time zone moves it to another day.
fn noon(days: i64) -> DateTime<Utc> {
    let noon = Local::now().date_naive().and_hms_opt(12, 0, 0).unwrap();
    let noon = Local.from_local_datetime(&noon).earliest().unwrap();
    noon.to_utc() - TimeDelta::days(days)
}

/// The tab over pictures from these times.
fn open(cx: &mut TestAppContext, taken: &[DateTime<Utc>]) -> Tab {
    let mut tab = Tab::open(
        cx,
        |game| {
            for (seed, at) in taken.iter().enumerate() {
                samples::take(game, *at, seed as u32).unwrap();
            }
        },
        Screenshots::new,
    );
    tab.wait_until_shown("screenshots-folder");
    tab
}

impl Tab {
    fn count(&mut self) -> usize {
        self.view.update(&mut self.cx, |view, _| view.all().count())
    }

    /// Opens the picture at this place, as a click on it does.
    fn open_picture(&mut self, at: usize) {
        self.cx.update(|window, cx| {
            let name = self.view.read(cx).all().nth(at).unwrap().file_name.clone();
            Viewer::open(&self.view, name, window, cx);
        });
        self.wait_until_shown("picture-facts");
    }

    fn is_viewing(&mut self) -> bool {
        self.cx.update(|window, cx| window.has_active_dialog(cx))
    }
}

#[gpui::test]
fn a_game_without_pictures_says_how_to_take_one(cx: &mut TestAppContext) {
    let mut tab = open(cx, &[]);
    let rows = tab.view.update(&mut tab.cx, |view, _| view.rows.clone());
    assert_eq!(rows, [Row::Nothing]);
}

#[gpui::test]
fn pictures_are_listed_by_day_as_wide_as_there_is_room(cx: &mut TestAppContext) {
    let minutes = |minutes| noon(0) + TimeDelta::minutes(minutes);
    let taken = [minutes(0), minutes(1), minutes(2), minutes(3), noon(3)];
    let mut tab = open(cx, &taken);
    let shown = |tab: &mut Tab, width: f32| {
        tab.cx.simulate_resize(gpui::size(px(width), px(600.)));
        test_app::at_rest(&mut tab.cx);
        tab.view.update(&mut tab.cx, |view, _| view.rows.clone())
    };
    let pictures = |day, of_day| Row::Pictures { day, of_day };
    assert_eq!(
        shown(&mut tab, 700.),
        [
            Row::Day(0),
            pictures(0, 0..3),
            pictures(0, 3..4),
            Row::Day(1),
            pictures(1, 0..1),
        ]
    );
    let wide = shown(&mut tab, 1100.);
    assert_eq!(wide[1], pictures(0, 0..4));
}

#[gpui::test]
fn the_keyboard_goes_through_the_pictures(cx: &mut TestAppContext) {
    let mut tab = open(cx, &[noon(0), noon(1), noon(2)]);
    tab.open_picture(0);
    assert!(!tab.shows("previous-picture") && tab.shows("next-picture"));
    press_keys("right", &mut tab.cx);
    assert!(tab.shows("previous-picture"));
    press_keys("right right right", &mut tab.cx);
    assert!(!tab.shows("next-picture"), "it stops at the last one");
    press_keys("left", &mut tab.cx);
    assert!(tab.shows("next-picture"));
    press_keys("escape", &mut tab.cx);
    assert!(!tab.is_viewing());
}

#[gpui::test]
fn a_deleted_picture_comes_back_with_undo(cx: &mut TestAppContext) {
    let mut tab = open(cx, &[noon(0), noon(1)]);
    tab.open_picture(0);
    tab.click("delete-picture");
    assert!(!tab.is_viewing(), "Undo would be under it");
    let count = |tab: &mut Tab, count| {
        wait_for(&mut tab.cx, "the pictures", |cx| {
            tab.view.update(cx, |view, _| view.all().count() == count)
        });
    };
    count(&mut tab, 1);
    tab.click("snackbar-offer");
    count(&mut tab, 2);
}

#[gpui::test]
fn the_viewer_closes_when_its_picture_is_gone(cx: &mut TestAppContext) {
    let mut tab = open(cx, &[noon(0)]);
    tab.open_picture(0);
    std::fs::remove_dir_all(tab.game.join("screenshots")).unwrap();
    tab.view.update(&mut tab.cx, |view, cx| view.revalidate(cx));
    wait_for(&mut tab.cx, "it to close", |cx| {
        cx.update(|window, cx| !window.has_active_dialog(cx))
    });
}

#[gpui::test]
fn a_picture_is_copied(cx: &mut TestAppContext) {
    let mut tab = open(cx, &[noon(0)]);
    tab.open_picture(0);
    tab.click("copy-picture");
    let copied = |cx: &mut gpui::VisualTestContext| {
        let item = cx.read_from_clipboard()?;
        let entry = item.entries().first()?;
        matches!(entry, ClipboardEntry::Image(_)).then_some(())
    };
    wait_for(&mut tab.cx, "the picture", |cx| copied(cx).is_some());
}

#[gpui::test]
fn of_many_pictures_only_those_on_screen_are_read(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let one = samples::take(dir.path(), noon(0), 1).unwrap();
    let one = dir.path().join("screenshots").join(one);
    let mut tab = Tab::open(
        cx,
        |game| {
            let folder = game.join("screenshots");
            std::fs::create_dir_all(&folder).unwrap();
            for ix in 0..500 {
                let name = format!("2025-01-01_12.{:02}.{:02}.png", ix / 60, ix % 60);
                std::fs::copy(&one, folder.join(name)).unwrap();
            }
        },
        Screenshots::new,
    );
    wait_for(&mut tab.cx, "some pictures", |cx| {
        tab.view
            .update(cx, |view, cx| view.pictures.read(cx).count() > 6)
    });
    assert_eq!(tab.count(), 500);
    std::thread::sleep(std::time::Duration::from_millis(200));
    test_app::at_rest(&mut tab.cx);
    let read = tab
        .view
        .update(&mut tab.cx, |view, cx| view.pictures.read(cx).count());
    assert!(read < 60, "{read} pictures");
}
