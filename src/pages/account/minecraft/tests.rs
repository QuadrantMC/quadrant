use gpui::{Entity, TestAppContext, VisualTestContext};
use httpmock::{
    Method::{DELETE, GET, POST, PUT},
    Mock,
};
use quadrant_core::account::{
    id::AccountInfo,
    minecraft::{
        envelope::Envelope,
        secret::{Password, Secret},
    },
};
use quadrant_host::test_support;
use serde_json::{Value, json};

use super::*;
use crate::{
    i18n::{Locale, tests::in_locale},
    pages::account::AccountPage,
    session::Session,
    test_app::{self, stand_in, wait_for},
};

const API: &str = "/account/minecraft";

/// The Account page of someone whose token is the test's own, over a server
/// that answers for that token.
struct App {
    _dir: tempfile::TempDir,
    token: &'static str,
    page: Entity<AccountPage>,
    cx: VisualTestContext,
}

fn info() -> AccountInfo {
    AccountInfo {
        id: "user-1".into(),
        name: "Alex".into(),
        email: String::new(),
        quadrant_sync_limit: 1,
        quadrant_share_limit: 1,
        login: "alex".into(),
        notifications: Vec::new(),
        can_upload_mods: false,
        features: Vec::new(),
    }
}

pub fn on(connection: Value) -> Value {
    json!({ "enabled": true, "connection": connection })
}

pub fn connection(protection: &str, name: Option<&str>) -> Value {
    json!({
        "protection": protection,
        "revision": 1,
        "needs_reconnect": false,
        "uuid": name.map(|_| "069a79f4-44e9-4726-a5be-fca90e38aaf5"),
        "name": name,
        "connected_at": 1_796_083_200,
    })
}

/// Answers `status` with `body`, if it isn't null, to requests that carry
/// `token`.
pub fn serve(
    token: &str,
    method: httpmock::Method,
    path: &str,
    status: u16,
    body: Value,
) -> Mock<'static> {
    stand_in().mock(|when, then| {
        when.method(method)
            .path(path)
            .header("authorization", format!("Bearer {token}"));
        let then = then.status(status);
        if !body.is_null() {
            then.json_body(body);
        }
    })
}

impl App {
    /// Opens the page once `account` answers for the connection.
    fn open(
        token: &'static str,
        account: (u16, Value),
        cx: &mut TestAppContext,
    ) -> (Self, Mock<'static>) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) =
            test_app::open_showing(&["launcher"], dir.path(), cx, |_, cx| AccountPage::new(cx));
        // The session's own check would start the background work, and finds
        // nobody signed in.
        wait_for(&mut cx, "the session", |cx| {
            cx.update(|_, cx| {
                matches!(
                    Session::global(cx).read(cx).account(),
                    Loadable::Ready(None)
                )
            })
        });
        let status = serve(token, GET, API, account.0, account.1);
        let account = json!({
            "id": "user-1", "name": "Alex", "email": "", "login": "alex",
            "quadrant_sync_limit": 1, "quadrant_share_limit": 1, "notifications": [],
        });
        serve(token, GET, "/account/info/get", 200, account);
        cx.update(|window, cx| {
            window.activate_window();
            let host = Backend::global(cx).host();
            test_support::sign_in(&host, token).unwrap();
            Session::global(cx).update(cx, |session, cx| session.preview_signed_in(info(), cx));
        });
        let mut app = Self {
            _dir: dir,
            token,
            page,
            cx,
        };
        app.wait("the account", |app| {
            app.page.read_with(&app.cx, |page, cx| {
                let (_, section) = page.minecraft.as_ref().expect("someone is signed in");
                !matches!(section.read(cx).account, Loadable::Loading)
            })
        });
        (app, status)
    }

    /// Has the server answer something else for the connection.
    fn now_serve(&self, mut status: Mock<'static>, account: Value) {
        status.delete();
        serve(self.token, GET, API, 200, account);
    }

