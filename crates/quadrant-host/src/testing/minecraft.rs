//! A stand-in for the API's Minecraft routes, and for Microsoft, Xbox Live and
//! Minecraft behind them. It has the one account `user-1`, whoever asks.

use std::sync::{Arc, Mutex, MutexGuard};

use httpmock::{HttpMockRequest, HttpMockResponse, MockServer};
use quadrant_core::account::minecraft::Protection;
use serde_json::{Value, json};

const TEST_BASE: &str = "QUADRANT_TEST_MINECRAFT_API_BASE";
const UUID: &str = "069a79f4-44e9-4726-a5be-fca90e38aaf5";

#[derive(Clone)]
pub(crate) struct Row {
    pub(crate) protection: Protection,
    pub(crate) revision: i64,
    /// The refresh token, or the envelope with it.
    pub(crate) stored: String,
    pub(crate) name: Option<String>,
}

type Meddle = Box<dyn FnOnce(&mut Row) + Send>;

pub(crate) struct Cloud {
    pub(crate) row: Option<Row>,
    /// How many refresh tokens Microsoft gave out, `refresh-<n>` by name.
    pub(crate) tokens: usize,
    /// How often one was renewed.
    pub(crate) renewals: usize,
    /// How long a Minecraft session lasts, in seconds.
    pub(crate) session_secs: u32,
    pub(crate) owns_minecraft: bool,
    /// Xbox Live's refusal of the account.
    pub(crate) xbox_error: Option<u64>,
    /// What another computer does right before the next sign-in is stored.
    pub(crate) meddle: Option<Meddle>,
    /// What another computer does right before the next renewal.
    pub(crate) before_renewal: Option<Meddle>,
    /// What happens right before Minecraft next tells the profile.
    pub(crate) before_profile: Option<Box<dyn FnOnce() + Send>>,
    /// Everything the API was sent.
    pub(crate) received: String,
}

pub(crate) struct FakeMinecraft(Arc<Mutex<Cloud>>);

impl FakeMinecraft {
    pub(crate) fn on(server: &MockServer) -> Self {
        unsafe { std::env::set_var(TEST_BASE, server.base_url()) };
        let cloud = Arc::new(Mutex::new(Cloud {
            row: None,
            tokens: 0,
            renewals: 0,
            session_secs: 86_400,
            owns_minecraft: true,
            xbox_error: None,
            meddle: None,
            before_renewal: None,
            before_profile: None,
            received: String::new(),
        }));
        for path in [
            "/account/info/get",
            "/account/minecraft",
            "/user/authenticate",
            "/xsts/authorize",
            "/authentication/login_with_xbox",
            "/minecraft/profile",
        ] {
            let cloud = cloud.clone();
            server.mock(|when, then| {
                when.path_prefix(path);
                then.respond_with(move |request| cloud.lock().unwrap().answer(request));
            });
        }
        Self(cloud)
    }

    pub(crate) fn cloud(&self) -> MutexGuard<'_, Cloud> {
        self.0.lock().unwrap()
    }

    pub(crate) fn row(&self) -> Row {
        self.cloud().row.clone().expect("nothing is connected")
    }
}

impl Drop for FakeMinecraft {
    fn drop(&mut self) {
        unsafe { std::env::remove_var(TEST_BASE) };
    }
}

impl Cloud {
    fn answer(&mut self, request: &HttpMockRequest) -> HttpMockResponse {
        let body: Value = serde_json::from_slice(request.body_ref()).unwrap_or_default();
        let uri = request.uri();
        let route = (request.method_str(), uri.path());
        if uri.path().starts_with("/account/minecraft") {
            self.received += &body.to_string();
        }
        if uri.path() == "/minecraft/profile"
            && let Some(before) = self.before_profile.take()
        {
            before();
        }
        match route {
            ("GET", "/account/info/get") => json_answer(json!({
                "id": "user-1", "name": "Me", "email": "", "login": "me",
                "quadrant_sync_limit": 1, "quadrant_share_limit": 1,
            })),
            ("GET", "/account/minecraft") => {
                let connection = self.row.as_ref().map(connection);
                json_answer(json!({ "enabled": true, "connection": connection }))
            }
            ("DELETE", "/account/minecraft") => match self.row.take() {
                Some(_) => json_answer(json!({})),
                None => refusal(404, "minecraft_not_connected"),
            },
            ("POST", "/account/minecraft/connect/start") => json_answer(json!({
                "authorize_url": "https://login.microsoftonline.com/authorize",
                "state": "connect-state",
            })),
            ("POST", "/account/minecraft/connect/finish") => self.finish(&body),
            ("GET", "/account/minecraft/sealed") => match &self.row {
                Some(row) if row.protection == Protection::Password => {
                    json_answer(json!({ "envelope": row.stored, "revision": row.revision }))
                }
                Some(_) => answer(404, "", json!("This Minecraft sign-in has no password")),
                None => refusal(404, "minecraft_not_connected"),
            },
            ("PUT", "/account/minecraft/sealed") => {
                let envelope = body["envelope"].as_str().unwrap().to_string();
                self.store(Protection::Password, envelope, &body)
            }
            ("POST", "/account/minecraft/unseal") => {
                assert!(body["refresh_token"].is_string());
                assert!(body["expected_revision"].is_i64());
                let token = self.next_token();
                self.store(Protection::Server, token, &body)
            }
            ("POST", "/account/minecraft/token") => self.renew(&body),
            ("PUT", "/account/minecraft/profile") => {
                let Some(row) = &mut self.row else {
                    return refusal(404, "minecraft_not_connected");
                };
                row.revision += 1;
                row.name = Some(body["name"].as_str().unwrap().to_string());
                json_answer(connection(row))
            }
            ("POST", "/user/authenticate") => json_answer(json!({ "Token": "xbox" })),
            ("POST", "/xsts/authorize") => match self.xbox_error {
                Some(code) => answer(401, "", json!({ "XErr": code })),
                None => json_answer(json!({
                    "Token": "xsts", "DisplayClaims": { "xui": [{ "uhs": "hash" }] },
                })),
            },
            ("POST", "/authentication/login_with_xbox") => json_answer(json!({
                "access_token": format!("minecraft-{}", self.tokens),
                "expires_in": self.session_secs,
            })),
            ("GET", "/minecraft/profile") if self.owns_minecraft => {
                json_answer(json!({ "id": UUID.replace('-', ""), "name": "Notch" }))
            }
            _ => refusal(404, ""),
        }
    }

