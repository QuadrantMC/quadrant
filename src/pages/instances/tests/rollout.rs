//! The whole app while the launcher is hidden, and as that changes.

use httpmock::Mock;

use super::*;
use crate::{
    dialog::{Ask, text},
    launcher,
    pages::Page,
};

/// A release's window that was last on the instances' page of its own, with a modpack, an
/// instance from when the launcher was shown, and an empty Prism Launcher.
pub fn release(cx: &mut TestAppContext) -> App<QuadrantApp> {
    let mut app = App::showing(&[], cx, |window, cx| {
        QuadrantApp::new(Route::from_name("instances").unwrap(), window, cx)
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
pub fn sign_in(app: &mut App<QuadrantApp>, token: &str, features: &[&str]) -> Mock<'static> {
    test_app::sign_in(token, features, &mut app.cx)
}

pub fn go(app: &mut App<QuadrantApp>, route: Route) {
    let page = app.page.clone();
    page.update_in(&mut app.cx, |app, window, cx| {
        app.navigate(route, window, cx)
    });
    test_app::at_rest(&mut app.cx);
}

pub fn route(app: &App<QuadrantApp>) -> Route {
    app.page.read_with(&app.cx, |app, _| app.route())
}

/// What the first page is called, on the rail and in the title.
fn first_page(app: &mut App<QuadrantApp>) -> SharedString {
    app.cx.update(|_, cx| Route::Modpacks.label(cx))
}

#[track_caller]
pub fn wait_until(shown: bool, app: &mut App<QuadrantApp>) {
    app.wait("the server's answer", |app| {
        app.cx.update(|_, cx| launcher::is_shown(cx)) == shown
    });
    test_app::at_rest(&mut app.cx);
}

#[gpui::test]
fn a_release_shows_nothing_of_the_launcher(cx: &mut TestAppContext) {
    let mut app = release(cx);
    assert_eq!(route(&app), Route::Modpacks);
    app.wait_shown("more-0");
    assert!(app.shows("rail-apply") && app.shows("apply-0"));
    assert_eq!(first_page(&mut app), "Apply");
    assert!(!app.shows("play-pack-0") && !app.shows("entry-1"));
    app.click("more-0");
    app.wait_shown("menu-export");
    assert!(!app.shows("menu-worlds") && !app.shows("menu-game-settings"));

    go(&mut app, Route::Settings);
    app.wait_shown("settings");
    assert!(!app.shows("launcher-defaults") && !app.shows("games-import"));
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
    go(&mut app, Route::QuadrantId);

    let mut account = sign_in(&mut app, token, &["launcher"]);
    wait_until(true, &mut app);
    app.wait_shown("minecraft-section");
    go(&mut app, Route::Settings);
    app.wait_shown("launcher-defaults");
    assert!(app.shows("games-import") && app.shows("rail-apply"));
    assert_eq!(first_page(&mut app), "Play");
    go(&mut app, Route::QuadrantId);
    go(&mut app, Route::Modpacks);
    app.wait_shown("play-pack-0");
    app.click("play-pack-1");
    app.wait("the question", App::dialog_open);

    account.delete();
    account = sign_in(&mut app, token, &["another"]);
    wait_until(false, &mut app);
    assert_eq!(route(&app), Route::Modpacks);
    assert_eq!(first_page(&mut app), "Apply");
    assert!(!app.dialog_open() && !app.shows("play-pack-0"));
    assert!(app.shows("apply-0") && !app.shows("entry-1"));
    go(&mut app, Route::Settings);
    assert!(!app.shows("launcher-defaults") && !app.shows("games-import"));
    go(&mut app, Route::QuadrantId);
    assert!(!app.shows("minecraft-section"));

    // The instance was left alone.
    account.delete();
    account = sign_in(&mut app, token, &["launcher"]);
    wait_until(true, &mut app);
    app.wait_shown("minecraft-section");
    go(&mut app, Route::Modpacks);
    app.wait_shown("entry-1");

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
    wait_until(true, &mut app);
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
    wait_until(false, &mut app);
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
    wait_until(true, &mut app);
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
    wait_until(false, &mut app);
    assert!(!app.dialog_open());
    // The first one was answered already.
    assert_eq!(*answers.borrow(), ["confirmed", "cancelled"]);
    assert!(!ask(&mut app), "it could be asked for just before");
}

#[gpui::test]
fn a_tag_on_a_modpacks_page_finds_what_has_it(cx: &mut TestAppContext) {
    let mut app = release(cx);
    app.has_pack("Zeta");
    let host = app.host();
    host.change_note("Pack", None, |note| note.tags.push("lan".into()))
        .unwrap();
    app.cx.update(|_, cx| LocalPacks::changed(cx));
    go(&mut app, Route::Modpacks);
    app.wait_shown("tag-lan");
    app.go("pack-0");
    app.wait_shown("pack-header");
    app.go("tag-lan");
    app.wait_shown("clear-list-search");
    assert!(!app.shows("pack-header"));
    app.wait("the other one to go", |app| !app.shows("pack-1"));
    assert!(app.shows("pack-0"));
}

/// What is open stays, unless it is of the launcher.
#[gpui::test]
fn an_open_page_follows_the_launcher(cx: &mut TestAppContext) {
    let token = "rollout-open";
    let mut app = release(cx);
    app.has_pack_with("Pack", json!([sodium()]));
    let page = |app: &mut App<QuadrantApp>| {
        let page = app.page.clone();
        app.cx.update(|window, cx| {
            let page = page.update(cx, |app, cx| app.page(Route::Modpacks, window, cx));
            let Page::Modpacks(page) = page else {
                panic!("another page")
            };
            page.clone()
        })
    };
    let title = |app: &mut App<QuadrantApp>| {
        let page = page(app);
        page.read_with(&app.cx, |page, cx| page.title(cx))
    };
    app.go("pack-0");
    assert_eq!(title(&mut app), Some("Pack".into()));
    let modpacks = page(&mut app);
    modpacks.update_in(&mut app.cx, |page, window, cx| {
        page.focus_search(window, cx)
    });
    app.cx.simulate_input("nothing");
    app.wait_shown("no-matching-mods");
    assert!(app.shows("pack-header"));

    let mut account = sign_in(&mut app, token, &["launcher"]);
    wait_until(true, &mut app);
    assert_eq!(title(&mut app), Some("Pack".into()));
    assert!(app.shows("tabWorlds") && !app.shows("pack-header"));
    assert!(app.shows("no-matching-mods"), "what is typed stays");
    app.click("tabWorlds");
    account.delete();
    account = sign_in(&mut app, token, &[]);
    wait_until(false, &mut app);
    assert_eq!(title(&mut app), Some("Pack".into()));
    assert!(app.shows("pack-header") && !app.shows("tabWorlds"));
    assert!(app.shows("no-matching-mods"));
    account.delete();
    account = sign_in(&mut app, token, &["launcher"]);
    wait_until(true, &mut app);
    app.go("back");
    app.wait_shown("play-pack-1");

    app.click("entry-1");
    test_app::at_rest(&mut app.cx);
    assert!(app.shows("play-pack-open"));
    assert_eq!(title(&mut app), Some("Survival".into()));
    account.delete();
    account = sign_in(&mut app, token, &[]);
    wait_until(false, &mut app);
    assert_eq!(title(&mut app), None);
    assert!(app.shows("pack-0") && !app.shows("play-pack-open"));

    account.delete();
    account = sign_in(&mut app, token, &["launcher"]);
    wait_until(true, &mut app);
    app.click("create");
    app.wait_shown("new-minecraft");
    account.delete();
    sign_in(&mut app, token, &[]);
    wait_until(false, &mut app);
    assert!(!app.shows("new-minecraft"));
    app.click("create");
    app.wait("the question for a modpack", App::dialog_open);
}

/// Its entries would open what isn't there without the launcher.
#[gpui::test]
fn an_open_menu_goes_with_the_launcher(cx: &mut TestAppContext) {
    let token = "rollout-menu";
    let mut app = release(cx);
    let mut account = sign_in(&mut app, token, &["launcher"]);
    wait_until(true, &mut app);
    let host = app.host();
    host.launcher()
        .bind_modpack("Pack", Some("Survival"))
        .unwrap();
    app.cx.update(|_, cx| Instances::changed(cx));
    app.wait("one entry", |app| !app.shows("entry-1"));
    app.click("more-0");
    app.wait_shown("menu-game-settings");
    account.delete();
    account = sign_in(&mut app, token, &[]);
    wait_until(false, &mut app);
    assert!(app.shows("more-0") && !app.shows("menu-game-settings"));

    let page = app.page.clone();
    app.cx.update(|window, cx| {
        let page = page.update(cx, |app, cx| app.page(Route::Modpacks, window, cx));
        let Page::Modpacks(page) = page else {
            panic!("another page")
        };
        page.clone().update(cx, |page, cx| {
            page.open_instance("Survival".into(), Tab::GameSettings, window, cx)
        });
    });
    test_app::at_rest(&mut app.cx);
    assert!(app.shows("pack-0") && !app.shows("play-pack-open"));
    account.delete();
}