    #[track_caller]
    fn wait(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        for _ in 0..400 {
            self.cx.run_until_parked();
            if done(self) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("timed out waiting for {what}");
    }

    #[track_caller]
    fn wait_shown(&mut self, part: &'static str) {
        self.wait(part, |app| app.shows(part));
    }

    fn shows(&mut self, part: &'static str) -> bool {
        self.cx.run_until_parked();
        self.cx.debug_bounds(part).is_some()
    }

    #[track_caller]
    fn click(&mut self, part: &'static str) {
        self.cx.run_until_parked();
        let at = self.cx.debug_bounds(part).expect(part).center();
        self.cx.simulate_click(at, Default::default());
        self.cx.run_until_parked();
    }

    #[track_caller]
    fn write(&mut self, field: &'static str, text: &str) {
        self.click(field);
        self.cx.simulate_keystrokes("ctrl-a backspace");
        self.cx.simulate_input(text);
        self.cx.run_until_parked();
    }

    fn dialog_open(&mut self) -> bool {
        use gpui_component::WindowExt as _;
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.has_active_dialog(cx))
    }

    fn told(&mut self) -> Option<SharedString> {
        self.cx.update(|_, cx| snackbar::text(cx))
    }

    /// Serves a sign-in at Microsoft and what follows it. `minecraft` is the
    /// answer to the last step, the player's profile.
    fn serve_microsoft(&self, state: &'static str, minecraft: (u16, Value)) {
        let token = self.token;
        let start = json!({
            "authorize_url": format!("https://login.microsoftonline.com/authorize?state={state}"),
            "state": state,
        });
        serve(token, POST, "/account/minecraft/connect/start", 200, start);
        serve_xbox(token, minecraft);
    }

    /// Answers the waiting connection as the browser does.
    fn answer(&mut self, target: &str) {
        use std::io::{Read as _, Write as _};
        for port in quadrant_host::sign_in::PORTS {
            let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port)) else {
                continue;
            };
            write!(stream, "GET {target} HTTP/1.1\r\n\r\n").unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            if response.starts_with("HTTP/1.1 200") {
                return;
            }
        }
        panic!("nobody waits for the browser");
    }

    fn microsoft_opened(&mut self) {
        self.wait("the browser", |app| {
            let opened = app.cx.opened_url();
            opened.is_some_and(|url| url.starts_with("https://login.microsoftonline.com/"))
        });
    }
}

/// Xbox Live and Minecraft for the Microsoft access token `ms-<token>`.
pub fn serve_xbox(token: &str, minecraft: (u16, Value)) {
    let xbox = |path: &'static str, asks: String, body: Value| {
        stand_in().mock(|when, then| {
            when.method(POST).path(path).body_includes(asks);
            then.status(200).json_body(body);
        });
    };
    let claims = json!({ "xui": [{ "uhs": "hash" }] });
    xbox(
        "/user/authenticate",
        format!("\"d=ms-{token}\""),
        json!({ "Token": format!("xbox-{token}"), "DisplayClaims": claims }),
    );
    xbox(
        "/xsts/authorize",
        format!("\"xbox-{token}\""),
        json!({ "Token": format!("xsts-{token}"), "DisplayClaims": claims }),
    );
    let session = format!("game-{token}");
    xbox(
        "/authentication/login_with_xbox",
        format!(";xsts-{token}\""),
        json!({ "access_token": session, "expires_in": 86400 }),
    );
    serve(
        &session,
        GET,
        "/minecraft/profile",
        minecraft.0,
        minecraft.1,
    );
}

pub fn notch() -> (u16, Value) {
    let profile = json!({ "id": "069a79f444e94726a5befca90e38aaf5", "name": "Notch" });
    (200, profile)
}

/// Serves a connection locked with `password`.
pub fn serve_locked(token: &str, password: &str) {
    let password = Password::new(password.into()).unwrap();
    let refresh_token = Secret::new("refresh".into());
    let (envelope, _) = Envelope::seal(&refresh_token, &password, "user-1").unwrap();
    let sealed = json!({ "envelope": envelope.to_json(), "revision": 1 });
    serve(token, GET, "/account/minecraft/sealed", 200, sealed);
}

#[gpui::test]
fn nothing_is_shown_while_the_server_has_the_feature_off(cx: &mut TestAppContext) {
    let off = json!({ "enabled": false, "connection": null });
    let (mut app, _) = App::open("off", (200, off), cx);
    assert!(!app.shows("minecraft-section"));
}

