use gpui::{Entity, TestAppContext, VisualTestContext};
use httpmock::{
    Method::{DELETE, GET, POST, PUT},
    Mock,
};
use quadrant_core::account::{
    id::AccountInfo,
    minecraft::{
        envelope::{Envelope, Owner},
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
/// The id that [`connection`] has, and what is under it.
const ID: &str = "8b0f2c5e-6f0e-4a53-9d0a-0c5b9a1d7e42";
pub const SEALED: &str = "/account/minecraft/8b0f2c5e-6f0e-4a53-9d0a-0c5b9a1d7e42/sealed";
pub const TOKEN: &str = "/account/minecraft/8b0f2c5e-6f0e-4a53-9d0a-0c5b9a1d7e42/token";
const PROFILE: &str = "/account/minecraft/8b0f2c5e-6f0e-4a53-9d0a-0c5b9a1d7e42/profile";
/// Another connection's.
const OTHER: &str = "1d1b8a34-52c5-4a35-8d39-0a7f1c7f9b10";
/// What the first one is called after it was connected again.
const NEW: &str = "5c0e6f0b-93f5-4f0e-8a51-6d3f7b1c2a90";

/// The Account page of someone whose token is the test's own, over a server
/// that answers for that token.
pub struct App {
    _dir: tempfile::TempDir,
    token: &'static str,
    pub page: Entity<AccountPage>,
    pub cx: VisualTestContext,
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

/// The status with this connection, or with none for null.
pub fn on(connection: Value) -> Value {
    status(true, connection)
}

fn status(enabled: bool, connection: Value) -> Value {
    let connections = if connection.is_null() {
        Vec::new()
    } else {
        vec![connection]
    };
    json!({ "enabled": enabled, "connections": connections })
}

/// The status with [`connection`] and, after it, jeb_'s.
fn two(first: Value) -> Value {
    let second = json!({
        "id": OTHER, "is_default": false, "protection": "server", "revision": 7,
        "needs_reconnect": false, "uuid": "853c80ef-3c37-49fd-aa49-938b674adae6",
        "name": "jeb_", "connected_at": 1_796_083_300,
    });
    json!({ "enabled": true, "connections": [first, second] })
}

pub fn connection(protection: &str, name: Option<&str>) -> Value {
    json!({
        "id": ID,
        "is_default": true,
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
    pub fn open(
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
                !matches!(section.read(cx).accounts, Loadable::Loading)
            })
        });
        (app, status)
    }

    /// Has the server answer something else for the connection, once the page
    /// has read what it answered so far.
    #[track_caller]
    fn now_serve(&mut self, mut status: Mock<'static>, account: Value) {
        self.wait("the reading", |app| {
            app.page.read_with(&app.cx, |page, cx| {
                let section = page.minecraft.as_ref();
                section.is_none_or(|(_, section)| section.read(cx).reading.is_ready())
            })
        });
        status.delete();
        serve(self.token, GET, API, 200, account);
    }

    #[track_caller]
    pub fn wait(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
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
    pub fn wait_shown(&mut self, part: &'static str) {
        self.wait(part, |app| app.shows(part));
    }

    pub fn shows(&mut self, part: &'static str) -> bool {
        self.cx.run_until_parked();
        self.cx.debug_bounds(part).is_some()
    }

    #[track_caller]
    pub fn click(&mut self, part: &'static str) {
        test_app::click(&mut self.cx, part);
    }

    #[track_caller]
    pub fn click_meanwhile(&mut self, part: &'static str) {
        test_app::click_meanwhile(&mut self.cx, part);
    }

    #[track_caller]
    pub fn write(&mut self, field: &'static str, text: &str) {
        self.click(field);
        self.cx.simulate_keystrokes("secondary-a backspace");
        self.cx.simulate_input(text);
        self.cx.run_until_parked();
    }

    /// Asks for another account beside the ones that are connected.
    #[track_caller]
    fn connect_another(&mut self) {
        self.wait_shown("player-add");
        self.click("player-add");
        self.wait_shown("minecraft-connect-another");
        self.click("minecraft-connect-another");
    }

    /// Chooses `entry` in the menu of the first account.
    #[track_caller]
    fn choose(&mut self, entry: &'static str) {
        self.click("minecraft-menu-0");
        self.wait_shown(entry);
        self.click(entry);
    }

    /// Whether that menu has `entry` now.
    #[track_caller]
    fn offers(&mut self, entry: &'static str) -> bool {
        self.click("minecraft-menu-0");
        self.wait_shown("minecraft-menu-disconnect");
        let offered = self.shows(entry);
        self.cx.simulate_keystrokes("escape");
        self.wait("the menu to close", |app| {
            test_app::at_rest(&mut app.cx);
            !app.shows("minecraft-menu-disconnect")
        });
        offered
    }

    fn dialog_open(&mut self) -> bool {
        use gpui_component::WindowExt as _;
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.has_active_dialog(cx))
    }

    pub fn told(&mut self) -> Option<SharedString> {
        self.cx.update(|_, cx| snackbar::text(cx))
    }

    /// Serves a sign-in at Microsoft and what follows it. `minecraft` is the
    /// answer to the last step, the player's profile.
    fn serve_microsoft(&self, state: &'static str, minecraft: (u16, Value)) {
        let token = self.token;
        let start = json!({
            "id": ID,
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

/// Xbox Live and Minecraft for the Microsoft access token `ms-<token>`. Returns the last of them, the player's profile.
pub fn serve_xbox(token: &str, minecraft: (u16, Value)) -> Mock<'static> {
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
    )
}

pub fn notch() -> (u16, Value) {
    let profile = json!({ "id": "069a79f444e94726a5befca90e38aaf5", "name": "Notch" });
    (200, profile)
}

/// Serves a connection locked with `password`.
pub fn serve_locked(token: &str, password: &str) {
    let password = Password::new(password.into()).unwrap();
    let refresh_token = Secret::new("refresh".into());
    let owner = Owner::new("user-1", ConnectionId(ID.parse().unwrap()));
    let (envelope, _) = Envelope::seal(&refresh_token, &password, &owner).unwrap();
    let sealed = json!({ "envelope": envelope.to_json(), "revision": 1 });
    serve(token, GET, SEALED, 200, sealed);
}

/// Lets the first account be disconnected, which leaves `status`.
fn serve_disconnect(token: &str, status: Value) -> Mock<'static> {
    serve(token, DELETE, &format!("{API}/{ID}"), 200, status)
}

#[gpui::test]
fn nothing_is_shown_while_the_server_has_the_feature_off(cx: &mut TestAppContext) {
    let (mut app, _) = App::open("off", (200, status(false, Value::Null)), cx);
    assert!(!app.shows("minecraft-section"));
}

#[gpui::test]
fn a_connection_can_be_removed_while_the_server_has_the_feature_off(cx: &mut TestAppContext) {
    let mut connected = connection("password", Some("Notch"));
    connected["needs_reconnect"] = true.into();
    let off = |connection| status(false, connection);
    let (mut app, served) = App::open("off-connected", (200, off(connected)), cx);
    let gone = serve_disconnect("off-connected", off(Value::Null));
    app.wait_shown("minecraft-disconnect-0");
    for part in [
        "minecraft-problem-0",
        "minecraft-unlock-0",
        "minecraft-connect-again-0",
        "minecraft-default-0",
        "minecraft-menu-0",
        "player-add",
        "minecraft-ask-every-time",
    ] {
        assert!(!app.shows(part), "{part} needs the server");
    }
    app.click("minecraft-disconnect-0");
    app.now_serve(served, off(Value::Null));
    app.click("confirm");
    app.wait("the card to go", |app| !app.shows("minecraft-section"));
    gone.assert();
}

#[gpui::test]
fn an_old_sign_in_isnt_renewed_for_a_feature_that_is_off(cx: &mut TestAppContext) {
    let any = SEALED.replace(ID, "00000000-0000-0000-0000-000000000000");
    stand_in().mock(|when, then| {
        when.method(GET)
            .path(any)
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
    app.click("minecraft-menu-0");
    app.wait_shown("minecraft-menu-connect-again");
    app.click("minecraft-menu-connect-again");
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
    app.wait_shown("minecraft-unlock-0");
    let start = "/account/minecraft/connect/start";
    let mut busy = serve("keeps-asking", POST, start, 429, Value::Null);
    connect_again_asking_otherwise(&mut app);
    app.wait_shown("minecraft-problem-0");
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
                section.read(cx).accounts,
                Loadable::Ready(Accounts::On {
                    asks_every_time: true,
                    ..
                })
            )
        })
    });
    connect_again_asking_otherwise(&mut app);
    app.microsoft_opened();
    app.click("minecraft-cancel");
    app.wait_shown("minecraft-unlock-0");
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
    serve("plain", PUT, PROFILE, 200, connected.clone());
    app.wait_shown("minecraft-connect");
    app.click("minecraft-connect");
    assert!(!app.shows("minecraft-new-password"));
    app.click("confirm");
    app.microsoft_opened();
    app.now_serve(status, on(connected));
    app.answer("/?code=code&state=plain");
    app.wait_shown("minecraft-account-0");
    finish.assert();
    assert_eq!(app.told(), Some(t("minecraftConnected")));
    assert!(app.offers("minecraft-menu-add-password"));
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
    let sealed = serve("locks", PUT, SEALED, 200, connected.clone());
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
    app.wait_shown("minecraft-account-0");
    sealed.assert();
    assert!(asks_every_time(&mut app));
}

