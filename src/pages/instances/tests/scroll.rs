//! All of an entry's page scrolls, whatever is open on it.

use gpui::{Pixels, Point, ScrollDelta, ScrollEvent, point};

use super::*;
use crate::test_app::{at_rest, leave_game};

impl App {
    /// "Pack" with 40 mods, open in a window that a few of them fill.
    fn with_many_mods(cx: &mut TestAppContext) -> Self {
        let mut app = App::open(cx);
        let mods = (0..40).map(|id| {
            json!({
                "id": format!("many-{id}"), "name": format!("Mod {id}"),
                "source": "ModSource.modRinth", "downloadUrl": "", "downloadCount": 0,
            })
        });
        app.has_pack_with("Pack", mods.collect());
        app.cx.simulate_resize(size(px(1082.), px(660.)));
        app.go("pack-0");
        app
    }

    /// "Survival", whose last game printed 400 lines, in such a window.
    fn with_long_log(cx: &mut TestAppContext) -> (Self, String) {
        let mut app = App::open(cx);
        let id = app.make("Survival", InstanceOptions::default());
        let lines = (0..400).map(|line| format!("[12:00:00] [main/INFO]: line {line}\n"));
        leave_game(&app.host(), &id, &lines.collect::<String>(), None);
        app.cx.simulate_resize(size(px(1082.), px(660.)));
        (app, id)
    }

    fn wheel(&mut self, down: f32) {
        self.wheel_at(point(px(500.), px(280.)), down);
    }

    fn wheel_at(&mut self, position: Point<Pixels>, down: f32) {
        self.cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(-down))),
            ..Default::default()
        });
        at_rest(&mut self.cx);
    }

    /// Where the top of `part` is, if it is on the screen.
    fn top(&mut self, part: &'static str) -> Option<Pixels> {
        at_rest(&mut self.cx);
        let bounds = self.cx.debug_bounds(part)?;
        (bounds.bottom() > px(0.)).then_some(bounds.top())
    }
}

#[gpui::test]
fn the_header_scrolls_away_with_the_mods(cx: &mut TestAppContext) {
    let mut app = App::with_many_mods(cx);
    let (header, tabs) = (app.top("entry-header"), app.top("tabMods"));
    app.wheel(50.);
    assert_eq!(app.top("entry-header"), header.map(|top| top - px(50.)));
    assert_eq!(app.top("tabMods"), tabs.map(|top| top - px(50.)));
    app.wheel(1000.);
    assert_eq!((app.top("entry-header"), app.top("tabMods")), (None, None));
    app.wheel(-5000.);
    assert_eq!(app.top("entry-header"), header);
}

#[gpui::test]
fn the_search_and_the_selection_stay_over_the_mods(cx: &mut TestAppContext) {
    let mut app = App::with_many_mods(cx);
    let search = app.top("add-mods").unwrap();
    app.wheel(1000.);
    let held = app.top("add-mods").unwrap();
    assert!(px(0.) < held && held < search, "{held:?}");
    app.wheel(-5000.);
    assert_eq!(app.top("add-mods"), Some(search));

    app.click("select");
    let bar = app.top("selection-bar").unwrap();
    app.wheel(1000.);
    assert_eq!(app.top("entry-header"), None);
    let held = app.top("selection-bar").unwrap();
    assert!(px(0.) < held && held < bar, "{held:?}");
    app.wheel(-5000.);
    assert_eq!(app.top("selection-bar"), Some(bar));

    app.press("escape");
    let page = app.page.clone();
    page.update_in(&mut app.cx, |page, window, cx| {
        page.focus_search(window, cx)
    });
    app.wheel(1000.);
    assert!(app.top("add-mods").is_some());
}

#[gpui::test]
fn the_next_tab_has_the_header_where_the_last_one_had_it(cx: &mut TestAppContext) {
    let (mut app, id) = App::with_long_log(cx);
    app.show(&id, Tab::GameSettings);
    app.wait_shown("game-settings");
    let header = app.top("entry-header").unwrap();
    app.wheel(60.);
    assert_eq!(app.top("entry-header"), Some(header - px(60.)));
    app.click("tabLog");
    app.wait_shown("log-lines");
    assert_eq!(app.top("entry-header"), Some(header - px(60.)));
    app.click("tabGameSettings");
    assert_eq!(app.top("entry-header"), Some(header - px(60.)));
}