#[gpui::test]
fn a_connection_can_be_removed_while_the_server_has_the_feature_off(cx: &mut TestAppContext) {
    let mut connected = connection("password", Some("Notch"));
    connected["needs_reconnect"] = true.into();
    let off = |connection: Value| json!({ "enabled": false, "connection": connection });
    let (mut app, status) = App::open("off-connected", (200, off(connected)), cx);
    let gone = serve("off-connected", DELETE, API, 200, Value::Null);
    app.wait_shown("minecraft-disconnect");
    for part in [
        "minecraft-problem",
        "minecraft-unlock",
        "minecraft-connect-again",
        "minecraft-change-password",
        "minecraft-ask-every-time",
    ] {
        assert!(!app.shows(part), "{part} needs the server");
    }
    app.click("minecraft-disconnect");
    app.now_serve(status, off(Value::Null));
    app.click("confirm");
    app.wait("the card to go", |app| !app.shows("minecraft-section"));
    gone.assert();
}

#[gpui::test]
fn an_old_sign_in_isnt_renewed_for_a_feature_that_is_off(cx: &mut TestAppContext) {
    stand_in().mock(|when, then| {
        when.method(GET)
            .path("/account/minecraft/sealed")
            .header("authorization", "Bearer old-off");
        then.status(404)
            .body("Minecraft accounts are not available");
    });
    let (mut app, _) = App::open("old-off", (403, json!("Missing scope")), cx);
    assert!(!app.shows("minecraft-section"));
}

#[gpui::test]
fn nothing_is_shown_at_a_server_from_before_the_feature(cx: &mut TestAppContext) {
    let (mut app, _) = App::open("too-old", (404, Value::Null), cx);
    assert!(!app.shows("minecraft-section"));
}

#[gpui::test]
fn signing_out_takes_the_section_away(cx: &mut TestAppContext) {
    let (mut app, _) = App::open("signs-out", (200, on(Value::Null)), cx);
    app.wait_shown("minecraft-section");
    app.cx
        .update(|_, cx| InFlight::start(super::super::SignOut, cx));
    app.wait("signing out", |app| {
        app.page
            .read_with(&app.cx, |page, _| page.minecraft.is_none())
    });
    assert!(!app.shows("minecraft-section"));
}

#[gpui::test]
fn a_sign_in_from_before_the_feature_can_be_renewed(cx: &mut TestAppContext) {
    let (mut app, _) = App::open("no-scope", (403, json!("Missing scope")), cx);
    app.wait_shown("minecraft-sign-in-again");
    app.click("minecraft-sign-in-again");
    // The test's build has no Quadrant ID client, which is told.
    app.wait("the sign-in", |app| {
        app.told() == Some(t("signInNoCredentials"))
    });
    app.wait_shown("minecraft-sign-in-again");
}

#[gpui::test]
fn connecting_waits_for_the_browser_and_can_be_cancelled(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let (mut app, _) = App::open("cancels", (200, on(Value::Null)), cx);
    app.serve_microsoft("cancels", notch());
    app.wait_shown("minecraft-connect");
    app.click("minecraft-connect");
    assert_eq!(app.cx.opened_url(), None, "before the dialog is confirmed");
    app.click("confirm");
    app.microsoft_opened();
    app.click("minecraft-cancel");
    app.wait_shown("minecraft-connect");
    assert_eq!(app.told(), None);
    assert!(!app.shows("minecraft-problem"));
}

#[gpui::test]
fn a_moment_without_quadrant_id_doesnt_end_a_connection_under_way(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let (mut app, _) = App::open("blips", (200, on(Value::Null)), cx);
    app.serve_microsoft("blips", notch());
    app.wait_shown("minecraft-connect");
    app.click("minecraft-connect");
    app.click("confirm");
    app.microsoft_opened();
    app.cx.update(|_, cx| {
        let session = Session::global(cx);
        session.update(cx, |session, cx| session.preview_failed(cx));
    });
    app.cx.run_until_parked();
    app.cx.update(|_, cx| {
        let session = Session::global(cx);
        session.update(cx, |session, cx| session.preview_signed_in(info(), cx));
    });
    app.wait_shown("minecraft-cancel");
    app.answer("/?error=access_denied&state=blips");
    app.wait_shown("minecraft-problem");
}

/// Connects again with a password and the switch for asking every time turned
/// to its other side.
fn connect_again_asking_otherwise(app: &mut App) {
    app.click("minecraft-connect-again");
    app.write("minecraft-new-password", "hunter22");
    app.write("minecraft-repeat-password", "hunter22");
    app.click("minecraft-connect-ask-every-time");
    app.click("confirm");
    assert!(!app.dialog_open());
}