#[gpui::test]
fn a_new_computer_asks_for_the_password_until_it_is_right(cx: &mut TestAppContext) {
    let connected = connection("password", Some("Notch"));
    let (mut app, _) = App::open("unlocks", (200, on(connected.clone())), cx);
    serve_locked("unlocks", "hunter22");
    let tokens = json!({ "access_token": "ms-unlocks", "expires_in": 3600, "refresh_token": "r" });
    serve("unlocks", POST, TOKEN, 200, tokens);
    serve("unlocks", PUT, SEALED, 200, connected);
    serve_xbox("unlocks", notch());
    app.wait_shown("minecraft-unlock-0");
    app.click("minecraft-unlock-0");
    app.write("minecraft-current-password", "hunter23");
    app.click("confirm");
    app.wait("the refusal", |app| {
        app.told() == Some(t("errorMinecraftWrongPassword"))
    });
    assert!(app.dialog_open(), "to try again");
    app.write("minecraft-current-password", "hunter22");
    app.click("confirm");
    app.wait("the dialog to close", |app| !app.dialog_open());
    app.wait("the unlocked account", |app| {
        !app.shows("minecraft-unlock-0")
    });
    assert_eq!(app.told(), Some(t("minecraftUnlocked")));
    assert!(app.offers("minecraft-menu-remove-password"));
}

