mod synced;

use gpui::{Entity, TestAppContext};
use httpmock::{
    Method::{GET, POST, PUT},
    Mock,
};
use quadrant_core::account::minecraft::skin_image::{Picture as Pixels, SkinImage, SkinModel};
use serde_json::{Value, json};

use super::{super::Asks, *};
use crate::{
    pages::account::{
        Part,
        minecraft::tests::{App, SEALED, TOKEN, connection, on, serve, serve_locked, serve_xbox},
    },
    test_app::{self, stand_in},
};

const SKINS: &str = "/minecraft/profile/skins";

/// A picture that is `shade` all over.
fn png(height: u32, shade: u8) -> Vec<u8> {
    let picture = Pixels {
        width: 64,
        height,
        pixels: [shade, 0, 0, 255].repeat(64 * height as usize),
    };
    picture.to_png().unwrap()
}

/// Notch, in the skin whose picture has the name `skin`, who owns a cape.
fn notch_in(token: &str, skin: &str, wears_cape: bool) -> Value {
    let at = |name: &str| stand_in().url(format!("/texture/{token}-{name}"));
    json!({
        "id": "069a79f444e94726a5befca90e38aaf5", "name": "Notch",
        "skins": [{ "id": "s", "state": "ACTIVE", "url": at(skin), "variant": "CLASSIC" }],
        "capes": [{
            "id": "migrator", "state": if wears_cape { "ACTIVE" } else { "INACTIVE" },
            "url": at("cape"), "alias": "Migrator",
        }],
    })
}

