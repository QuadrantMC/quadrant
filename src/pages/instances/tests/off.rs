//! The app while the user has turned the launcher off, and as that changes.

use quadrant_core::settings::LAUNCHER;

use super::{
    only::{applied, tall},
    rollout::{go, route, sign_in, wait_until},
    *,
};

#[gpui::test]
fn the_launcher_goes_and_comes_back_with_its_switch(cx: &mut TestAppContext) {
    let mut app = applied("off-switch", cx);
    go(&mut app, Route::Settings);
    app.wait_shown("launcher-defaults");

    app.click("launcher");
    wait_until(false, &mut app);
    test_app::at_rest(&mut app.cx);
    assert!(app.shows("launcher"), "the way back");
    assert!(app.shows("prismLauncher") && !app.shows("launcherOnly"));
    assert!(!app.shows("launcher-defaults") && !app.shows("games-import"));
    go(&mut app, Route::Modpacks);
    app.wait_shown("applied-pack");
    assert!(!app.shows("play-pack-0"));

    go(&mut app, Route::Settings);
    app.click("launcher");
    wait_until(true, &mut app);
    app.wait_shown("launcher-defaults");
    assert!(app.shows("launcherOnly"));
    assert_eq!(route(&app), Route::Settings);
}

#[gpui::test]
fn who_only_played_in_quadrant_has_the_others_again(cx: &mut TestAppContext) {
    let mut app = applied("off-only", cx);
    go(&mut app, Route::Settings);
    app.click("launcherOnly");
    app.wait("Prism Launcher to go", |app| !app.shows("prismLauncher"));
    app.click("launcher");
    app.wait_shown("prismLauncher");
    assert!(app.shows("rail-currentModpack"));
}

#[gpui::test]
fn who_has_no_launcher_sees_no_switch(cx: &mut TestAppContext) {
    let mut app = tall(cx);
    let off = app.host().set_config_value(LAUNCHER.key, false.into());
    off.unwrap();
    sign_in(&mut app, "off-none", &[]);
    go(&mut app, Route::Settings);
    app.wait_shown("prismLauncher");
    assert!(!app.shows("launcher"));
}