#[gpui::test]
fn turning_the_password_off_takes_the_password(cx: &mut TestAppContext) {
    let locked = connection("password", Some("Notch"));
    let (mut app, status) = App::open("opens", (200, on(locked)), cx);
    serve_locked("opens", "hunter22");
    let open = connection("server", Some("Notch"));
    let unseal = stand_in().mock(|when, then| {
        when.method(POST)
            .path(format!("{API}/{ID}/unseal"))
            .header("authorization", "Bearer opens")
            .json_body(json!({ "refresh_token": "refresh", "expected_revision": 1 }));
        then.status(200).json_body(open.clone());
    });
    app.wait_shown("minecraft-account-0");
    app.choose("minecraft-menu-remove-password");
    app.click("confirm");
    assert!(app.dialog_open(), "the password is missing");
    app.write("minecraft-current-password", "hunter22");
    app.now_serve(status, on(open));
    app.click("confirm");
    app.wait("the dialog to close", |app| !app.dialog_open());
    unseal.assert();
    app.wait("the new state", |app| !app.shows("minecraft-unlock-0"));
    assert!(app.offers("minecraft-menu-add-password"));
}

#[gpui::test]
fn a_changed_password_is_typed_twice(cx: &mut TestAppContext) {
    let locked = connection("password", Some("Notch"));
    let (mut app, _) = App::open("changes", (200, on(locked.clone())), cx);
    serve_locked("changes", "hunter22");
    let stored = serve("changes", PUT, SEALED, 200, locked);
    app.wait_shown("minecraft-account-0");
    app.choose("minecraft-menu-change-password");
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
    app.wait_shown("minecraft-problem-0");
    assert!(app.shows("minecraft-connect-again-0"));
    assert!(!app.shows("minecraft-skins-0"));
    assert!(!app.offers("minecraft-menu-add-password"));
}

#[gpui::test]
fn a_locked_sign_in_microsoft_ended_asks_so_until_it_is_replaced(cx: &mut TestAppContext) {
    let locked = connection("password", Some("Notch"));
    let (mut app, status) = App::open("ended-locked", (200, on(locked.clone())), cx);
    serve_locked("ended-locked", "hunter22");
    stand_in().mock(|when, then| {
        when.method(POST)
            .path(TOKEN)
            .header("authorization", "Bearer ended-locked");
        then.status(409)
            .header("X-Quadrant-Error-Code", "minecraft_reconnect_needed")
            .body("Connect again");
    });
    app.wait_shown("minecraft-unlock-0");
    app.click("minecraft-unlock-0");
    app.write("minecraft-current-password", "hunter22");
    app.click("confirm");
    app.wait_shown("minecraft-problem-0");
    assert!(!app.shows("minecraft-unlock-0") && !app.dialog_open());

    // Keeping the password is what connecting again starts from.
    app.click("minecraft-connect-again-0");
    assert!(app.shows("minecraft-new-password"));
    app.click("minecraft-protect");
    assert!(app.shows("minecraft-password-dropped"));
    app.click("cancel");

    // Another computer connected again.
    let mut newer = locked;
    newer["revision"] = 2.into();
    app.now_serve(status, on(newer));
    app.page.update(&mut app.cx, |page, cx| page.revalidate(cx));
    app.wait("the new state", |app| !app.shows("minecraft-problem-0"));
    assert!(app.offers("minecraft-menu-change-password"));
}

#[gpui::test]
fn an_account_xbox_turns_away_stays_connected_and_can_be_tried_again(cx: &mut TestAppContext) {
    let unnamed = connection("server", None);
    let (mut app, status) = App::open("no-java", (200, on(unnamed)), cx);
    let tokens = json!({ "access_token": "ms-no-java", "expires_in": 3600 });
    serve("no-java", POST, TOKEN, 200, tokens);
    let mut refusal = stand_in().mock(|when, then| {
        when.method(POST)
            .path("/user/authenticate")
            .body_includes("\"d=ms-no-java\"");
        then.status(401)
            .json_body(json!({ "XErr": 2_148_916_233_u64 }));
    });
    app.wait_shown("minecraft-check-0");
    app.click("minecraft-check-0");
    app.wait_shown("minecraft-problem-0");
    assert_eq!(app.told(), Some(t("errorMinecraftNoXboxAccount")));

    refusal.delete();
    serve_xbox("no-java", notch());
    let named = connection("server", Some("Notch"));
    serve("no-java", PUT, PROFILE, 200, named.clone());
    app.now_serve(status, on(named));
    app.click("minecraft-check-0");
    app.wait("the check", |app| app.told() == Some(t("minecraftChecked")));
    app.wait("the new state", |app| !app.shows("minecraft-problem-0"));
}

