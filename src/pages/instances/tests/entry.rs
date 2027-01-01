//! The page of an entry, and what it does as the entry changes under it.

use super::{play::folders, *};
use crate::pages::entry_tabs::samples;

const TABS: [&str; 6] = [
    "tabManage",
    "tabMods",
    "tabWorlds",
    "tabScreenshots",
    "tabGameSettings",
    "tabLog",
];

impl App {
    fn tabs(&mut self) -> Vec<&'static str> {
        self.cx.run_until_parked();
        let tabs = TABS.into_iter();
        tabs.filter(|tab| self.cx.debug_bounds(tab).is_some())
            .collect()
    }

    fn title(&mut self) -> Option<SharedString> {
        self.page.read_with(&self.cx, |page, cx| page.title(cx))
    }

    fn write_world(&mut self, id: &str, name: &str) {
        let folder = self.host().launcher().game_folder(id).unwrap();
        let world = folder.join("saves").join(name);
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), "world").unwrap();
    }

    /// Plays the modpack once, or tries to, which makes its worlds.
    #[track_caller]
    fn try_playing_open(&mut self) {
        self.click("play-pack-open");
        self.click("cancel");
        self.wait("its worlds", |app| app.tabs() == TABS);
    }
}

#[gpui::test]
fn a_press_on_a_modpack_opens_its_page(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.go("pack-0");
    assert_eq!(app.title(), Some("Pack".into()));
    assert_eq!(app.tabs(), TABS[..3], "it wasn't played yet");
    assert!(app.shows("where-open") && !app.shows("pack-header"));
    app.click("tabWorlds");
    assert!(app.shows("no-worlds") && app.shows("change-worlds"));
    assert!(!app.shows("import-world"));

    app.try_playing_open();
    app.wait_shown("import-world");
    app.write_world("Pack", "Castle");
    app.click("tabGameSettings");
    app.wait_shown("version");
    app.click("tabWorlds");
    app.wait_shown("world-Castle");
    app.go("back");
    app.wait_shown("play-pack-0");
}

#[gpui::test]
fn the_tabs_are_reached_with_the_keyboard(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.go("pack-0");
    // Back, Play, its arrow, the menu, then the tabs.
    for _ in 0..7 {
        app.press("tab");
    }
    app.press("enter");
    app.wait_shown("no-worlds");
}

#[gpui::test]
fn the_menu_of_a_row_opens_the_game_settings(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.make("Survival", InstanceOptions::default());
    app.click("more-1");
    app.go("menu-game-settings");
    app.wait_shown("game-settings");
    assert_eq!(app.title(), Some("Survival".into()));
    assert_eq!(app.tabs(), TABS[2..], "it has no mods of Quadrant's");
    app.go("back");
    app.click("more-1");
    app.go("menu-details");
    app.wait_shown("worlds");
}

#[gpui::test]
fn a_modpack_changes_its_worlds_on_its_page(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    let id = app.make("Survival", InstanceOptions::default());
    app.write_world(&id, "Castle");
    app.go("pack-0");
    app.click("tabWorlds");
    app.click("change-worlds");
    app.choose_worlds(1);
    app.wait_shown("world-Castle");
    assert_eq!(app.tabs(), TABS);
    assert_eq!(app.bound("Pack"), ["Survival"]);

    // The old worlds stay, and are an entry again.
    app.click("change-worlds");
    app.choose_worlds(1);
    app.wait_shown("no-worlds");
    assert_eq!(app.bound("Pack"), ["Pack"]);
    assert_eq!(app.title(), Some("Pack".into()));
    app.go("back");
    app.wait_shown("entry-1");
    assert_eq!(folders(&app), ["Pack", "Survival"]);
}