#[gpui::test]
fn the_header_folds_away_over_the_log(cx: &mut TestAppContext) {
    let (mut app, id) = App::with_long_log(cx);
    app.show(&id, Tab::Log);
    app.wait_shown("log-lines");
    let header = app.top("entry-header").unwrap();
    let height = |app: &mut App| app.cx.debug_bounds("log-lines").unwrap().size.height;
    let before = height(&mut app);
    app.wheel(1000.);
    assert_eq!(app.top("entry-header"), None);
    assert!(height(&mut app) > before + px(100.), "the log has its room");
    let bar = app.top("search-log").unwrap();
    let page = app.cx.debug_bounds("entry-page").unwrap().top();
    assert!(bar >= page + px(12.), "it isn't at the very top: {bar:?}");
    // The log goes up first, and the header comes when it is at its start.
    app.wheel(-200.);
    assert_eq!(app.top("entry-header"), None);
    // Each turn goes as far as the lines that are drawn.
    for _ in 0..40 {
        app.wheel(-1000.);
    }
    assert_eq!(app.top("entry-header"), Some(header));
}

#[gpui::test]
fn a_tab_that_was_opened_keeps_the_keyboard(cx: &mut TestAppContext) {
    let mut app = App::with_many_mods(cx);
    // Back, Play, its arrow, the menu, then the tabs.
    for _ in 0..6 {
        app.press("tab");
    }
    app.press("enter");
    app.wait_shown("no-worlds");
    app.press("shift-tab");
    app.press("enter");
    app.wait_shown("add-mods");
}

/// Other rows begin under the bar that stays, not behind it.
#[gpui::test]
fn a_search_from_further_down_shows_the_first_it_finds(cx: &mut TestAppContext) {
    let mut app = App::with_many_mods(cx);
    let page = app.page.clone();
    page.update_in(&mut app.cx, |page, window, cx| {
        page.focus_search(window, cx)
    });
    app.wheel(1000.);
    app.cx.simulate_input("mod");
    at_rest(&mut app.cx);
    assert_eq!(app.top("entry-header"), None);
    let bar = app.cx.debug_bounds("add-mods").unwrap();
    let first = app.top("mod-Mod 0").unwrap();
    assert!(
        bar.bottom() <= first && first < bar.bottom() + px(60.),
        "{first:?}"
    );
}

#[gpui::test]
fn the_log_opened_from_a_list_has_the_header_where_they_had_it(cx: &mut TestAppContext) {
    let (mut app, id) = App::with_long_log(cx);
    app.show(&id, Tab::Worlds);
    let header = app.top("entry-header").unwrap();
    app.cx.simulate_resize(size(px(1082.), px(300.)));
    app.wheel(40.);
    let scrolled = app.top("entry-header").unwrap();
    assert!(scrolled < header);
    app.click("tabLog");
    app.wait_shown("log-lines");
    assert_eq!(app.top("entry-header"), Some(scrolled));
}

/// The bar that stays over the mods takes the wheel to them.
#[gpui::test]
fn the_wheel_over_the_bar_scrolls_the_mods(cx: &mut TestAppContext) {
    let mut app = App::with_many_mods(cx);
    let header = app.top("entry-header");
    app.click("select");
    app.wheel(1000.);
    let bar = app.cx.debug_bounds("selection-bar").unwrap().center();
    app.wheel_at(bar, -5000.);
    assert_eq!(app.top("entry-header"), header);
}

/// With few rows left there is nothing to scroll, so the bar is back in its
/// place.
#[gpui::test]
fn a_search_that_finds_one_mod_has_no_gap_over_it(cx: &mut TestAppContext) {
    let mut app = App::with_many_mods(cx);
    let (header, bar) = (app.top("entry-header"), app.top("add-mods"));
    app.wheel(1000.);
    let page = app.page.clone();
    page.update_in(&mut app.cx, |page, window, cx| {
        page.focus_search(window, cx)
    });
    app.cx.simulate_input("mod 39");
    assert_eq!(app.top("entry-header"), header);
    assert_eq!(app.top("add-mods"), bar);
    assert!(app.top("mod-Mod 39").is_some());
}

#[gpui::test]
fn the_search_stays_over_the_game_settings(cx: &mut TestAppContext) {
    let (mut app, _) = App::details(InstanceOptions::default(), Tab::GameSettings, cx);
    app.cx.simulate_resize(size(px(1082.), px(500.)));
    let (header, search) = (app.top("entry-header"), app.top("find-setting").unwrap());
    app.wheel(1000.);
    assert_eq!(app.top("entry-header"), None);
    let held = app.top("find-setting").unwrap();
    assert!(px(0.) < held && held < search, "{held:?}");

    // Over the bar the wheel scrolls them too.
    let bar = app.cx.debug_bounds("find-setting").unwrap().center();
    app.wheel_at(bar, -5000.);
    assert_eq!(app.top("entry-header"), header);
    assert_eq!(app.top("find-setting"), Some(search));

    // What is found is under the bar, which has its place back with so few.
    app.wheel(1000.);
    app.click("find-setting");
    app.cx.simulate_input("zzz");
    app.wait_shown("settings-not-found");
    let (bar, nothing) = (
        app.cx.debug_bounds("find-setting").unwrap(),
        app.top("settings-not-found").unwrap(),
    );
    assert!(bar.bottom() <= nothing && nothing < bar.bottom() + px(60.));
}
