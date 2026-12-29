//! A stand-in for the API's Minecraft routes, and for Microsoft, Xbox Live and
//! Minecraft behind them. It has the one account `user-1`, whoever asks.

use std::sync::{Arc, Mutex, MutexGuard};

use httpmock::{HttpMockRequest, HttpMockResponse, MockServer};
use quadrant_core::account::minecraft::Protection;
use serde_json::{Value, json};

const TEST_BASE: &str = "QUADRANT_TEST_MINECRAFT_API_BASE";

/// A Minecraft account's id and name.
type Player = (&'static str, &'static str);
pub(crate) const NOTCH: Player = ("069a79f4-44e9-4726-a5be-fca90e38aaf5", "Notch");
pub(crate) const JEB: Player = ("853c80ef-3c37-49fd-aa49-938b674adae6", "jeb_");

#[derive(Clone)]
pub(crate) struct Row {
    pub(crate) protection: Protection,
    pub(crate) revision: i64,
    /// The refresh token, or the envelope with it.
    pub(crate) stored: String,
    /// The player's id and name, once a computer told them.
    pub(crate) profile: Option<(String, String)>,
    pub(crate) needs_reconnect: bool,
    connected_at: i64,
}

type Meddle = Box<dyn FnOnce(&mut Row) + Send>;
type Before = Box<dyn FnOnce(&mut Cloud) + Send>;

pub(crate) struct Cloud {
    /// Whether the operator has the feature on.
    pub(crate) enabled: bool,
    /// Whether tokens are from before the feature.
    pub(crate) lacks_scope: bool,
    pub(crate) row: Option<Row>,
    /// The last revision given out. None comes twice, a disconnect included.
    revision: i64,
    /// How many refresh tokens Microsoft gave out, `refresh-<n>` by name.
    pub(crate) tokens: usize,
    /// How often one was renewed.
    pub(crate) renewals: usize,
    /// How long a Minecraft session lasts, in seconds.
    pub(crate) session_secs: u32,
    /// Whose the Microsoft account is, unless it has no Minecraft.
    pub(crate) player: Option<Player>,
    /// Whether the user took Quadrant's access away at Microsoft.
    pub(crate) revoked: bool,
    pub(crate) microsoft_down: bool,
    /// Whether names can't be stored.
    pub(crate) profile_down: bool,
    /// Xbox Live's refusal of the account.
    pub(crate) xbox_error: Option<u64>,
    /// What another computer does right before the next sign-in is stored.
    pub(crate) meddle: Option<Meddle>,
    /// What another computer does right before the next renewal.
    pub(crate) before_renewal: Option<Meddle>,
    /// What happens right before Minecraft next tells the profile.
    pub(crate) before_profile: Option<Before>,
    /// Everything the API was sent.
    pub(crate) received: String,
}

pub(crate) struct FakeMinecraft(Arc<Mutex<Cloud>>);

