//! The app while the user only plays in Quadrant, and as that changes.

use gpui::{Modifiers, MouseButton, NavigationDirection, point};
use quadrant_core::{
    launcher::places::{self, Place},
    settings::LAUNCHER_ONLY,
};

use super::{
    rollout::{go, release, route, sign_in, wait_until},
    *,
};
use crate::launcher;

const GAME: &str = r#"{"uid":"net.minecraft","version":"1.20.1"}"#;

#[track_caller]
fn wait_only(only: bool, app: &mut App<QuadrantApp>) {
    app.wait("the switch", |app| {
        app.cx.update(|_, cx| launcher::is_only(cx)) == only
    });
    test_app::at_rest(&mut app.cx);
}

/// A window that all of the Settings page fits in.
pub fn tall(cx: &mut TestAppContext) -> App<QuadrantApp> {
    let app = release(cx);
    app.cx.simulate_resize(size(px(1082.), px(5000.)));
    app
}

/// A window with the launcher, whose "Pack" is applied to Minecraft Launcher.
pub fn applied(token: &str, cx: &mut TestAppContext) -> App<QuadrantApp> {
    let mut app = tall(cx);
    test_app::write_instance(&app.dir.path().join("prism"), "other", GAME);
    sign_in(&mut app, token, &["launcher"]);
    wait_until(true, &mut app);
    go(&mut app, Route::Modpacks);
    app.click("where-0");
    app.wait_shown("place-minecraft");
    app.click("place-minecraft");
    app.wait_shown("applied-0");
    app
}

#[gpui::test]
fn the_other_launchers_go_and_come_back_as_they_were(cx: &mut TestAppContext) {
    let mut app = applied("only-switch", cx);
    let mods = app.dir.path().join("mc/mods");
    go(&mut app, Route::InstalledContent);
    go(&mut app, Route::CurrentModpack);
    go(&mut app, Route::Settings);
    app.wait_shown("prismLauncher");
    assert!(app.shows("games-import"));

    app.click("launcherOnly");
    wait_only(true, &mut app);
    assert!(app.shows("launcherOnly") && !app.shows("prismLauncher"));
    assert!(app.shows("games-import"), "that is no use of the launcher");
    assert!(!app.shows("rail-currentModpack"));
    assert!(mods.exists(), "it stays applied");
    let back = MouseButton::Navigate(NavigationDirection::Back);
    let page = point(px(400.), px(300.));
    app.cx.simulate_mouse_down(page, back, Modifiers::default());
    test_app::at_rest(&mut app.cx);
    assert_eq!(route(&app), Route::Modpacks, "not the page that is gone");

    app.wait_shown("play-pack-0");
    assert!(!app.shows("applied-0"));
    app.click("where-0");
    app.wait_shown("play-recorded");
    assert!(!app.shows("place-minecraft") && !app.shows("place-prism-other"));
    app.press("escape");
    app.click("list-menu");
    assert!(!app.shows("menu-clear"));
    app.press("escape");
    let read = app.host().get_installed_content(true).unwrap();
    assert!(read.iter().all(|place| place.id.starts_with("instance:")));

    go(&mut app, Route::Settings);
    app.click("launcherOnly");
    wait_only(false, &mut app);
    assert!(app.shows("prismLauncher") && app.shows("rail-currentModpack"));
    let kept = places::read(&app.host().config_values().unwrap());
    assert_eq!(kept["Pack"].place, Place::Minecraft);
    go(&mut app, Route::Modpacks);
    app.wait_shown("applied-0");
    app.click("where-0");
    app.wait_shown("place-prism-other");
}

#[gpui::test]
fn a_hidden_launcher_leaves_nobody_without_the_others(cx: &mut TestAppContext) {
    let token = "only-hidden";
    let mut app = release(cx);
    let only = LAUNCHER_ONLY.key;
    app.host().set_config_value(only, true.into()).unwrap();
    go(&mut app, Route::Settings);
    app.wait_shown("prismLauncher");
    assert!(!app.shows("launcherOnly"), "it has no effect");
    go(&mut app, Route::CurrentModpack);

    let mut account = sign_in(&mut app, token, &["launcher"]);
    wait_only(true, &mut app);
    assert_eq!(route(&app), Route::Modpacks);
    app.wait_shown("play-pack-0");

    account.delete();
    sign_in(&mut app, token, &[]);
    wait_only(false, &mut app);
    app.wait_shown("apply-0");
    assert!(app.shows("rail-currentModpack"));
    app.click("apply-0");
    app.wait_shown("applied-pack");
}

#[gpui::test]
fn a_modpack_that_went_elsewhere_is_played(cx: &mut TestAppContext) {
    let mut app = applied("only-play", cx);
    let only = LAUNCHER_ONLY.key;
    app.host().set_config_value(only, true.into()).unwrap();
    wait_only(true, &mut app);
    app.click("play-pack-0");
    app.wait("the question", App::dialog_open);
    app.click("cancel");
    let kept = places::read(&app.host().config_values().unwrap());
    assert_eq!(kept["Pack"].place, Place::Minecraft, "for when it is off");
}

/// There is nothing in the menu for one that Quadrant can't play.
#[gpui::test]
fn a_modpack_that_cant_be_read_has_no_other_way_to_play(cx: &mut TestAppContext) {
    let mut app = release(cx);
    let manifest = app.dir.path().join("mc/modpacks/Pack/modConfigV2.json");
    std::fs::write(manifest, "{").unwrap();
    sign_in(&mut app, "only-broken", &["launcher"]);
    wait_until(true, &mut app);
    go(&mut app, Route::Modpacks);
    app.cx.update(|_, cx| LocalPacks::changed(cx));
    app.wait_shown("play-pack-0");
    app.click("where-0");
    app.wait_shown("place-minecraft");
    app.press("escape");

    let only = LAUNCHER_ONLY.key;
    app.host().set_config_value(only, true.into()).unwrap();
    wait_only(true, &mut app);
    app.wait_shown("play-pack-0");
    assert!(!app.shows("where-0"));
}

/// As `quadrantmc` changes it, while the page is open.
#[gpui::test]
fn the_switch_follows_a_change_from_elsewhere(cx: &mut TestAppContext) {
    let mut app = tall(cx);
    sign_in(&mut app, "only-elsewhere", &["launcher"]);
    wait_until(true, &mut app);
    go(&mut app, Route::Settings);
    app.wait_shown("launcherOnly");
    let only = LAUNCHER_ONLY.key;
    app.host().set_config_value(only, true.into()).unwrap();
    wait_only(true, &mut app);
    app.click("launcherOnly");
    wait_only(false, &mut app);
}
