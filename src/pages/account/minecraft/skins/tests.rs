use gpui::TestAppContext;
use httpmock::{
    Method::{POST, PUT},
    Mock,
};
use quadrant_core::account::minecraft::skin_image::{Picture as Pixels, SkinImage, SkinModel};
use serde_json::{Value, json};

use super::{super::Asks, *};
use crate::{
    pages::account::minecraft::tests::{
        App, SEALED, TOKEN, connection, on, serve, serve_locked, serve_xbox,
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
fn serve_minecraft(token: &'static str) {
    let tokens = json!({ "access_token": format!("ms-{token}"), "expires_in": 3600 });
    serve(token, POST, TOKEN, 200, tokens);
    serve_player(token);
}

fn serve_player(token: &'static str) {
    for (name, height, shade) in [("old", 64, 1), ("cape", 32, 2)] {
        stand_in().mock(|when, then| {
            when.path(format!("/texture/{token}-{name}"));
            then.status(200).body(png(height, shade));
        });
    }
    serve_xbox(token, (200, notch_in(token, "old", false)));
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

fn names(app: &App) -> Vec<String> {
    let skins = app.cx.read(|cx| {
        let host = Backend::global(cx).host();
        host.minecraft().skins().list().unwrap()
    });
    skins.iter().map(|skin| skin.name().to_string()).collect()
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
    app.wait("the refusal", |app| {
        !app.cx.read(|cx| InFlight::<Op>::is_any(cx, |_| true))
    });
    assert_eq!(refused.calls(), 1);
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
    app.wait("the slim arms", |app| {
        app.cx.read(|cx| {
            let host = Backend::global(cx).host();
            host.minecraft().skins().get("Autumn.png").unwrap().model == SkinModel::Slim
        })
    });
    app.wait("the change to end", |app| {
        !app.cx.read(|cx| InFlight::<Op>::is_any(cx, |_| true))
    });

    app.click("skin-more");
    app.wait_shown("skin-menu-rename");
    app.click("skin-menu-rename");
    app.write("skin-name", "Leaves");
    app.click("confirm");
    app.wait("the new name", |app| names(app) == ["Leaves"]);
    app.wait("the change to end", |app| {
        !app.cx.read(|cx| InFlight::<Op>::is_any(cx, |_| true))
    });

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

    std::fs::write(&picture, "no picture").unwrap();
    app.click("skin-add");
    app.cx
        .simulate_path_prompt_response(|_| Some(vec![picture.clone()]));
    app.wait("the refusal", |app| app.told() == Some(t("errorNotASkin")));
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