/// The worlds would lose what is of its mods.
#[gpui::test]
fn a_world_is_played_with_the_mods_of_the_page_it_is_on(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let id = app.shares(InstanceOptions::default());
    let game = app.host().launcher().game_folder(&id).unwrap();
    let level = samples::Level {
        name: "Castle",
        mode: 0,
        difficulty: 1,
        hardcore: false,
        played: chrono::Utc::now(),
        version: "1.21.1",
    };
    samples::make_world(&game, "Castle", &level).unwrap();
    app.go("pack-0");
    assert_eq!(app.title(), Some("Alpha".into()));
    app.click("tabWorlds");
    app.wait_shown("play-world-Castle");
    assert_eq!(app.runs(&id).as_deref(), Some("Beta"));
    app.click("play-world-Castle");
    // It is for another game than the modpack's.
    app.click("keep-game");
    app.wait_shown("play-demo");
    assert_eq!(app.runs(&id).as_deref(), Some("Alpha"));
}

#[gpui::test]
fn the_log_is_shown_on_the_page_of_what_is_played(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let id = app.shares(InstanceOptions::default());
    app.show(&id, Tab::Log);
    app.wait_shown("log-tab");
    assert_eq!(app.title(), Some("Beta".into()));
    app.go("back");
    app.apply(&id, "Alpha", false);
    app.show(&id, Tab::Log);
    assert_eq!(app.title(), Some("Alpha".into()));
}

#[gpui::test]
fn a_page_outlives_the_worlds_of_its_modpack(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.go("pack-0");
    app.try_playing_open();
    app.click("tabLog");
    app.wait_shown("log-tab");
    app.click("more-open");
    app.click("menu-delete-worlds");
    app.click("confirm");
    app.wait("them to go", |app| app.tabs() == TABS[..3]);
    assert_eq!(app.title(), Some("Pack".into()));
    assert!(!app.shows("log-tab"));
}

#[gpui::test]
fn what_only_runs_a_modpacks_mods_gets_its_own_back(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    for name in ["First", "Second"] {
        app.make(name, InstanceOptions::default());
        app.apply(name, "Pack", true);
    }
    app.go("entry-0");
    app.wait_shown("own-mods");
    assert!(!app.shows("stray-mods") && !app.shows("change-worlds"));
    let open = app.title().unwrap();
    app.click("own-mods");
    app.wait("its own mods", |app| {
        let info = app.host().launcher().get(&open).unwrap();
        info.modpack.is_none() && !app.shows("own-mods")
    });
}

#[gpui::test]
fn a_page_goes_with_its_modpack(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.go("pack-0");
    app.click("tabManage");
    app.click("manage-delete");
    app.click("confirm");
    app.wait("the list", |app| app.title().is_none());
    app.wait_shown("no-entries");
}

#[gpui::test]
fn an_unreadable_modpack_says_so_on_every_tab(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.go("pack-0");
    assert!(!app.shows("pack-unreadable"));
    let manifest = app.dir.path().join("mc/modpacks/Pack/modConfigV2.json");
    std::fs::write(manifest, "{").unwrap();
    app.cx.update(|_, cx| LocalPacks::changed(cx));
    app.wait_shown("pack-unreadable");
    app.click("tabWorlds");
    assert!(app.shows("pack-unreadable"));
}

#[gpui::test]
fn the_search_and_a_link_are_for_the_mods(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack_with("Pack", json!([sodium()]));
    app.go("pack-0");
    let page = app.page.clone();
    let search = |app: &mut App, text: &str| {
        page.update_in(&mut app.cx, |page, window, cx| {
            page.focus_search(window, cx)
        });
        app.cx.simulate_input(text);
        app.cx.run_until_parked();
    };
    search(&mut app, "zz");
    app.wait_shown("no-matching-mods");
    app.click("tabWorlds");
    search(&mut app, "zz");
    app.wait_shown("worlds");
    let modpack = app
        .cx
        .update(|_, cx| LocalPacks::global(cx).read(cx).named("Pack").cloned())
        .unwrap();
    page.update_in(&mut app.cx, |page, window, cx| {
        page.open_details(modpack, window, cx)
    });
    app.wait_shown("no-matching-mods");
}