impl FakeMinecraft {
    pub(crate) fn on(server: &MockServer) -> Self {
        unsafe { std::env::set_var(TEST_BASE, server.base_url()) };
        let cloud = Arc::new(Mutex::new(Cloud {
            enabled: true,
            lacks_scope: false,
            row: None,
            revision: 40,
            tokens: 0,
            renewals: 0,
            session_secs: 86_400,
            player: Some(NOTCH),
            revoked: false,
            microsoft_down: false,
            profile_down: false,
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
            before(self);
        }
        let is_status = route == ("GET", "/account/minecraft");
        let is_disconnect = route == ("DELETE", "/account/minecraft");
        if uri.path().starts_with("/account/minecraft") {
            if !self.enabled && !is_status && !is_disconnect {
                return answer(404, "", "Minecraft accounts are not available");
            }
            if self.lacks_scope {
                return answer(403, "insufficient_scope", "Insufficient scope");
            }
        }
        match route {
            ("GET", "/account/info/get") => json_answer(json!({
                "id": "user-1", "name": "Me", "email": "", "login": "me",
                "quadrant_sync_limit": 1, "quadrant_share_limit": 1,
            })),
            ("GET", "/account/minecraft") => {
                let connection = self.row.as_ref().map(connection);
                json_answer(json!({ "enabled": self.enabled, "connection": connection }))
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
                Some(_) => answer(404, "", "This Minecraft sign-in has no password"),
                None => refusal(404, "minecraft_not_connected"),
            },
            ("PUT", "/account/minecraft/sealed") => {
                let envelope = body["envelope"].as_str().unwrap().to_string();
                if let Some(meddle) = self.meddle.take() {
                    self.change(meddle);
                }
                match &body["expected_revision"] {
                    Value::Null => self.connect(Protection::Password, envelope),
                    expected if self.is_sealed_at(expected) => {
                        self.replace(Protection::Password, envelope);
                    }
                    _ => return refusal(409, "minecraft_revision_conflict"),
                }
                self.connection()
            }
            ("POST", "/account/minecraft/unseal") => {
                assert!(body["refresh_token"].is_string());
                if let Some(meddle) = self.meddle.take() {
                    self.change(meddle);
                }
                if !self.is_sealed_at(&body["expected_revision"]) {
                    return refusal(409, "minecraft_revision_conflict");
                }
                match self.microsoft() {
                    Ok(token) => self.replace(Protection::Server, token),
                    Err(refused) => return refused,
                }
                self.connection()
            }
            ("POST", "/account/minecraft/token") => self.renew(&body),
            ("PUT", "/account/minecraft/profile") => {
                if self.profile_down {
                    return refusal(503, "");
                }
                let Some(row) = &self.row else {
                    return refusal(404, "minecraft_not_connected");
                };
                let expected = &body["expected_revision"];
                if !expected.is_null() && *expected != row.revision {
                    return refusal(409, "minecraft_revision_conflict");
                }
                let text = |field: &str| body[field].as_str().unwrap().to_string();
                self.change(|row| {
                    row.revision += 1;
                    row.profile = Some((text("uuid"), text("name")));
                });
                self.connection()
            }
            ("POST", "/user/authenticate") => json_answer(json!({ "Token": "xbox" })),
            ("POST", "/xsts/authorize") => match self.xbox_error {
                Some(code) => answer(401, "", &json!({ "XErr": code }).to_string()),
                None => json_answer(json!({
                    "Token": "xsts", "DisplayClaims": { "xui": [{ "uhs": "hash" }] },
                })),
            },
            ("POST", "/authentication/login_with_xbox") => json_answer(json!({
                "access_token": format!("minecraft-{}", self.tokens),
                "expires_in": self.session_secs,
            })),
            ("GET", "/minecraft/profile") if let Some((id, name)) = self.player => {
                json_answer(json!({ "id": id.replace('-', ""), "name": name }))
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
        if let Some(before) = self.before_renewal.take() {
            self.change(before);
        }
        let Some(row) = &self.row else {
            return refusal(404, "minecraft_not_connected");
        };
        let (protection, stored) = (row.protection, row.stored.clone());
        match (protection, body["refresh_token"].is_string()) {
            (Protection::Server, true) => return refusal(409, "minecraft_revision_conflict"),
            (Protection::Password, false) => return refusal(409, "minecraft_password_required"),
            _ => {}
        }
        self.renewals += 1;
        let renewed = match self.microsoft() {
            Ok(token) => token,
            Err(refused) => {
                // The API can't tell which sign-in an envelope holds.
                if self.revoked && protection == Protection::Server {
                    self.replace(protection, stored);
                    self.change(|row| row.needs_reconnect = true);
                }
                return refused;
            }
        };
        let mut answer = json!({ "access_token": "microsoft", "expires_in": 3600 });
        match protection {
            Protection::Password => answer["refresh_token"] = renewed.into(),
            Protection::Server => self.replace(protection, renewed),
        }
        json_answer(answer)
    }

    /// Microsoft's answer to a refresh token: a new one, or the API's refusal.
    fn microsoft(&mut self) -> Result<String, HttpMockResponse> {
        if self.microsoft_down {
            return Err(refusal(502, ""));
        }
        if self.revoked {
            return Err(refusal(409, "minecraft_reconnect_needed"));
        }
        Ok(self.next_token())
    }

    fn is_sealed_at(&self, expected: &Value) -> bool {
        self.row
            .as_ref()
            .is_some_and(|row| row.protection == Protection::Password && *expected == row.revision)
    }

    /// Stores a new sign-in. It may be another Minecraft account, so the
    /// profile goes.
    pub(crate) fn connect(&mut self, protection: Protection, stored: String) {
        self.revision += 1;
        self.row = Some(Row {
            protection,
            revision: self.revision,
            stored,
            profile: None,
            needs_reconnect: false,
            connected_at: 1_796_083_200 + self.revision,
        });
    }

    fn replace(&mut self, protection: Protection, stored: String) {
        self.change(|row| {
            row.revision += 1;
            row.protection = protection;
            row.stored = stored;
            row.needs_reconnect = false;
        });
    }

    /// Lets `change` raise the revision of what is connected, if anything is.
    fn change(&mut self, change: impl FnOnce(&mut Row)) {
        if let Some(row) = &mut self.row {
            change(row);
            self.revision = row.revision;
        }
    }

    fn connection(&self) -> HttpMockResponse {
        json_answer(connection(self.row.as_ref().unwrap()))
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
        "needs_reconnect": row.needs_reconnect,
        "uuid": row.profile.as_ref().map(|(uuid, _)| uuid),
        "name": row.profile.as_ref().map(|(_, name)| name),
        "connected_at": row.connected_at,
    })
}

fn json_answer(body: Value) -> HttpMockResponse {
    answer(200, "", &body.to_string())
}

fn refusal(status: u16, code: &str) -> HttpMockResponse {
    answer(status, code, "refused")
}

fn answer(status: u16, code: &str, body: &str) -> HttpMockResponse {
    HttpMockResponse::builder()
        .status(status)
        .header("X-Quadrant-Error-Code", code)
        .body(body.to_string())
        .build()
}