#[gpui::test]
fn a_connected_account_can_be_checked_with_microsoft(cx: &mut TestAppContext) {
    let connected = connection("server", Some("Notch"));
    let (mut app, status) = App::open("revoked", (200, on(connected.clone())), cx);
    stand_in().mock(|when, then| {
        when.method(POST)
            .path(TOKEN)
            .header("authorization", "Bearer revoked");
        then.status(409)
            .header("X-Quadrant-Error-Code", "minecraft_reconnect_needed")
            .body("Connect again");
    });
    app.wait_shown("minecraft-account-0");
    assert!(!app.shows("minecraft-problem-0"));
    let mut ended = connected;
    ended["needs_reconnect"] = true.into();
    app.now_serve(status, on(ended));
    app.choose("minecraft-menu-check");
    app.wait_shown("minecraft-problem-0");
    app.wait_shown("minecraft-connect-again-0");
    assert!(!app.offers("minecraft-menu-check"));
}

#[gpui::test]
fn a_check_takes_the_password_that_is_asked_for_every_time(cx: &mut TestAppContext) {
    let connected = connection("password", Some("Notch"));
    let (mut app, _) = App::open("asks", (200, on(connected.clone())), cx);
    serve_locked("asks", "hunter22");
    let tokens = json!({ "access_token": "ms-asks", "expires_in": 3600, "refresh_token": "r" });
    let renewed = serve("asks", POST, TOKEN, 200, tokens);
    serve("asks", PUT, SEALED, 200, connected);
    serve_xbox("asks", notch());
    app.wait_shown("minecraft-unlock-0");
    app.click("minecraft-ask-every-time");
    app.wait("the switch", asks_every_time);
    app.click("minecraft-unlock-0");
    app.write("minecraft-current-password", "hunter22");
    app.click("confirm");
    app.wait_shown("minecraft-skins-0");
    app.choose("minecraft-menu-check");
    app.write("minecraft-current-password", "hunter22");
    app.click("confirm");
    app.wait("the dialog to close", |app| !app.dialog_open());
    assert_eq!(renewed.calls(), 2);
}

#[gpui::test]
fn disconnecting_asks_first(cx: &mut TestAppContext) {
    let connected = connection("server", Some("Notch"));
    let (mut app, status) = App::open("leaves", (200, on(connected)), cx);
    let gone = serve_disconnect("leaves", on(Value::Null));
    app.wait_shown("minecraft-account-0");
    app.choose("minecraft-menu-disconnect");
    app.click("cancel");
    assert_eq!(gone.calls(), 0);
    app.choose("minecraft-menu-disconnect");
    app.now_serve(status, on(Value::Null));
    app.click("confirm");
    app.wait("the end", |app| {
        app.told() == Some(t("minecraftDisconnected"))
    });
    app.wait("the account to go", |app| !app.shows("minecraft-account-0"));
    gone.assert();
}

#[gpui::test]
fn an_account_is_disconnected_once_nothing_else_is_done_to_it(cx: &mut TestAppContext) {
    let (mut app, _) = App::open("waits", (200, on(connection("server", None))), cx);
    stand_in().mock(|when, then| {
        when.method(POST)
            .path(TOKEN)
            .header("authorization", "Bearer waits");
        then.status(503)
            .delay(std::time::Duration::from_millis(500));
    });
    let gone = serve_disconnect("waits", on(Value::Null));
    app.wait_shown("minecraft-check-0");
    app.click("minecraft-check-0");
    app.click_meanwhile("minecraft-menu-0");
    app.click_meanwhile("minecraft-menu-disconnect");
    let checks = |app: &mut App| app.cx.read(|cx| InFlight::<Op>::is_any(cx, |_| true));
    assert!(checks(&mut app));
    app.click_meanwhile("confirm");
    assert!(app.dialog_open(), "it would be lost");
    app.wait("the check", |app| !checks(app));
    app.click("confirm");
    app.wait("the end", |_| gone.calls() == 1);
    assert!(!app.dialog_open());
}

/// Connects Notch again without a password, as whoever `minecraft` answers
/// with. The sign-in is stored as the connection [`NEW`].
fn connect_notch_again(
    token: &'static str,
    minecraft: (u16, Value),
    cx: &mut TestAppContext,
) -> App {
    let connected = connection("server", Some("Notch"));
    let (mut app, _) = App::open(token, (200, on(connected)), cx);
    app.open_microsoft_again(minecraft);
    app.come_back();
    app
}

impl App {
    /// Connects the first account again as [`connect_notch_again`] does, until
    /// the browser is waited for.
    fn open_microsoft_again(&mut self, minecraft: (u16, Value)) {
        let token = self.token;
        let start = json!({
            "id": NEW, "state": token,
            "authorize_url": format!("https://login.microsoftonline.com/authorize?state={token}"),
        });
        serve(token, POST, "/account/minecraft/connect/start", 200, start);
        serve_xbox(token, minecraft);
        let finished = json!({
            "access_token": format!("ms-{token}"), "expires_in": 3600, "connection": new(None),
        });
        let finish = "/account/minecraft/connect/finish";
        serve(token, POST, finish, 200, finished);
        self.connect_first_again();
    }

    fn connect_first_again(&mut self) {
        self.wait_shown("minecraft-account-0");
        self.choose("minecraft-menu-connect-again");
        self.click("confirm");
        self.microsoft_opened();
    }

