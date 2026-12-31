//! The whole app while the launcher is hidden, and as that changes.

use httpmock::Mock;

use super::*;
use crate::dialog::{Ask, text};

/// A release's window that was last on the instances, with a modpack, an
/// instance from when the launcher was shown, and an empty Prism Launcher.
fn release(cx: &mut TestAppContext) -> App<QuadrantApp> {
    let mut app = App::showing(&[], cx, |window, cx| {
        QuadrantApp::new(Route::Instances, window, cx)
    });
    app.has_pack("Pack");
    let host = app.host();
    test_app::make_survival(&host);
    let prism = app.dir.path().join("prism");
    std::fs::create_dir_all(prism.join("instances")).unwrap();
    let folder = prism.to_string_lossy().into();
    host.set_config_value("prismLauncherFolder", folder)
        .unwrap();
    host.set_config_value("prismLauncher", true.into()).unwrap();
    app
}

/// Signs in to an account with these features. The token is the test's own.
fn sign_in(app: &mut App<QuadrantApp>, token: &str, features: &[&str]) -> Mock<'static> {
    test_app::sign_in(token, features, &mut app.cx)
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
    assert_eq!(route(&app), Route::Modpacks);
    app.wait_shown("more-0");
    assert!(app.shows("rail-apply") && !app.shows("rail-instances"));
    assert!(!app.shows("play-pack-0"));
    app.click("more-0");
    app.wait_shown("menu-export");
    assert!(!app.shows("menu-bind") && !app.shows("menu-play-with"));

    go(&mut app, Route::Settings);
    app.wait_shown("settings");
    assert!(!app.shows("launcher-defaults") && !app.shows("prism-import"));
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
    serve(token, GET, "/account/minecraft", 200, on(json!(null)));
    let prism = app.dir.path().join("prism").to_string_lossy().into_owned();
    for (setting, value) in [
        ("prismLauncherFolder", prism.into()),
        ("prismLauncher", true.into()),
    ] {
        app.host().set_config_value(setting, value).unwrap();
    }
    go(&mut app, Route::Account);

    let mut account = sign_in(&mut app, token, &["launcher"]);
    app.wait_shown("rail-instances");
    app.wait_shown("minecraft-section");
    go(&mut app, Route::Modpacks);
    app.wait_shown("play-pack-0");
    go(&mut app, Route::Settings);
    app.wait_shown("launcher-defaults");
    app.wait_shown("prism-import");
    go(&mut app, Route::Account);
    go(&mut app, Route::Instances);
    app.click("play-Survival");
    app.wait("the question", App::dialog_open);

    account.delete();
    account = sign_in(&mut app, token, &["another"]);
    app.wait("the end of it", |app| !app.shows("rail-instances"));
    assert_eq!(route(&app), Route::Modpacks);
    assert!(!app.dialog_open() && !app.shows("play-pack-0"));
    go(&mut app, Route::Settings);
    assert!(!app.shows("launcher-defaults") && !app.shows("prism-import"));
    go(&mut app, Route::Account);
    assert!(!app.shows("minecraft-section"));

    // The instance was left alone.
    account.delete();
    account = sign_in(&mut app, token, &["launcher"]);
    app.wait_shown("rail-instances");
    app.wait_shown("minecraft-section");
    go(&mut app, Route::Instances);
    app.wait_shown("play-Survival");

    // Its packs go from an open page too.
    let host = app.host();
    let launcher = host.launcher();
    let survival = launcher.list().unwrap().instances.remove(0).instance;
    let game = launcher.game_folder(survival.id()).unwrap();
    for (game, pack) in [(game, "Its.zip"), (app.dir.path().join("mc"), "Kept.zip")] {
        let packs = game.join("resourcepacks");
        std::fs::create_dir_all(&packs).unwrap();
        std::fs::write(packs.join(pack), "pack").unwrap();
    }
    go(&mut app, Route::InstalledContent);
    app.wait_shown("file-Its.zip");
    account.delete();
    sign_in(&mut app, token, &[]);
    app.wait("its pack to go", |app| !app.shows("file-Its.zip"));
    assert!(app.shows("file-Kept.zip"));
    assert_eq!(route(&app), Route::InstalledContent);
}

#[gpui::test]
fn a_question_that_is_not_the_launchers_stays_open(cx: &mut TestAppContext) {
    let token = "rollout-question";
    let mut app = release(cx);
    let mut account = sign_in(&mut app, token, &["launcher"]);
    app.wait_shown("rail-instances");
    go(&mut app, Route::Settings);
    let answers = std::rc::Rc::<std::cell::RefCell<Vec<&str>>>::default();
    app.cx.update(|window, cx| {
        let cancelled = answers.clone();
        Ask::new("Invite", "Invite")
            .on_cancel(move |_, _| cancelled.borrow_mut().push("cancelled"))
            .open(text("Whom?"), |_, _| {}, window, cx);
    });

    account.delete();
    sign_in(&mut app, token, &[]);
    app.wait("the end of it", |app| !app.shows("rail-instances"));
    assert!(app.dialog_open() && answers.borrow().is_empty());
    app.click("cancel");
    assert!(!app.dialog_open());
    assert_eq!(*answers.borrow(), ["cancelled"]);
}

#[gpui::test]
fn a_question_of_the_launcher_goes_with_it(cx: &mut TestAppContext) {
    let token = "rollout-own-question";
    let mut app = release(cx);
    let mut account = sign_in(&mut app, token, &["launcher"]);
    app.wait_shown("rail-instances");
    let answers = std::rc::Rc::<std::cell::RefCell<Vec<&str>>>::default();
    let ask = |app: &mut App<QuadrantApp>| {
        app.cx.update(|window, cx| {
            let (confirmed, cancelled) = (answers.clone(), answers.clone());
            Ask::new("Play", "Play")
                .of_launcher()
                .on_cancel(move |_, _| cancelled.borrow_mut().push("cancelled"))
                .open(
                    text("With what?"),
                    move |_, _| confirmed.borrow_mut().push("confirmed"),
                    window,
                    cx,
                );
        });
        app.dialog_open()
    };
    assert!(ask(&mut app));
    app.click("confirm");
    assert!(ask(&mut app));

    account.delete();
    sign_in(&mut app, token, &[]);
    app.wait("the end of it", |app| !app.shows("rail-instances"));
    assert!(!app.dialog_open());
    // The first one was answered already.
    assert_eq!(*answers.borrow(), ["confirmed", "cancelled"]);
    assert!(!ask(&mut app), "it could be asked for just before");
}