/// Minecraft for Notch, who wears a skin that this computer hasn't seen.
fn serve_minecraft(token: &'static str) -> Mock<'static> {
    let tokens = json!({ "access_token": format!("ms-{token}"), "expires_in": 3600 });
    serve(token, POST, TOKEN, 200, tokens);
    serve_player(token)
}

fn serve_player(token: &'static str) -> Mock<'static> {
    for (name, height, shade) in [("old", 64, 1), ("cape", 32, 2)] {
        stand_in().mock(|when, then| {
            when.path(format!("/texture/{token}-{name}"));
            then.status(200).body(png(height, shade));
        });
    }
    serve_xbox(token, (200, notch_in(token, "old", false)))
}

/// The page with Notch's skins, over a library that has "Autumn".
fn open(token: &'static str, protection: &str, cx: &mut TestAppContext) -> App {
    let connected = connection(protection, Some("Notch"));
    let (mut app, _) = App::open(token, (200, on(connected)), cx);
    app.cx.update(|_, cx| {
        let host = Backend::global(cx).host();
        let image = SkinImage::read(&png(64, 9)).unwrap();
        host.minecraft()
            .skins()
            .add("Autumn", &image, None)
            .unwrap();
    });
    app.page.update(&mut app.cx, |page, cx| {
        let (_, section) = page.minecraft.as_ref().unwrap();
        let account = connection(protection, Some("Notch"));
        let id = serde_json::from_value(account["id"].clone()).unwrap();
        let name = "Notch".to_string();
        section.update(cx, |_, cx| cx.emit(Asks::Skins { id, name }));
    });
    app.wait_shown("skins-page");
    app
}

fn answer_change(
    token: &str,
    method: httpmock::Method,
    path: &str,
    status: u16,
    body: Value,
) -> Mock<'static> {
    serve(&format!("game-{token}"), method, path, status, body)
}

fn kept(app: &App) -> Vec<Skin> {
    app.cx.read(|cx| {
        let host = Backend::global(cx).host();
        host.minecraft().skins().list().unwrap()
    })
}

fn names(app: &App) -> Vec<String> {
    let skins = kept(app).into_iter();
    skins.map(|skin| skin.name().to_string()).collect()
}

/// The skin that is in `file` now.
fn seen(app: &App, file: &str) -> SkinRef {
    let skins = kept(app);
    let skin = skins.iter().find(|skin| skin.file == file);
    skin.expect(file).as_seen()
}

#[gpui::test]
fn the_head_of_a_player_this_computer_never_saw_is_looked_up(cx: &mut TestAppContext) {
    let profile = serve_minecraft("faces");
    let connected = connection("server", Some("Notch"));
    let (mut app, _) = App::open("faces", (200, on(connected)), cx);
    app.wait_shown("minecraft-head");
    assert_eq!(names(&app), ["Skin"], "it is kept for the next time");

    let asked = profile.calls();
    app.page.update(&mut app.cx, |page, cx| page.revalidate(cx));
    app.wait_shown("minecraft-head");
    app.cx.run_until_parked();
    assert_eq!(profile.calls(), asked, "it is known now");
}

#[gpui::test]
fn a_skin_is_put_on_with_a_cape(cx: &mut TestAppContext) {
    serve_minecraft("wears");
    let mut app = open("wears", "server", cx);
    let title = app.page.read_with(&app.cx, |page, cx| page.title(cx));
    assert_eq!(title, Some("Skins of Notch".into()));
    // What is worn was added to the library.
    app.wait_shown("skin-1");
    app.wait_shown("cape-1");
    assert_eq!(names(&app), ["Autumn", "Skin"], "a name that tells nobody");
    assert!(!app.shows("skin-use"), "it is worn");

    let new = answer_change("wears", POST, SKINS, 200, notch_in("wears", "new", false));
    let cape = answer_change(
        "wears",
        PUT,
        "/minecraft/profile/capes/active",
        200,
        notch_in("wears", "new", true),
    );
    app.click("skin-0");
    app.click("cape-1");
    app.click("skin-use");
    app.wait("the change", |app| app.told() == Some(t("skinChanged")));
    app.wait("it to be worn", |app| !app.shows("skin-use"));
    assert_eq!((new.calls(), cape.calls()), (1, 1));
    assert_eq!(names(&app), ["Autumn", "Skin"], "the old one is kept");

    app.click("back");
    app.wait_shown("minecraft-section");
    assert!(!app.shows("skins-page"));
}

#[gpui::test]
fn after_too_many_changes_none_is_sent_for_a_while(cx: &mut TestAppContext) {
    serve_minecraft("hurries");
    let mut app = open("hurries", "server", cx);
    let refused = answer_change("hurries", POST, SKINS, 429, Value::Null);
    app.wait_shown("skin-1");
    app.wait_shown("cape-1");
    app.click("skin-0");
    app.click("skin-use");
    app.wait_shown("skins-paused");
    assert_eq!(app.told(), Some(t("errorMinecraftTooManyChanges")));
    app.click("skin-use");
    wait_idle(&mut app);
    assert_eq!(refused.calls(), 1);
}

/// Waits until nothing is done to a skin or a look any more.
#[track_caller]
fn wait_idle(app: &mut App) {
    app.wait("the changes to end", |app| {
        !app.cx.read(|cx| InFlight::<Op>::is_any(cx, |_| true))
    });
}

fn skins_page(app: &App) -> Entity<SkinsPage> {
    app.page.read_with(&app.cx, |page, _| match &page.part {
        Part::Skins(skins) => skins.clone(),
        _ => panic!("the skins aren't open"),
    })
}

fn on_page<R>(app: &mut App, read: impl FnOnce(&SkinsPage) -> R) -> R {
    let page = skins_page(app);
    page.read_with(&app.cx, |page, _| read(page))
}

impl App {
    /// Has the open page take the skin off.
    pub fn take_off_skin(&mut self) {
        let id = on_page(self, |page| page.id);
        self.cx.update(|_, cx| InFlight::start(Op::TakeOff(id), cx));
    }
}

#[gpui::test]
fn what_worked_of_an_outfit_is_shown_as_worn(cx: &mut TestAppContext) {
    let mut profile = serve_minecraft("half");
    let mut app = open("half", "server", cx);
    app.wait_shown("skin-1");
    app.wait_shown("cape-1");
    let asks = answer_change("half", POST, SKINS, 200, notch_in("half", "new", false));
    stand_in().mock(|when, then| {
        when.method(PUT)
            .path("/minecraft/profile/capes/active")
            .header("authorization", "Bearer game-half");
        then.status(429)
            .delay(std::time::Duration::from_millis(500));
    });
    app.click("skin-0");
    app.click("cape-1");
    app.click("skin-use");
    app.wait("the skin", |_| asks.calls() == 1);
    profile.delete();
    serve(
        "game-half",
        GET,
        "/minecraft/profile",
        200,
        notch_in("half", "new", false),
    );
    app.wait_shown("skins-paused");
    assert_eq!(
        on_page(&mut app, |page| page.worn().map(|skin| skin.file.clone())),
        Some("Autumn.png".into())
    );
}

/// Has Minecraft take half a second to put a skin on.
fn serve_slowly(token: &str) {
    stand_in().mock(|when, then| {
        when.method(POST)
            .path(SKINS)
            .header("authorization", format!("Bearer game-{token}"));
        then.status(200)
            .delay(std::time::Duration::from_millis(500))
            .json_body(notch_in(token, "new", false));
    });
}

#[gpui::test]
fn the_library_can_change_while_a_skin_is_put_on(cx: &mut TestAppContext) {
    serve_minecraft("beside");
    let mut app = open("beside", "server", cx);
    app.wait_shown("skin-1");
    app.wait_shown("cape-1");
    serve_slowly("beside");
    app.click("skin-0");
    app.click("skin-use");
    let wears = |app: &mut App| {
        app.cx
            .read(|cx| InFlight::<Op>::is_any(cx, Op::changes_look))
    };
    let start = |app: &mut App, file: &str| {
        let change = SkinChange {
            model: Some(SkinModel::Slim),
            ..SkinChange::default()
        };
        let skin = seen(app, file);
        app.cx
            .update(|_, cx| InFlight::start(Op::Change { skin, change }, cx))
    };
    assert!(wears(&mut app));
    assert!(!start(&mut app, "Autumn.png"), "it is being put on");
    assert!(start(&mut app, "Skin.png"));

    // What is picked meanwhile stays picked.
    app.click_meanwhile("skin-1");
    assert!(wears(&mut app), "it takes a while");
    wait_idle(&mut app);
    app.wait("the other skin", |app| {
        on_page(app, |page| {
            page.worn().is_some_and(|skin| skin.file == "Autumn.png")
        })
    });
    let shown = on_page(&mut app, |page| page.shown().map(|skin| skin.file.clone()));
    assert_eq!(shown, Some("Skin.png".into()));
}

#[gpui::test]
fn a_skin_that_is_being_put_on_is_renamed_afterwards(cx: &mut TestAppContext) {
    serve_minecraft("renames");
    let mut app = open("renames", "server", cx);
    app.wait_shown("skin-1");
    app.wait_shown("cape-1");
    serve_slowly("renames");
    app.click("skin-0");
    app.click("skin-more");
    app.wait_shown("skin-menu-rename");
    app.click("skin-menu-rename");
    app.write("skin-name", "Leaves");
    let page = skins_page(&app);
    app.cx.update(|_, cx| {
        page.update(cx, |page, cx| page.wear(cx));
    });
    app.click_meanwhile("confirm");
    app.wait_shown("skin-name");
    wait_idle(&mut app);
    app.click("confirm");
    app.wait("the new name", |app| names(app) == ["Leaves", "Skin"]);
}

#[gpui::test]
fn the_keyboard_picks_a_skin(cx: &mut TestAppContext) {
    serve_minecraft("typed");
    let mut app = open("typed", "server", cx);
    app.wait_shown("skin-1");
    app.wait_shown("cape-1");
    app.click("skin-1");
    test_app::press_keys("shift-tab space", &mut app.cx);
    let shown = on_page(&mut app, |page| page.shown().map(|skin| skin.file.clone()));
    assert_eq!(shown, Some("Autumn.png".into()));
}

#[gpui::test]
fn the_library_is_there_without_minecraft(cx: &mut TestAppContext) {
    serve("offline", POST, TOKEN, 503, Value::Null);
    let mut app = open("offline", "server", cx);
    app.wait_shown("skins-try-again");
    app.wait_shown("skin-0");
    assert!(!app.shows("skin-use") && !app.shows("cape-0"));
    app.click("skin-0");
    app.wait_shown("skin-slim");
    app.click("skin-slim");
    app.wait("the slim arms", |app| kept(app)[0].model == SkinModel::Slim);
    wait_idle(&mut app);

    app.click("skin-more");
    app.wait_shown("skin-menu-rename");
    app.click("skin-menu-rename");
    app.write("skin-name", "Leaves");
    app.click("confirm");
    app.wait("the new name", |app| names(app) == ["Leaves"]);
    wait_idle(&mut app);

    app.wait_shown("skin-more");
    app.click("skin-more");
    app.wait_shown("skin-menu-delete");
    app.click("skin-menu-delete");
    app.click("cancel");
    assert_eq!(names(&app), ["Leaves"]);
    app.click("skin-more");
    app.wait_shown("skin-menu-delete");
    app.click("skin-menu-delete");
    app.click("confirm");
    app.wait("it to go", |app| names(app).is_empty());
    app.wait("the page to follow", |app| !app.shows("skin-more"));
}

#[gpui::test]
fn a_picture_from_a_folder_is_added_and_picked(cx: &mut TestAppContext) {
    serve("adds", POST, TOKEN, 503, Value::Null);
    let mut app = open("adds", "server", cx);
    let dir = tempfile::tempdir().unwrap();
    let picture = dir.path().join("Robot.png");
    std::fs::write(&picture, png(64, 5)).unwrap();
    app.wait_shown("skin-0");
    app.click("skin-add");
    app.cx
        .simulate_path_prompt_response(|_| Some(vec![picture.clone()]));
    app.wait_shown("skin-1");
    app.wait_shown("skin-more");
    assert_eq!(names(&app), ["Autumn", "Robot"]);

    // One that is none doesn't keep the others out, and is named.
    let pictures = ["A.png", "bad.png", "C.png"].map(|name| dir.path().join(name));
    std::fs::write(&pictures[0], png(64, 6)).unwrap();
    std::fs::write(&pictures[1], "no picture").unwrap();
    std::fs::write(&pictures[2], png(64, 7)).unwrap();
    wait_idle(&mut app);
    app.click("skin-add");
    app.cx
        .simulate_path_prompt_response(|_| Some(pictures.to_vec()));
    let refusal = t_with(
        "skinsNotAdded",
        &[("names", "bad.png"), ("error", &t("errorNotASkin"))],
    );
    app.wait("the refusal", |app| app.told() == Some(refusal.clone()));
    assert_eq!(names(&app), ["A", "Autumn", "C", "Robot"]);
}

#[gpui::test]
fn a_locked_account_is_unlocked_from_its_skins(cx: &mut TestAppContext) {
    serve_player("shut");
    let tokens = json!({ "access_token": "ms-shut", "expires_in": 3600, "refresh_token": "r" });
    // As the real one: without the password there is no sign-in to use.
    for (has_it, status, body) in [(true, 200, tokens), (false, 409, Value::Null)] {
        stand_in().mock(|when, then| {
            when.method(POST)
                .path(TOKEN)
                .header("authorization", "Bearer shut")
                .is_true(move |request| request.body_string().contains("\"refresh\"") == has_it);
            then.status(status)
                .header("x-quadrant-error-code", "minecraft_password_required")
                .json_body(body);
        });
    }
    let sealed = connection("password", Some("Notch"));
    serve("shut", PUT, SEALED, 200, sealed);
    serve_locked("shut", "hunter22");
    let mut app = open("shut", "password", cx);
    app.wait_shown("skins-unlock");
    app.click("skins-unlock");
    app.write("minecraft-current-password", "hunter22");
    app.click("confirm");
    app.wait_shown("cape-1");
    assert!(!app.shows("skins-unlock"));
}

#[cfg(target_os = "linux")]
#[test]
fn the_skins_fit_every_window() {
    test_app::at_every_size(|locale, page| {
        let mut cx = test_app::with_real_text();
        serve_minecraft("fits-skins");
        let mut app = open("fits-skins", "server", &mut cx);
        app.cx.simulate_resize(gpui::size(page, gpui::px(700.)));
        app.wait_shown("cape-1");
        app.click("skin-0");
        for part in [
            "skin-add",
            "skins-more",
            "skins-look",
            "skins-choice",
            "skin-use",
            "skin-slim",
            "cape-1",
        ] {
            let part = app.cx.debug_bounds(part).expect(part);
            assert!(
                part.left() >= gpui::px(0.) && part.right() <= page,
                "{locale:?} {page}: {part:?}"
            );
        }
    });
}