    /// Comes back from Microsoft with a code.
    fn come_back(&mut self) {
        self.answer(&format!("/?code=code&state={}", self.token));
    }

    /// Has the server know the first connection no longer.
    fn serve_gone(&self, method: httpmock::Method, path: &str) {
        stand_in().mock(|when, then| {
            when.method(method)
                .path(path)
                .header("authorization", format!("Bearer {}", self.token));
            then.status(404)
                .header("X-Quadrant-Error-Code", "minecraft_not_connected")
                .body("Not connected");
        });
    }
}

/// [`connection`] under the id [`NEW`].
fn new(name: Option<&str>) -> Value {
    let mut new = connection("server", name);
    new["id"] = NEW.into();
    new
}

#[gpui::test]
fn an_account_connected_again_is_another_connection(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let path = format!("{API}/{NEW}/profile");
    let named = serve("same", PUT, &path, 200, new(Some("Notch")));
    let mut app = connect_notch_again("same", notch(), cx);
    app.wait("the connection", |app| {
        app.told() == Some(t("minecraftConnected"))
    });
    named.assert();
    assert!(!app.shows("minecraft-problem-0") && !app.shows("minecraft-problem"));
}

#[gpui::test]
fn an_account_connected_again_meanwhile_is_still_disconnected(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let connected = connection("server", Some("Notch"));
    let (mut app, mut status) = App::open("confirms", (200, on(connected)), cx);
    app.open_microsoft_again(notch());
    let path = format!("{API}/{NEW}/profile");
    serve("confirms", PUT, &path, 200, new(Some("Notch")));
    app.choose("minecraft-menu-disconnect");
    status.delete();
    let status = serve("confirms", GET, API, 200, on(new(Some("Notch"))));
    app.come_back();
    app.wait("the connection", |app| {
        app.told() == Some(t("minecraftConnected"))
    });

    // The dialog is about the connection from before.
    app.serve_gone(DELETE, &format!("{API}/{ID}"));
    let path = format!("{API}/{NEW}");
    let gone = serve("confirms", DELETE, &path, 200, on(Value::Null));
    app.click("confirm");
    app.wait("the end", |app| {
        app.told() == Some(t("minecraftDisconnected"))
    });
    gone.assert();
    app.now_serve(status, on(Value::Null));
    app.page.update(&mut app.cx, |page, cx| page.revalidate(cx));
    app.wait("the account to go", |app| !app.shows("minecraft-account-0"));
}

#[gpui::test]
fn the_skins_that_are_open_stay_those_of_an_account_connected_again(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let connected = connection("server", Some("Notch"));
    let (mut app, status) = App::open("stays-open", (200, on(connected)), cx);
    app.open_microsoft_again(notch());
    let path = format!("{API}/{NEW}/profile");
    serve("stays-open", PUT, &path, 200, new(Some("Notch")));
    let tokens = json!({ "access_token": "ms-stays-open", "expires_in": 3600 });
    let mut renews = serve("stays-open", POST, TOKEN, 200, tokens);
    app.click("minecraft-skins-0");
    app.wait_shown("skins-page");
    app.wait("the skins", |_| renews.calls() == 1);
    app.now_serve(status, on(new(Some("Notch"))));
    app.come_back();
    app.wait("the connection", |app| {
        app.told() == Some(t("minecraftConnected"))
    });

    renews.delete();
    app.serve_gone(POST, TOKEN);
    let bare = "/minecraft/profile/skins/active";
    let off = serve("game-stays-open", DELETE, bare, 200, notch().1);
    app.take_off_skin();
    app.wait("the change", |app| app.told() == Some(t("skinChanged")));
    off.assert();
}

/// Signs in as somebody else instead, which has to end with `said` and leave
/// Notch as they were.
fn sign_in_instead(
    token: &'static str,
    minecraft: (u16, Value),
    said: SharedString,
    cx: &mut TestAppContext,
) {
    let _ports = test_app::browser_ports();
    let left = on(connection("server", Some("Notch")));
    let undone = serve(token, DELETE, &format!("{API}/{NEW}"), 200, left);
    let mut app = connect_notch_again(token, minecraft, cx);
    app.wait_shown("minecraft-problem-0");
    assert_eq!(app.told(), Some(said));
    undone.assert();
    // It needs nothing.
    assert!(app.shows("minecraft-skins-0") && !app.shows("minecraft-check-0"));
}

#[gpui::test]
fn another_account_doesnt_take_the_place_of_one(cx: &mut TestAppContext) {
    let jeb = json!({ "id": "853c80ef3c3749fdaa49938b674adae6", "name": "jeb_" });
    let said = t("errorMinecraftOtherAccount");
    sign_in_instead("swaps", (200, jeb), said, cx);
}

#[gpui::test]
fn one_without_minecraft_doesnt_take_the_place_of_one(cx: &mut TestAppContext) {
    let said = nothing_changed("errorMinecraftNoMinecraft");
    sign_in_instead("loses", (404, json!({})), said, cx);
}

/// What is said of an account that can't take the place of the one there.
fn nothing_changed(why: &str) -> SharedString {
    t_with("minecraftNothingChanged", &[("error", &t(why))])
}

