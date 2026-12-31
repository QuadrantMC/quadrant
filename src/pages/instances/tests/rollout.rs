//! The whole app while the launcher is hidden, and as that changes.

use httpmock::Mock;

use super::*;
use crate::{app::last_page, session::Session};

/// A release's window on the modpacks, with one of them and an instance from
/// when the launcher was shown.
fn release(cx: &mut TestAppContext) -> App<QuadrantApp> {
    let mut app = App::showing(&[], cx, |window, cx| {
        QuadrantApp::new(Route::Modpacks, window, cx)
    });
    app.has_pack("Pack");
    let instance = NewInstance {
        name: "Survival".into(),
        minecraft_version: "1.21.1".into(),
        loader: None,
        options: InstanceOptions::default(),
    };
    app.host().launcher().create(instance).unwrap();
    app
}

/// Signs in to an account with these features. The token is the test's own.
fn sign_in(app: &mut App<QuadrantApp>, token: &str, features: &[&str]) -> Mock<'static> {
    let account = json!({
        "id": "1", "name": "Alex", "email": "", "login": "alex",
        "quadrant_sync_limit": 1, "quadrant_share_limit": 1, "features": features,
    });
    let mock = serve(token, GET, "/account/info/get", 200, account);
    test_support::sign_in(&app.host(), token).unwrap();
    app.cx.update(|_, cx| {
        Session::global(cx).update(cx, |session, cx| session.refresh(cx));
    });
    mock
}

fn go(app: &mut App<QuadrantApp>, route: Route) {
    let page = app.page.clone();
    page.update_in(&mut app.cx, |app, window, cx| {
        app.navigate(route, window, cx)
    });
    test_app::at_rest(&mut app.cx);
}

fn route(app: &App<QuadrantApp>) -> Route {
    app.page.read_with(&app.cx, |app, _| app.route())
}

#[gpui::test]
fn a_release_shows_nothing_of_the_launcher(cx: &mut TestAppContext) {
    let mut app = release(cx);
    app.wait_shown("more-0");
    assert!(app.shows("rail-apply") && !app.shows("rail-instances"));
    assert!(!app.shows("play-pack-0"));
    app.click("more-0");
    app.wait_shown("menu-export");
    assert!(!app.shows("menu-bind") && !app.shows("menu-play-with"));

    go(&mut app, Route::Settings);
    app.wait_shown("settings");
    assert!(!app.shows("launcher-defaults"));
    let places = app.host().get_installed_content(false).unwrap();
    assert!(
        places
            .iter()
            .all(|place| !place.id.starts_with("instance:"))
    );
    assert!(!app.dir.path().join("data/launcher").exists());
}

#[gpui::test]
fn the_launcher_comes_and_goes_as_the_server_says(cx: &mut TestAppContext) {
    let token = "rollout";
    let mut app = release(cx);
    let host = app.host();
    let picked = |route| {
        host.set_config_value("lastPageName", "instances".into())
            .unwrap();
        assert_eq!(last_page(&host), route);
    };
    picked(Route::Modpacks);
    serve(token, GET, "/account/minecraft", 200, on(json!(null)));
    go(&mut app, Route::Account);

    let mut account = sign_in(&mut app, token, &["launcher"]);
    app.wait_shown("rail-instances");
    app.wait_shown("minecraft-section");
    picked(Route::Instances);
    go(&mut app, Route::Modpacks);
    app.wait_shown("play-pack-0");
    go(&mut app, Route::Settings);
    app.wait_shown("launcher-defaults");
    go(&mut app, Route::Account);
    go(&mut app, Route::Instances);
    app.click("play-Survival");
    app.wait("the question", App::dialog_open);

    account.delete();
    account = sign_in(&mut app, token, &["another"]);
    app.wait("the end of it", |app| !app.shows("rail-instances"));
    assert_eq!(route(&app), Route::Modpacks);
    assert!(!app.dialog_open() && !app.shows("play-pack-0"));
    picked(Route::Modpacks);
    go(&mut app, Route::Settings);
    assert!(!app.shows("launcher-defaults"));
    go(&mut app, Route::Account);
    assert!(!app.shows("minecraft-section"));

    // The instance was left alone.
    account.delete();
    account = sign_in(&mut app, token, &["launcher"]);
    app.wait_shown("rail-instances");
    app.wait_shown("minecraft-section");
    go(&mut app, Route::Instances);
    app.wait_shown("play-Survival");

    // Its folder goes from an open page too. This computer may have Prism's.
    host.set_config_value("prismLauncher", false.into())
        .unwrap();
    go(&mut app, Route::InstalledContent);
    app.wait_shown("location-1");
    account.delete();
    sign_in(&mut app, token, &[]);
    app.wait("its folder to go", |app| !app.shows("location-1"));
    assert!(app.shows("fold-minecraft-ResourcePack"));
    assert_eq!(route(&app), Route::InstalledContent);
}
