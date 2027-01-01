//! The list once it has Minecrafts and what their menus do.

use std::path::Path;

use quadrant_core::{
    entries::{EntryKey, groups::Groups},
    events::LauncherAccess,
};

use super::{play::folders, *};
use crate::{arrangement::Arrangement, launcher};

/// The app over the list, which has the snackbar too.
fn open(cx: &mut TestAppContext) -> App<QuadrantApp> {
    let mut app = App::with(cx, |window, cx| {
        QuadrantApp::new(Route::Modpacks, window, cx)
    });
    app.wait_shown("no-entries");
    app
}

/// The modpack "Pack", which is played in an instance with a world.
fn with_a_world(app: &mut App<QuadrantApp>) {
    app.has_pack("Pack");
    let id = app.make("Survival", InstanceOptions::default());
    let host = app.host();
    host.launcher().bind_modpack("Pack", Some(&id)).unwrap();
    let world = host.launcher().game_folder(&id).unwrap().join("saves/Home");
    std::fs::create_dir_all(&world).unwrap();
    std::fs::write(world.join("level.dat"), "world").unwrap();
    app.cx.update(|_, cx| Instances::changed(cx));
    app.wait("one entry", |app| {
        app.shows("pack-0") && !app.shows("entry-0") && !app.shows("entry-1")
    });
}

fn has_world(app: &App<QuadrantApp>, id: &str) -> bool {
    let instances = app.dir.path().join("data/instances");
    instances
        .join(id)
        .join("minecraft/saves/Home/level.dat")
        .exists()
}

#[gpui::test]
fn a_modpack_is_duplicated_with_its_worlds_or_without(cx: &mut TestAppContext) {
    let mut app = open(cx);
    with_a_world(&mut app);
    std::fs::write(app.dir.path().join("mc/modpacks/Pack/own.jar"), "own").unwrap();
    for (name, with_worlds) in [("Second", true), ("Third", false)] {
        app.click("more-0");
        app.click("menu-duplicate");
        app.wait_shown("own-mods");
        app.write("copy-name", name);
        if !with_worlds {
            app.click("with-worlds");
        }
        app.click("confirm");
        app.wait("the copy", |app| app.bound(name).len() == 1);
        let copied = Path::new("mc/modpacks").join(name).join("own.jar");
        assert!(app.dir.path().join(copied).exists());
        let id = app.bound(name).remove(0);
        assert_eq!(has_world(&app, &id), with_worlds, "{name}");
        app.wait("its row", |app| {
            app.cx.update(|_, cx| {
                let packs = LocalPacks::global(cx);
                packs.read(cx).named(name).is_some()
            })
        });
    }
    assert_eq!(app.bound("Pack"), ["Survival"]);
}

#[gpui::test]
fn a_modpack_is_played_in_two_places_with_the_same_mods(cx: &mut TestAppContext) {
    let mut app = open(cx);
    with_a_world(&mut app);
    app.click("more-0");
    app.click("menu-duplicate");
    app.click("same-mods");
    // It is no folder of modpacks, so that name is free for it.
    app.write("copy-name", "Pack");
    app.click("with-worlds");
    app.click("confirm");
    app.wait_shown("entry-1");
    assert_eq!(app.bound("Pack"), ["Survival"]);
    assert_eq!(app.shown("Pack").unwrap().name, "Pack");
    assert!(!has_world(&app, "Pack"));
    let info = app.host().launcher().get("Pack").unwrap();
    assert_eq!(info.modpack.as_deref(), Some("Pack"));
}

#[gpui::test]
fn a_minecraft_that_was_deleted_comes_back_where_it_was(cx: &mut TestAppContext) {
    let mut app = open(cx);
    let id = app.make("Survival", InstanceOptions::default());
    app.make("Creative", InstanceOptions::default());
    let key = EntryKey::own(&id);
    app.cx.update(|_, cx| {
        let key = key.clone();
        Arrangement::change_groups(cx, move |groups| groups.put(&key, Some("Mine")));
    });
    app.wait_shown("group:Mine");
    let group = |app: &mut App<QuadrantApp>| {
        let values = app.host().config_values().unwrap();
        Groups::read(&values).of(&key).map(str::to_string)
    };
    app.wait("the group", |app| group(app).is_some());
    app.click("more-1");
    app.click("menu-delete");
    app.click("confirm");
    app.wait("it to go", |app| app.shown(&id).is_none());
    app.wait("the way back", |app| {
        test_app::at_rest(&mut app.cx);
        app.shows("snackbar-undo")
    });
    assert!(!app.shows("group:Mine") && !app.shows("no-group"));
    app.click("order");
    app.wait_shown("deleted-count");
    assert!(!app.shows("show-groups"), "nothing is in one");
    app.press("escape");
    app.click("snackbar-undo");
    app.wait("it to come back", |app| app.shown(&id).is_some());
    app.wait_shown("group:Mine");
    assert_eq!(group(&mut app).as_deref(), Some("Mine"));
}