#[gpui::test]
fn an_outage_is_not_blamed_on_the_account(cx: &mut TestAppContext) {
    let said = t("errorServer");
    sign_in_instead("outage", (503, json!({})), said, cx);
}

#[gpui::test]
fn one_xbox_turns_away_doesnt_look_like_the_one_there(cx: &mut TestAppContext) {
    // Goes before the answer that there is for everybody else.
    stand_in().mock(|when, then| {
        when.method(POST)
            .path("/user/authenticate")
            .body_includes("\"d=ms-no-xbox\"");
        then.status(401)
            .json_body(json!({ "XErr": 2_148_916_233_u64 }));
    });
    let said = nothing_changed("errorMinecraftNoXboxAccount");
    sign_in_instead("no-xbox", notch(), said, cx);
}

#[gpui::test]
fn a_player_only_this_computer_knows_isnt_blamed_for_another_account(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let unnamed = connection("server", None);
    let (mut app, status) = App::open("proves", (200, on(unnamed)), cx);
    let tokens = json!({ "access_token": "ms-proves", "expires_in": 3600 });
    serve("proves", POST, TOKEN, 200, tokens);
    let mut down = serve("proves", PUT, PROFILE, 503, Value::Null);
    let mut profile = serve_xbox("proves", notch());
    app.wait_shown("minecraft-check-0");
    app.click("minecraft-check-0");
    app.wait("the check", |app| down.calls() == 1 && app.told().is_some());

    down.delete();
    profile.delete();
    let named = connection("server", Some("Notch"));
    serve("proves", PUT, PROFILE, 200, named.clone());
    app.open_microsoft_again((404, json!({})));
    app.now_serve(status, on(named.clone()));
    let path = format!("{API}/{NEW}");
    serve("proves", DELETE, &path, 200, on(named));
    app.come_back();
    let said = nothing_changed("errorMinecraftNoMinecraft");
    app.wait("the refusal", |app| app.told() == Some(said.clone()));
    app.wait_shown("minecraft-skins-0");
    assert!(app.shows("minecraft-problem-0") && !app.shows("minecraft-check-0"));
}

#[gpui::test]
fn an_account_nobody_knew_that_is_gone_is_told_of_where_it_was(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let (mut app, status) = App::open("unknown", (200, on(connection("server", None))), cx);
    app.serve_microsoft("unknown", (404, json!({})));
    let finished = json!({
        "access_token": "ms-unknown", "expires_in": 3600,
        "connection": connection("server", None),
    });
    let finish = "/account/minecraft/connect/finish";
    serve("unknown", POST, finish, 200, finished);
    serve_disconnect("unknown", on(Value::Null));
    app.connect_first_again();
    app.now_serve(status, on(Value::Null));
    app.come_back();
    app.wait("the account to go", |app| !app.shows("minecraft-account-0"));
    app.wait_shown("minecraft-problem");
    assert_eq!(app.told(), Some(t("errorMinecraftNoMinecraft")));
}

#[gpui::test]
fn a_refused_sign_in_is_forgotten_with_the_next(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let jeb = json!({ "id": "853c80ef3c3749fdaa49938b674adae6", "name": "jeb_" });
    let first = connection("server", Some("Notch"));
    let (mut app, _) = App::open("moves-on", (200, on(first.clone())), cx);
    let path = format!("{API}/{NEW}");
    serve("moves-on", DELETE, &path, 200, on(first));
    app.open_microsoft_again((200, jeb));
    app.come_back();
    app.wait_shown("minecraft-problem-0");

    // As it says to do.
    app.connect_another();
    app.click("confirm");
    app.wait_shown("minecraft-cancel");
    assert!(!app.shows("minecraft-problem-0"));
}

#[test]
fn an_account_without_a_name_has_sentences_of_its_own() {
    let whose = Whose {
        id: ConnectionId(ID.parse().unwrap()),
        name: None,
    };
    for key in [
        "minecraftReplaceText",
        "minecraftMakeDefault",
        "minecraftUnlockText",
        "minecraftChangePasswordText",
        "minecraftRemovePasswordText",
        "minecraftDisconnectTitle",
    ] {
        let said = whose.text(key);
        assert!(said.contains(' ') && !said.contains("{{"), "{key}: {said}");
    }
}

#[gpui::test]
fn signing_in_to_another_account_starts_over(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    // Another program may have one.
    let is_free = |port: &u16| std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok();
    let port = quadrant_host::sign_in::PORTS.into_iter().find(is_free);
    let port = port.expect("a free port");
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
    app.wait("the port", |_| is_free(&port));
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
            MinecraftError::AccountGone,
            MinecraftError::NameGone,
            MinecraftError::TooManyAccounts,
            MinecraftError::OtherAccount,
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
            MinecraftError::NeverOnline,
            MinecraftError::NameTaken,
            MinecraftError::TooManyChanges,
            MinecraftError::Refused(String::new()),
        ]
    };
    for &locale in Locale::all() {
        let said = in_locale(locale, || failures().map(op::words));
        for (index, words) in said.iter().enumerate() {
            assert!(words.contains(' '), "{locale:?}: {words} is a key");
            assert!(
                !said[..index].contains(words),
                "{locale:?}: {words} is said twice"
            );
        }
    }
}