fn asks_every_time(app: &mut App) -> bool {
    app.cx.update(|_, cx| {
        let host = Backend::global(cx).host();
        host.minecraft().asks_every_time().unwrap()
    })
}

#[gpui::test]
fn asking_every_time_changes_only_with_the_connection(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let connected = connection("password", Some("Notch"));
    let (mut app, _) = App::open("keeps-asking", (200, on(connected)), cx);
    app.wait_shown("minecraft-connect-again");
    let start = "/account/minecraft/connect/start";
    let mut busy = serve("keeps-asking", POST, start, 429, Value::Null);
    connect_again_asking_otherwise(&mut app);
    app.wait_shown("minecraft-problem");
    assert!(!asks_every_time(&mut app), "nothing was connected");
    busy.delete();

    app.click("minecraft-ask-every-time");
    app.wait("the switch", asks_every_time);
    app.serve_microsoft("keeps-asking", notch());
    app.page.update(&mut app.cx, |page, cx| page.revalidate(cx));
    app.wait("the switch to show it", |app| {
        app.page.read_with(&app.cx, |page, cx| {
            let (_, section) = page.minecraft.as_ref().unwrap();
            matches!(
                section.read(cx).account,
                Loadable::Ready(Account::On {
                    asks_every_time: true,
                    ..
                })
            )
        })
    });
    connect_again_asking_otherwise(&mut app);
    app.microsoft_opened();
    app.click("minecraft-cancel");
    app.wait_shown("minecraft-connect-again");
    assert!(asks_every_time(&mut app));
}

#[gpui::test]
fn a_refusal_in_the_browser_is_explained(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let (mut app, _) = App::open("refuses", (200, on(Value::Null)), cx);
    app.serve_microsoft("refuses", notch());
    app.wait_shown("minecraft-connect");
    app.click("minecraft-connect");
    app.click("confirm");
    app.microsoft_opened();
    app.answer("/?error=access_denied&state=refuses");
    app.wait_shown("minecraft-problem");
    let reason = "The sign-in was not completed: access_denied";
    assert_eq!(app.told(), Some(reason.into()));
    assert!(app.shows("minecraft-connect"));
}

#[gpui::test]
fn connecting_has_no_password_unless_asked_for(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let (mut app, status) = App::open("plain", (200, on(Value::Null)), cx);
    app.serve_microsoft("plain", notch());
    let finish = stand_in().mock(|when, then| {
        when.method(POST)
            .path("/account/minecraft/connect/finish")
            .header("authorization", "Bearer plain")
            .json_body(json!({ "code": "code", "state": "plain", "protection": "server" }));
        then.status(200).json_body(json!({
            "access_token": "ms-plain", "expires_in": 3600,
            "connection": connection("server", None),
        }));
    });
    let connected = connection("server", Some("Notch"));
    serve(
        "plain",
        PUT,
        "/account/minecraft/profile",
        200,
        connected.clone(),
    );
    app.wait_shown("minecraft-connect");
    app.click("minecraft-connect");
    assert!(!app.shows("minecraft-new-password"));
    app.click("confirm");
    app.microsoft_opened();
    app.now_serve(status, on(connected));
    app.answer("/?code=code&state=plain");
    app.wait_shown("minecraft-disconnect");
    finish.assert();
    assert_eq!(app.told(), Some(t("minecraftConnected")));
    assert!(app.shows("minecraft-add-password"));
}

#[gpui::test]
fn a_short_password_is_noted_and_accepted(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let (mut app, status) = App::open("locks", (200, on(Value::Null)), cx);
    app.serve_microsoft("locks", notch());
    stand_in().mock(|when, then| {
        when.method(POST)
            .path("/account/minecraft/connect/finish")
            .header("authorization", "Bearer locks")
            .json_body(json!({ "code": "code", "state": "locks", "protection": "password" }));
        then.status(200).json_body(json!({
            "access_token": "ms-locks", "expires_in": 3600, "refresh_token": "refresh",
        }));
    });
    let connected = connection("password", Some("Notch"));
    let sealed = serve(
        "locks",
        PUT,
        "/account/minecraft/sealed",
        200,
        connected.clone(),
    );
    app.wait_shown("minecraft-connect");
    app.click("minecraft-connect");
    app.click("minecraft-protect");
    app.click("confirm");
    assert!(app.dialog_open(), "a password is missing");
    app.write("minecraft-new-password", "abc");
    assert!(app.shows("minecraft-short-password"));
    app.write("minecraft-repeat-password", "abd");
    app.click("confirm");
    assert!(app.dialog_open(), "they differ");
    app.write("minecraft-repeat-password", "abc");
    app.click("minecraft-connect-ask-every-time");
    app.click("confirm");
    assert!(!app.dialog_open());
    app.microsoft_opened();
    app.now_serve(status, on(connected));
    app.answer("/?code=code&state=locks");
    app.wait_shown("minecraft-change-password");
    sealed.assert();
    assert!(asks_every_time(&mut app));
}