#[gpui::test]
fn the_list_is_ordered_by_the_time_played(cx: &mut TestAppContext) {
    let mut app = open(cx);
    app.has_pack("Pack");
    for (name, hours) in [("Little", 1), ("Much", 30)] {
        let id = app.make(name, InstanceOptions::default());
        let at = chrono::Utc::now();
        let played = |instance: &mut Instance| instance.played(at, hours * 3600);
        app.host().launcher().edit(&id, played).unwrap();
    }
    app.cx.update(|_, cx| Instances::changed(cx));
    app.click("order");
    app.click("order-time");
    app.wait("the order", |app| {
        // One of the two is on top, and the modpack was never played.
        app.shows("on-top") && app.shows("pack-2")
    });
    app.click("more-0");
    app.click("menu-look");
    app.wait_shown("entry-name");
    app.write("entry-name", "Most");
    app.click("confirm");
    app.wait("the longest played", |app| {
        app.shown("Much").unwrap().name == "Most"
    });
}

/// Everybody has the launcher then, but nobody is signed in.
#[gpui::test]
fn without_a_quadrant_id_what_makes_a_game_asks_for_one(cx: &mut TestAppContext) {
    let mut app = open(cx);
    app.has_pack("Pack");
    app.make("Survival", InstanceOptions::default());
    app.wait_shown("entry-1");
    assert!(!app.shows("sign-in-card"));
    app.cx
        .update(|_, cx| launcher::show(LauncherAccess::NeedsQuadrantId, cx));
    app.wait_shown("sign-in-card");
    for (menu, entry) in [
        ("more-1", "menu-duplicate"),
        ("more-1", "menu-repair"),
        ("more-1", "menu-shortcut"),
        ("more-0", "menu-shortcut"),
        ("create", "new-minecraft"),
    ] {
        app.click(menu);
        app.click(entry);
        app.wait("the question", |app| app.dialog_open());
        assert!(!app.shows("version") && !app.shows("copy-name"), "{entry}");
        app.click("cancel");
        app.wait("the dialog to close", |app| !app.dialog_open());
    }
    // A modpack is only files.
    app.click("more-0");
    app.click("menu-duplicate");
    app.wait_shown("copy-name");
    assert!(!app.shows("same-mods") && !app.shows("with-worlds"));
    app.write("copy-name", "Other");
    app.click("confirm");
    app.wait("the copy", |app| {
        app.dir.path().join("mc/modpacks/Other").is_dir()
    });
    assert_eq!(folders(&app), ["Survival"]);

    app.click("search");
    app.cx.simulate_input("surv");
    app.wait("a plain search", |app| !app.shows("sign-in-card"));
    app.cx
        .update(|_, cx| launcher::show(LauncherAccess::Shown, cx));
    app.cx.simulate_keystrokes("secondary-a backspace");
    app.wait_shown("play-pack-0");
    assert!(!app.shows("sign-in-card"));
}

#[gpui::test]
fn the_large_card_says_why_its_game_crashed(cx: &mut TestAppContext) {
    let mut app = open(cx);
    let host = app.host();
    let id = app.make("Survival", InstanceOptions::default());
    let play = |app: &mut App<QuadrantApp>, exit_code| {
        let end = GameEnd {
            exit_code: Some(exit_code),
            stopped: false,
            seconds_played: 5,
            crash_report: None,
        };
        let edit = |instance: &mut Instance| instance.played(chrono::Utc::now(), 5);
        app.host().launcher().edit("Survival", edit).unwrap();
        app.report("Survival", InstanceChange::Ended(end));
    };
    test_app::leave_game(
        &host,
        &id,
        "java.lang.OutOfMemoryError: Java heap space",
        None,
    );
    play(&mut app, 1);
    app.wait("the reason", |app| {
        app.shows("on-top") && app.shows("open-the-log") && app.shows("fix-0")
    });
    // The card has its own.
    assert!(app.shows("play-pack-0") && !app.shows("play-again"));

    // One that ended well has nothing to explain.
    play(&mut app, 0);
    app.wait("no reason", |app| {
        app.shows("on-top") && !app.shows("crash-note")
    });
    play(&mut app, 1);
    app.wait_shown("crash-note");
}

#[gpui::test]
fn a_search_for_a_broken_mod_is_gone_back_to_from_its_entry(cx: &mut TestAppContext) {
    let mut app = open(cx);
    let pack = app.dir.path().join("mc/modpacks/Pack");
    let mods = [
        ("iris", "Iris", "minecraft"),
        ("sodium", "Sodium", "minecraft"),
    ];
    make_pack(&pack, &mods).unwrap();
    let host = app.host();
    let made = host.launcher().new_for_modpack("Pack").unwrap();
    host.launcher()
        .bind_modpack("Pack", Some(made.id()))
        .unwrap();
    app.cx.update(|_, cx| {
        LocalPacks::global(cx).update(cx, |packs, cx| packs.refresh(cx));
        Instances::changed(cx);
    });
    app.wait_shown("pack-0");
    assert!(!app.shows("go-on-searching"));
    app.click("more-0");
    app.click("menu-broken-mod");
    app.wait_shown("start-form");
    app.click("confirm");
    app.wait_shown("play-round");
    app.click("confirm");
    app.wait("the dialog to close", |app| !app.dialog_open());
    assert_eq!(folders(&app).len(), 2);
    assert!(!app.shows("entry-0") && !app.shows("entry-1") && !app.shows("pack-1"));
    app.click("go-on-searching");
    app.wait_shown("play-round");
    app.click("end-search");
    app.wait("the end", |app| {
        !app.dialog_open() && !app.shows("go-on-searching")
    });
    assert_eq!(folders(&app).len(), 1);
}