    fn finish(&mut self, body: &Value) -> HttpMockResponse {
        assert_eq!(body["code"], "code");
        assert_eq!(body["state"], "connect-state");
        let token = self.next_token();
        if body["protection"] == "password" {
            return json_answer(json!({
                "access_token": "microsoft", "expires_in": 3600, "refresh_token": token,
            }));
        }
        self.connect(Protection::Server, token);
        json_answer(json!({
            "access_token": "microsoft", "expires_in": 3600,
            "connection": connection(self.row.as_ref().unwrap()),
        }))
    }

    fn renew(&mut self, body: &Value) -> HttpMockResponse {
        let token = body["refresh_token"].as_str().map(str::to_string);
        if let (Some(before), Some(row)) = (self.before_renewal.take(), &mut self.row) {
            before(row);
        }
        let Some(row) = &self.row else {
            return refusal(404, "minecraft_not_connected");
        };
        let locked = row.protection == Protection::Password;
        if !locked && token.is_some() {
            return refusal(409, "minecraft_revision_conflict");
        }
        if locked && token.is_none() {
            return refusal(409, "minecraft_password_required");
        }
        self.renewals += 1;
        let renewed = self.next_token();
        if locked {
            return json_answer(json!({
                "access_token": "microsoft", "expires_in": 3600, "refresh_token": renewed,
            }));
        }
        self.replace(Protection::Server, renewed);
        json_answer(json!({ "access_token": "microsoft", "expires_in": 3600 }))
    }

    fn store(&mut self, protection: Protection, stored: String, body: &Value) -> HttpMockResponse {
        if let (Some(meddle), Some(row)) = (self.meddle.take(), &mut self.row) {
            meddle(row);
        }
        let current = self.row.as_ref().map(|row| row.revision);
        match body.get("expected_revision") {
            None => return refusal(400, ""),
            Some(Value::Null) => self.connect(protection, stored),
            Some(expected) if expected.as_i64() == current => self.replace(protection, stored),
            Some(_) => return refusal(409, "minecraft_revision_conflict"),
        }
        json_answer(connection(self.row.as_ref().unwrap()))
    }

    /// A new sign-in may be another Minecraft account, so the name goes.
    fn connect(&mut self, protection: Protection, stored: String) {
        self.replace(protection, stored);
        self.row.as_mut().unwrap().name = None;
    }

    fn replace(&mut self, protection: Protection, stored: String) {
        let old = self.row.take();
        self.row = Some(Row {
            protection,
            revision: old.as_ref().map_or(1, |row| row.revision + 1),
            stored,
            name: old.and_then(|row| row.name),
        });
    }

    fn next_token(&mut self) -> String {
        self.tokens += 1;
        format!("refresh-{}", self.tokens)
    }
}

fn connection(row: &Row) -> Value {
    json!({
        "protection": row.protection,
        "revision": row.revision,
        "needs_reconnect": false,
        "uuid": row.name.as_ref().map(|_| UUID),
        "name": row.name,
        "connected_at": 1_796_083_200,
    })
}

fn json_answer(body: Value) -> HttpMockResponse {
    answer(200, "", body)
}

fn refusal(status: u16, code: &str) -> HttpMockResponse {
    answer(status, code, json!(null))
}

fn answer(status: u16, code: &str, body: Value) -> HttpMockResponse {
    HttpMockResponse::builder()
        .status(status)
        .header("X-Quadrant-Error-Code", code)
        .body(body.to_string())
        .build()
}