#[gpui::test]
fn another_account_becomes_the_default_one(cx: &mut TestAppContext) {
    let first = connection("server", Some("Notch"));
    let (mut app, served) = App::open("defaults", (200, two(first)), cx);
    app.wait_shown("minecraft-account-1");
    let mut after = two(connection("server", Some("Notch")));
    let connections = after["connections"].as_array_mut().unwrap();
    connections.reverse();
    connections[0]["is_default"] = true.into();
    connections[1]["is_default"] = false.into();
    let path = format!("{API}/{OTHER}/default");
    let chosen = serve("defaults", PUT, &path, 200, after.clone());
    app.click("minecraft-default-0");
    assert_eq!(chosen.calls(), 0, "it is the default one");
    app.now_serve(served, after);
    app.click("minecraft-default-1");
    app.wait("the new default", |app| {
        app.page.read_with(&app.cx, |page, cx| {
            let (_, section) = page.minecraft.as_ref().unwrap();
            let Loadable::Ready(accounts) = &section.read(cx).accounts else {
                return false;
            };
            accounts.all()[0].account.connection.name.as_deref() == Some("jeb_")
        })
    });
    chosen.assert();
}

#[gpui::test]
fn what_is_wrong_with_one_account_leaves_the_others(cx: &mut TestAppContext) {
    let first = connection("server", Some("Notch"));
    let (mut app, served) = App::open("one-ends", (200, two(first.clone())), cx);
    stand_in().mock(|when, then| {
        when.method(POST)
            .path(TOKEN)
            .header("authorization", "Bearer one-ends");
        then.status(409)
            .header("X-Quadrant-Error-Code", "minecraft_reconnect_needed")
            .body("Connect again");
    });
    app.wait_shown("minecraft-account-1");
    app.choose("minecraft-menu-check");
    app.wait_shown("minecraft-problem-0");
    assert!(!app.shows("minecraft-problem-1"));
    assert!(app.shows("minecraft-skins-1") && !app.shows("minecraft-skins-0"));

    // Disconnected here, it takes its problem with it.
    let mut left = two(first);
    let connections = left["connections"].as_array_mut().unwrap();
    connections.remove(0);
    connections[0]["is_default"] = true.into();
    let gone = serve_disconnect("one-ends", left.clone());
    app.choose("minecraft-menu-disconnect");
    app.now_serve(served, left);
    app.click("confirm");
    app.wait("the account to go", |app| !app.shows("minecraft-account-1"));
    gone.assert();
    assert!(app.shows("minecraft-account-0") && !app.shows("minecraft-problem-0"));
}

#[gpui::test]
fn without_room_for_another_connection_it_is_said_what_to_do(cx: &mut TestAppContext) {
    let _ports = test_app::browser_ports();
    let connected = connection("server", Some("Notch"));
    let (mut app, _) = App::open("names", (200, on(connected)), cx);
    let starts = |names_it: bool| {
        stand_in().mock(|when, then| {
            when.method(POST)
                .path("/account/minecraft/connect/start")
                .header("authorization", "Bearer names")
                .is_true(move |request| request.body_string().contains(ID) == names_it);
            then.status(409)
                .header("X-Quadrant-Error-Code", "minecraft_too_many_accounts")
                .body("Too many");
        })
    };
    let (same, another) = (starts(true), starts(false));
    app.wait_shown("minecraft-account-0");
    app.choose("minecraft-menu-connect-again");
    app.click("confirm");
    app.wait_shown("minecraft-problem-0");
    assert_eq!((same.calls(), another.calls()), (0, 1));
    assert_eq!(app.told(), Some(t("errorMinecraftNoRoomToConnectAgain")));
    assert!(app.shows("minecraft-skins-0") && !app.shows("minecraft-problem"));

    // Disconnecting any of them makes room.
    let path = format!("{API}/{OTHER}");
    let first = connection("server", Some("Notch"));
    serve("names", DELETE, &path, 200, on(first));
    let other = ConnectionId(OTHER.parse().unwrap());
    app.cx
        .update(|_, cx| InFlight::start(Op::Disconnect(other), cx));
    app.wait("the room", |app| !app.shows("minecraft-problem-0"));

    app.connect_another();
    app.click("confirm");
    app.wait_shown("minecraft-problem");
    assert_eq!((same.calls(), another.calls()), (0, 2));
    assert_eq!(app.told(), Some(t("errorMinecraftTooManyAccounts")));

    // With a password nothing is stored before the player is seen.
    app.choose("minecraft-menu-connect-again");
    app.click("minecraft-protect");
    app.write("minecraft-new-password", "hunter22");
    app.write("minecraft-repeat-password", "hunter22");
    app.click("confirm");
    app.wait("the start", |_| same.calls() == 1);
}