#[gpui::test]
fn a_new_computer_asks_for_the_password_until_it_is_right(cx: &mut TestAppContext) {
    let connected = connection("password", Some("Notch"));
    let (mut app, _) = App::open("unlocks", (200, on(connected.clone())), cx);
    serve_locked("unlocks", "hunter22");
    let tokens = json!({ "access_token": "ms-unlocks", "expires_in": 3600, "refresh_token": "r" });
    serve("unlocks", POST, "/account/minecraft/token", 200, tokens);
    serve("unlocks", PUT, "/account/minecraft/sealed", 200, connected);
    serve_xbox("unlocks", notch());
    app.wait_shown("minecraft-unlock");
    app.click("minecraft-unlock");
    app.write("minecraft-current-password", "hunter23");
    app.click("confirm");
    app.wait("the refusal", |app| {
        app.told() == Some(t("errorMinecraftWrongPassword"))
    });
    assert!(app.dialog_open(), "to try again");
    app.write("minecraft-current-password", "hunter22");
    app.click("confirm");
    app.wait("the dialog to close", |app| !app.dialog_open());
    app.wait("the unlocked account", |app| !app.shows("minecraft-unlock"));
    assert_eq!(app.told(), Some(t("minecraftUnlocked")));
    assert!(app.shows("minecraft-remove-password"));
}

#[gpui::test]
fn turning_the_password_off_takes_the_password(cx: &mut TestAppContext) {
    let locked = connection("password", Some("Notch"));
    let (mut app, status) = App::open("opens", (200, on(locked)), cx);
    serve_locked("opens", "hunter22");
    let open = connection("server", Some("Notch"));
    let unseal = stand_in().mock(|when, then| {
        when.method(POST)
            .path("/account/minecraft/unseal")
            .header("authorization", "Bearer opens")
            .json_body(json!({ "refresh_token": "refresh", "expected_revision": 1 }));
        then.status(200).json_body(open.clone());
    });
    app.wait_shown("minecraft-remove-password");
    app.click("minecraft-remove-password");
    app.click("confirm");
    assert!(app.dialog_open(), "the password is missing");
    app.write("minecraft-current-password", "hunter22");
    app.now_serve(status, on(open));
    app.click("confirm");
    app.wait_shown("minecraft-add-password");
    unseal.assert();
    assert!(!app.dialog_open());
}

#[gpui::test]
fn a_changed_password_is_typed_twice(cx: &mut TestAppContext) {
    let locked = connection("password", Some("Notch"));
    let (mut app, _) = App::open("changes", (200, on(locked.clone())), cx);
    serve_locked("changes", "hunter22");
    let stored = serve("changes", PUT, "/account/minecraft/sealed", 200, locked);
    app.wait_shown("minecraft-change-password");
    app.click("minecraft-change-password");
    app.write("minecraft-current-password", "hunter22");
    app.write("minecraft-new-password", "correct horse");
    app.click("confirm");
    assert!(app.dialog_open() && stored.calls() == 0);
    app.write("minecraft-repeat-password", "correct horse");
    assert!(!app.shows("minecraft-short-password"));
    app.click("confirm");
    app.wait("the change", |app| {
        app.told() == Some(t("minecraftPasswordChanged"))
    });
    stored.assert();
    assert!(!app.dialog_open());
}

#[gpui::test]
fn a_sign_in_microsoft_ended_asks_to_connect_again(cx: &mut TestAppContext) {
    let mut ended = connection("server", Some("Notch"));
    ended["needs_reconnect"] = true.into();
    let (mut app, _) = App::open("ended", (200, on(ended)), cx);
    app.wait_shown("minecraft-problem");
    assert!(app.shows("minecraft-connect-again"));
    assert!(!app.shows("minecraft-add-password"));
}

