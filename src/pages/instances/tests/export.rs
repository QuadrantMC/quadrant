//! The export of an instance for Prism Launcher, from its menu.

use std::path::Path;

use quadrant_core::models::JavaChoice;
use quadrant_host::launcher::GiveUp;

use super::*;
use crate::{ops::InFlight, snackbar::Message};

/// The list with an instance that has a world, a mod and a screenshot.
fn open(options: InstanceOptions, cx: &mut TestAppContext) -> App {
    let mut app = App::open(cx);
    let id = app.make("Survival", options);
    let game = app.host().launcher().game_folder(&id).unwrap();
    for path in ["saves/Home/level.dat", "mods/mod.jar", "screenshots/1.png"] {
        let path = game.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![0; 1024]).unwrap();
    }
    app
}

fn names(archive: &Path) -> Vec<String> {
    let archive = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
    let names = archive.file_names().map(|name| name.unwrap().to_string());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

#[gpui::test]
fn the_ticked_parts_are_exported(cx: &mut TestAppContext) {
    let options = InstanceOptions {
        max_memory: Some(4096),
        java: Some(JavaChoice::Path {
            path: "/x/java".into(),
        }),
        game_args: Some("--demo".into()),
        ..Default::default()
    };
    let mut app = open(options, cx);
    app.click("more-Survival");
    app.click("menu-export");
    app.wait_shown("export-Settings");
    assert!(app.shows("export-Commands") && app.shows("export-Mods"));
    app.click("export-Mods");
    app.click("confirm");
    assert!(!app.dialog_open());
    let to = app.dir.path().join("out.zip");
    let chosen = to.clone();
    app.cx.simulate_new_path_selection(|_| Some(chosen));
    app.wait("the export", |app| {
        let is_running = app.cx.update(|_, cx| InFlight::<Op>::is_any(cx, |_| true));
        to.exists() && !is_running
    });
    let expected = [
        ".minecraft/saves/Home/level.dat",
        "instance.cfg",
        "mmc-pack.json",
    ];
    assert_eq!(names(&to), expected);
}

/// What Enter does once the parts are there, and after `keys`.
fn enter_after(keys: &[&'static str], cx: &mut TestAppContext) -> (bool, bool) {
    let mut app = open(InstanceOptions::default(), cx);
    app.click("more-Survival");
    app.click("menu-export");
    app.wait_shown("export-Settings");
    for key in keys.iter().copied().chain(["enter"]) {
        app.press(key);
    }
    (app.dialog_open(), app.cx.did_prompt_for_new_path())
}

#[gpui::test]
fn enter_confirms_as_in_every_dialog(cx: &mut TestAppContext) {
    assert_eq!(enter_after(&[], cx), (false, true));
}

#[gpui::test]
fn space_ticks_what_the_keyboard_is_on(cx: &mut TestAppContext) {
    let mut app = open(InstanceOptions::default(), cx);
    let game = app.host().launcher().game_folder("Survival").unwrap();
    for world in 0..30 {
        let world = game.join(format!("saves/W{world:02}"));
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), "1").unwrap();
    }
    app.click("more-Survival");
    app.click("menu-export");
    app.wait_shown("export-Settings");
    let last = "export-Screenshots";
    let list = app.cx.debug_bounds("export-parts").unwrap();
    let is_seen = |app: &mut App| {
        let row = app.cx.debug_bounds(last);
        row.is_some_and(|row| list.contains(&row.center()))
    };
    assert!(!is_seen(&mut app));
    // All, the settings, 31 worlds, the mods and the screenshots.
    for _ in 0..35 {
        app.press("tab");
    }
    assert!(is_seen(&mut app), "it is brought into view");
    app.press("space");
    app.click("confirm");
    let to = app.dir.path().join("out.zip");
    let chosen = to.clone();
    app.cx.simulate_new_path_selection(|_| Some(chosen));
    app.wait("the export", |app| {
        let is_running = app.cx.update(|_, cx| InFlight::<Op>::is_any(cx, |_| true));
        to.exists() && !is_running
    });
    assert!(names(&to).contains(&".minecraft/screenshots/1.png".to_string()));
}

#[gpui::test]
fn an_export_that_cannot_start_any_more_says_so(cx: &mut TestAppContext) {
    let mut app = open(InstanceOptions::default(), cx);
    app.click("more-Survival");
    app.click("menu-export");
    app.wait_shown("export-Settings");
    app.click("confirm");
    let play = Op::Play {
        id: "Survival".into(),
        demo: false,
    };
    app.cx.update(|_, cx| {
        InFlight::<Op>::global(cx).update(cx, |ops, cx| ops.preview([play], cx));
    });
    let to = app.dir.path().join("out.zip");
    app.cx.simulate_new_path_selection(|_| Some(to));
    app.cx.run_until_parked();
    assert_eq!(app.told(), Some(t("errorBusy")));
}

#[gpui::test]
fn an_export_is_cancelled_in_the_same_menu(cx: &mut TestAppContext) {
    let mut app = open(InstanceOptions::default(), cx);
    let give_up = GiveUp::default();
    let export = Op::Export {
        id: "Survival".into(),
        parts: Default::default(),
        to: app.dir.path().join("out.zip"),
        give_up: give_up.clone(),
    };
    app.cx.update(|_, cx| {
        InFlight::<Op>::global(cx).update(cx, |ops, cx| ops.preview([export], cx));
    });
    app.click("more-Survival");
    app.click("menu-export");
    assert!(give_up.is_asked() && !app.dialog_open());
}

#[gpui::test]
fn a_cancelled_export_says_so_and_leaves_nothing(cx: &mut TestAppContext) {
    let mut app = open(InstanceOptions::default(), cx);
    let to = app.dir.path().join("out.zip");
    let give_up = GiveUp::default();
    give_up.now();
    let export = Op::Export {
        id: "Survival".into(),
        parts: Default::default(),
        to: to.clone(),
        give_up,
    };
    app.cx.update(|_, cx| InFlight::start(export, cx));
    // Here, unlike in the app, how far it was can be told after the end.
    let cancelled = Message::Text(t("exportCancelled"));
    app.wait("the end", |app| {
        let snackbar = app.cx.update(|_, cx| snackbar::view(cx));
        snackbar.read_with(&app.cx, |snackbar, _| {
            let mut told = snackbar.history().iter();
            told.any(|entry| entry.message == cancelled)
        })
    });
    assert!(!to.exists());
}