#[cfg(target_os = "linux")]
#[test]
fn the_section_fits_every_window() {
    test_app::at_every_size(|locale, page| {
        let mut cx = test_app::with_real_text();
        let locked = connection("password", Some("Notch"));
        let (mut app, _) = App::open("fits", (200, two(locked)), &mut cx);
        app.cx.simulate_resize(gpui::size(page, gpui::px(700.)));
        app.wait_shown("minecraft-unlock-0");
        let section = app.cx.debug_bounds("minecraft-section").unwrap();
        for part in [
            "player-add",
            "minecraft-default-0",
            "minecraft-unlock-0",
            "minecraft-menu-0",
            "minecraft-skins-1",
            "minecraft-menu-1",
            "minecraft-ask-every-time",
        ] {
            let part = app.cx.debug_bounds(part).expect(part);
            assert!(
                section.left() <= part.left() && part.right() <= section.right(),
                "{locale:?} {page}: {part:?} leaves {section:?}"
            );
        }
        app.choose("minecraft-menu-connect-again");
        let confirm = app.cx.debug_bounds("confirm").unwrap();
        assert!(
            confirm.bottom() <= gpui::px(700.),
            "{locale:?} {page}: {confirm:?}"
        );
    });
}

#[cfg(target_os = "linux")]
#[test]
fn the_card_stands_beside_the_account_where_both_fit() {
    test_app::at_every_size(|locale, width| {
        let mut cx = test_app::with_real_text();
        let account = on(connection("server", Some("Notch")));
        let (mut app, _) = App::open("beside", (200, account), &mut cx);
        app.cx.simulate_resize(gpui::size(width, gpui::px(900.)));
        app.wait_shown("minecraft-account-0");
        test_app::at_rest(&mut app.cx);
        let mut bounds = |part| app.cx.debug_bounds(part).unwrap();
        let (id, minecraft) = (bounds("account-card"), bounds("minecraft-section"));
        let place = format!("{locale:?} {width}: {id:?} {minecraft:?}");
        if width > gpui::px(1000.) {
            assert!(id.right() < minecraft.left(), "{place}");
            assert_eq!(id.top(), minecraft.top(), "{place}");
            assert_eq!(id.bottom(), minecraft.bottom(), "{place}");
        } else {
            assert!(id.bottom() < minecraft.top(), "{place}");
            assert_eq!(id.size.width, minecraft.size.width, "{place}");
        }
        assert!(minecraft.right() <= width, "{place}");
        for (part, card) in [
            ("sign-out", id),
            ("player-add", minecraft),
            ("minecraft-menu-0", minecraft),
        ] {
            assert!(bounds(part).right() <= card.right(), "{part} {place}");
        }
    });
}

#[gpui::test]
fn whoever_owns_the_game_adds_a_name_to_play_offline_with(cx: &mut TestAppContext) {
    let (mut app, _) = App::open("no-names", (200, on(Value::Null)), cx);
    app.wait_shown("minecraft-connect");
    assert!(!app.shows("player-add"), "nobody owns the game");
    drop(app);

    let token = "offline-names";
    let account = on(connection("server", Some("Notch")));
    let (mut app, _) = App::open(token, (200, account), cx);
    let tokens = json!({ "access_token": format!("ms-{token}"), "expires_in": 3600 });
    serve(token, POST, TOKEN, 200, tokens);
    serve_xbox(token, notch());
    let add = |app: &mut App, name: &str| {
        app.wait_shown("player-add");
        app.click("player-add");
        app.wait_shown("offline-name-add");
        app.click("offline-name-add");
        app.wait_shown("offline-name");
        app.write("offline-name", name);
        app.click("confirm");
    };
    add(&mut app, "no spaces");
    assert!(app.dialog_open() && app.told().is_none());
    app.write("offline-name", "notch");
    app.click("confirm");
    app.wait("the refusal", |app| app.told().is_some());
    assert!(app.dialog_open(), "another name can be tried");
    app.write("offline-name", "Herobrine");
    app.click("confirm");
    app.wait_shown("offline-name-0");
    assert!(!app.dialog_open());

    app.click("offline-name-menu-0");
    app.wait_shown("offline-name-remove");
    app.click("offline-name-remove");
    app.wait("the name to go", |app| !app.shows("offline-name-0"));
}

#[gpui::test]
fn a_locked_account_is_unlocked_to_add_a_name(cx: &mut TestAppContext) {
    let token = "locked-names";
    serve_locked(token, "right");
    let account = on(connection("password", Some("Notch")));
    let (mut app, _) = App::open(token, (200, account), cx);
    let tokens = json!({ "access_token": format!("ms-{token}"), "expires_in": 3600 });
    let authorization = format!("Bearer {token}");
    stand_in().mock(|when, then| {
        when.method(POST)
            .path(TOKEN)
            .header("authorization", &authorization)
            .body_excludes("\"refresh\"");
        then.status(409)
            .header("x-quadrant-error-code", "minecraft_password_required");
    });
    stand_in().mock(|when, then| {
        when.method(POST)
            .path(TOKEN)
            .header("authorization", &authorization)
            .body_includes("\"refresh\"");
        then.status(200).json_body(tokens);
    });
    serve_xbox(token, notch());
    app.wait_shown("player-add");
    app.click("player-add");
    app.wait_shown("offline-name-add");
    app.click("offline-name-add");
    app.wait_shown("offline-name");
    app.write("offline-name", "Herobrine");
    app.click("confirm");
    app.wait_shown("minecraft-current-password");
    app.write("minecraft-current-password", "right");
    app.click("confirm");
    app.wait_shown("offline-name-0");
}