#[gpui::test]
fn a_locked_sign_in_microsoft_ended_asks_so_until_it_is_replaced(cx: &mut TestAppContext) {
    let locked = connection("password", Some("Notch"));
    let (mut app, status) = App::open("ended-locked", (200, on(locked.clone())), cx);
    serve_locked("ended-locked", "hunter22");
    stand_in().mock(|when, then| {
        when.method(POST)
            .path("/account/minecraft/token")
            .header("authorization", "Bearer ended-locked");
        then.status(409)
            .header("X-Quadrant-Error-Code", "minecraft_reconnect_needed")
            .body("Connect again");
    });
    app.wait_shown("minecraft-unlock");
    app.click("minecraft-unlock");
    app.write("minecraft-current-password", "hunter22");
    app.click("confirm");
    app.wait_shown("minecraft-problem");
    assert!(!app.shows("minecraft-unlock") && !app.dialog_open());

    // Keeping the password is what connecting again starts from.
    app.click("minecraft-connect-again");
    assert!(app.shows("minecraft-new-password"));
    app.click("minecraft-protect");
    assert!(app.shows("minecraft-password-dropped"));
    app.click("cancel");

    // Another computer connected again.
    let mut newer = locked;
    newer["revision"] = 2.into();
    app.now_serve(status, on(newer));
    app.page.update(&mut app.cx, |page, cx| page.revalidate(cx));
    app.wait("the new state", |app| !app.shows("minecraft-problem"));
    assert!(app.shows("minecraft-change-password"));
}

#[gpui::test]
fn an_account_xbox_turns_away_stays_connected_and_can_be_tried_again(cx: &mut TestAppContext) {
    let unnamed = connection("server", None);
    let (mut app, status) = App::open("no-java", (200, on(unnamed)), cx);
    let tokens = json!({ "access_token": "ms-no-java", "expires_in": 3600 });
    serve("no-java", POST, "/account/minecraft/token", 200, tokens);
    let mut refusal = stand_in().mock(|when, then| {
        when.method(POST)
            .path("/user/authenticate")
            .body_includes("\"d=ms-no-java\"");
        then.status(401)
            .json_body(json!({ "XErr": 2_148_916_233_u64 }));
    });
    app.wait_shown("minecraft-check");
    app.click("minecraft-check");
    app.wait_shown("minecraft-problem");
    assert_eq!(app.told(), Some(t("errorMinecraftNoXboxAccount")));

    refusal.delete();
    serve_xbox("no-java", notch());
    let named = connection("server", Some("Notch"));
    serve(
        "no-java",
        PUT,
        "/account/minecraft/profile",
        200,
        named.clone(),
    );
    app.now_serve(status, on(named));
    app.click("minecraft-check");
    app.wait("the check", |app| app.told() == Some(t("minecraftChecked")));
    app.wait("the new state", |app| !app.shows("minecraft-problem"));
}

#[gpui::test]
fn a_connected_account_can_be_checked_with_microsoft(cx: &mut TestAppContext) {
    let connected = connection("server", Some("Notch"));
    let (mut app, status) = App::open("revoked", (200, on(connected.clone())), cx);
    stand_in().mock(|when, then| {
        when.method(POST)
            .path("/account/minecraft/token")
            .header("authorization", "Bearer revoked");
        then.status(409)
            .header("X-Quadrant-Error-Code", "minecraft_reconnect_needed")
            .body("Connect again");
    });
    app.wait_shown("minecraft-check");
    assert!(!app.shows("minecraft-problem"));
    let mut ended = connected;
    ended["needs_reconnect"] = true.into();
    app.now_serve(status, on(ended));
    app.click("minecraft-check");
    app.wait_shown("minecraft-problem");
    app.wait("the check to go", |app| !app.shows("minecraft-check"));
}

#[gpui::test]
fn a_check_takes_the_password_that_is_asked_for_every_time(cx: &mut TestAppContext) {
    let connected = connection("password", Some("Notch"));
    let (mut app, _) = App::open("asks", (200, on(connected.clone())), cx);
    serve_locked("asks", "hunter22");
    let tokens = json!({ "access_token": "ms-asks", "expires_in": 3600, "refresh_token": "r" });
    let renewed = serve("asks", POST, "/account/minecraft/token", 200, tokens);
    serve("asks", PUT, "/account/minecraft/sealed", 200, connected);
    serve_xbox("asks", notch());
    app.wait_shown("minecraft-unlock");
    app.click("minecraft-ask-every-time");
    app.wait("the switch", asks_every_time);
    app.click("minecraft-unlock");
    app.write("minecraft-current-password", "hunter22");
    app.click("confirm");
    app.wait_shown("minecraft-check");
    app.click("minecraft-check");
    app.write("minecraft-current-password", "hunter22");
    app.click("confirm");
    app.wait("the dialog to close", |app| !app.dialog_open());
    assert_eq!(renewed.calls(), 2);
}

#[gpui::test]
fn disconnecting_asks_first(cx: &mut TestAppContext) {
    let connected = connection("server", Some("Notch"));
    let (mut app, status) = App::open("leaves", (200, on(connected)), cx);
    let gone = serve("leaves", DELETE, API, 200, Value::Null);
    app.wait_shown("minecraft-disconnect");
    app.click("minecraft-disconnect");
    app.click("cancel");
    assert_eq!(gone.calls(), 0);
    app.click("minecraft-disconnect");
    app.now_serve(status, on(Value::Null));
    app.click("confirm");
    app.wait_shown("minecraft-connect");
    gone.assert();
    assert_eq!(app.told(), Some(t("minecraftDisconnected")));
}

#[gpui::test]
fn signing_in_to_another_account_starts_over(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let (mut app, _) = App::open("first", (200, on(Value::Null)), cx);
    app.serve_microsoft("first", notch());
    app.wait_shown("minecraft-connect");
    app.click("minecraft-connect");
    app.click("confirm");
    app.microsoft_opened();
    app.cx.update(|_, cx| {
        let other = AccountInfo {
            id: "user-2".into(),
            ..info()
        };
        Session::global(cx).update(cx, |session, cx| session.preview_signed_in(other, cx));
    });
    app.wait_shown("minecraft-connect");
    // The wait for the first one's browser is over too.
    app.wait("the port", |_| {
        quadrant_host::sign_in::PORTS
            .take(1)
            .all(|port| std::net::TcpListener::bind(("127.0.0.1", port)).is_ok())
    });
}

#[gpui::test]
fn passwords_are_masked(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| gpui::Empty);
    let input = cx.update(dialogs::password_input);
    input.update(&mut cx, |input, _| {
        assert!(input.presentation().is_masked());
    });
}

#[test]
fn every_failure_has_words_in_every_language() {
    let failures = || {
        [
            MinecraftError::Unavailable,
            MinecraftError::SignInAgain,
            MinecraftError::NotConnected,
            MinecraftError::PasswordRequired,
            MinecraftError::WrongPassword,
            MinecraftError::ReconnectNeeded,
            MinecraftError::Changed,
            MinecraftError::UpdateNeeded,
            MinecraftError::Damaged,
            MinecraftError::NoXboxAccount,
            MinecraftError::CountryUnavailable,
            MinecraftError::AdultVerification,
            MinecraftError::ChildAccount,
            MinecraftError::NotApproved,
            MinecraftError::NoMinecraft,
        ]
    };
    let said: Vec<_> = Locale::ALL
        .into_iter()
        .flat_map(|locale| in_locale(locale, || failures().map(op::words)))
        .collect();
    for (index, words) in said.iter().enumerate() {
        assert!(words.contains(' '), "{words} is a key");
        assert!(!said[..index].contains(words), "{words} is said twice");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_section_fits_every_window() {
    test_app::at_every_size(|locale, page| {
        let mut cx = test_app::with_real_text();
        let locked = connection("password", Some("Notch"));
        let (mut app, _) = App::open("fits", (200, on(locked)), &mut cx);
        app.cx.simulate_resize(gpui::size(page, gpui::px(700.)));
        app.wait_shown("minecraft-unlock");
        let section = app.cx.debug_bounds("minecraft-section").unwrap();
        for part in [
            "minecraft-unlock",
            "minecraft-change-password",
            "minecraft-remove-password",
            "minecraft-connect-again",
            "minecraft-disconnect",
        ] {
            let part = app.cx.debug_bounds(part).expect(part);
            assert!(
                section.left() <= part.left() && part.right() <= section.right(),
                "{locale:?} {page}: {part:?} leaves {section:?}"
            );
        }
        app.click("minecraft-connect-again");
        let confirm = app.cx.debug_bounds("confirm").unwrap();
        assert!(
            confirm.bottom() <= gpui::px(700.),
            "{locale:?} {page}: {confirm:?}"
        );
    });
}
