//! A stand-in for the API's Minecraft routes, and for Microsoft, Xbox Live and
//! Minecraft behind them. It has the one account `user-1`, whoever asks.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

use httpmock::{HttpMockRequest, HttpMockResponse, MockServer};
use quadrant_core::account::minecraft::{ConnectionId, Protection, skin_image::Picture};
use serde_json::{Value, json};
use uuid::Uuid;

const TEST_BASE: &str = "QUADRANT_TEST_MINECRAFT_API_BASE";
const ACCOUNTS: &str = "/account/minecraft";
const MOST_ACCOUNTS: usize = 10;

/// A Minecraft account's id and name.
type Player = (&'static str, &'static str);
pub(crate) const NOTCH: Player = ("069a79f4-44e9-4726-a5be-fca90e38aaf5", "Notch");
pub(crate) const JEB: Player = ("853c80ef-3c37-49fd-aa49-938b674adae6", "jeb_");

pub(crate) fn uuid(player: Player) -> Uuid {
    player.0.parse().unwrap()
}

#[derive(Clone)]
pub(crate) struct Row {
    pub(crate) id: ConnectionId,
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

/// What a player wears at Minecraft.
#[derive(Clone, Default)]
pub(crate) struct Looks {
    /// The picture and its variant.
    pub(crate) skin: Option<(Vec<u8>, &'static str)>,
    /// The ids of their capes, which have the same names.
    pub(crate) capes: Vec<&'static str>,
    pub(crate) cape: Option<String>,
}

pub(crate) struct Cloud {
    /// Whether the operator has the feature on.
    pub(crate) enabled: bool,
    /// Whether tokens are from before the feature.
    pub(crate) lacks_scope: bool,
    /// The default connection first.
    pub(crate) rows: Vec<Row>,
    /// The connection that the browser is open for.
    pending: Option<ConnectionId>,
    /// The last revision given out. None comes twice, a disconnect included.
    revision: i64,
    /// How many refresh tokens Microsoft gave out, `refresh-<n>` by name.
    pub(crate) tokens: usize,
    /// Whose each of them is.
    owners: HashMap<String, Option<Player>>,
    /// How often one was renewed.
    pub(crate) renewals: usize,
    /// How long a Minecraft session lasts, in seconds.
    pub(crate) session_secs: u32,
    /// Who signs in at Microsoft next, unless they have no Minecraft. A refresh
    /// token that came from elsewhere is theirs too.
    pub(crate) player: Option<Player>,
    /// Whether the user took Quadrant's access away at Microsoft.
    pub(crate) revoked: bool,
    pub(crate) microsoft_down: bool,
    /// Whether the API can't be reached.
    pub(crate) api_down: bool,
    /// Whether names can't be stored.
    pub(crate) profile_down: bool,
    /// Whether they are stored, but nobody hears of it.
    pub(crate) profile_unheard: bool,
    /// Whether Minecraft knows none of the players any more.
    pub(crate) has_no_profiles: bool,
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
    /// By the players' names.
    pub(crate) looks: HashMap<&'static str, Looks>,
    /// Every change of a skin or a cape that Minecraft was asked for.
    pub(crate) changes: Vec<String>,
    /// What Minecraft answers those with instead of making them.
    pub(crate) refuses_changes: Option<u16>,
}

pub(crate) struct FakeMinecraft(Arc<Mutex<Cloud>>);

impl FakeMinecraft {
    pub(crate) fn on(server: &MockServer) -> Self {
        unsafe { std::env::set_var(TEST_BASE, server.base_url()) };
        let cloud = Arc::new(Mutex::new(Cloud {
            enabled: true,
            lacks_scope: false,
            rows: Vec::new(),
            pending: None,
            revision: 40,
            tokens: 0,
            owners: HashMap::new(),
            renewals: 0,
            session_secs: 86_400,
            player: Some(NOTCH),
            revoked: false,
            microsoft_down: false,
            api_down: false,
            profile_down: false,
            profile_unheard: false,
            has_no_profiles: false,
            xbox_error: None,
            meddle: None,
            before_renewal: None,
            before_profile: None,
            received: String::new(),
            looks: HashMap::new(),
            changes: Vec::new(),
            refuses_changes: None,
        }));
        for path in [
            "/account/info/get",
            ACCOUNTS,
            "/user/authenticate",
            "/xsts/authorize",
            "/authentication/login_with_xbox",
            "/minecraft/profile",
            "/texture/",
        ] {
            let (cloud, base) = (cloud.clone(), server.base_url());
            server.mock(|when, then| {
                when.path_prefix(path);
                then.respond_with(move |request| cloud.lock().unwrap().answer(request, &base));
            });
        }
        Self(cloud)
    }

    pub(crate) fn cloud(&self) -> MutexGuard<'_, Cloud> {
        self.0.lock().unwrap()
    }

    /// The default connection.
    pub(crate) fn row(&self) -> Row {
        self.cloud()
            .rows
            .first()
            .cloned()
            .expect("nothing is connected")
    }
}

impl Drop for FakeMinecraft {
    fn drop(&mut self) {
        unsafe { std::env::remove_var(TEST_BASE) };
    }
}

/// A skin that is `shade` all over.
pub(crate) fn skin(shade: u8) -> Vec<u8> {
    picture(64, 64, shade)
}

fn picture(width: u32, height: u32, shade: u8) -> Vec<u8> {
    let pixels = [shade, 0, 0, 255].repeat((width * height) as usize);
    let picture = Picture {
        width,
        height,
        pixels,
    };
    picture.to_png().unwrap()
}

impl Cloud {
    fn answer(&mut self, request: &HttpMockRequest, base: &str) -> HttpMockResponse {
        let uri = request.uri();
        let (method, path) = (request.method_str(), uri.path());
        if let Some(route) = path.strip_prefix(ACCOUNTS) {
            let body = serde_json::from_slice(request.body_ref()).unwrap_or_default();
            return self.api(method, route, &body);
        }
        if let Some(name) = path.strip_prefix("/texture/") {
            return self.texture(name);
        }
        let bearer = request.headers_vec().iter().find_map(|(name, value)| {
            (name.eq_ignore_ascii_case("authorization")).then_some(value.as_str())
        });
        let player = |bearer: Option<&str>| {
            let token = bearer?.rsplit_once('-')?.1;
            self.owners.get(&format!("refresh-{token}")).copied()?
        };
        // Each token goes by the number of the refresh token behind it.
        let number = |text: &str| {
            let digits = text.rsplit_once("microsoft-").map_or("", |(_, rest)| rest);
            digits
                .chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        };
        let sent = String::from_utf8_lossy(request.body_ref()).into_owned();
        match (method, path) {
            ("GET", "/account/info/get") => json_answer(json!({
                "id": "user-1", "name": "Me", "email": "", "login": "me",
                "quadrant_sync_limit": 1, "quadrant_share_limit": 1,
            })),
            ("POST", "/user/authenticate") => {
                json_answer(json!({ "Token": format!("xbox-microsoft-{}", number(&sent)) }))
            }
            ("POST", "/xsts/authorize") => match self.xbox_error {
                Some(code) => answer(401, "", &json!({ "XErr": code }).to_string()),
                None => json_answer(json!({
                    "Token": format!("xsts-microsoft-{}", number(&sent)),
                    "DisplayClaims": { "xui": [{ "uhs": "hash" }] },
                })),
            },
            ("POST", "/authentication/login_with_xbox") => json_answer(json!({
                "access_token": format!("minecraft-{}", number(&sent)),
                "expires_in": self.session_secs,
            })),
            (method, path) if path.starts_with("/minecraft/profile") => {
                let player = player(bearer);
                if path == "/minecraft/profile"
                    && let Some(before) = self.before_profile.take()
                {
                    before(self);
                }
                match player {
                    Some(player) if !self.has_no_profiles => {
                        self.minecraft(method, path, player, request, base)
                    }
                    _ => refusal(404, ""),
                }
            }
            _ => refusal(404, ""),
        }
    }

    /// Minecraft's own services, for a player's session.
    fn minecraft(
        &mut self,
        method: &str,
        path: &str,
        player: Player,
        request: &HttpMockRequest,
        base: &str,
    ) -> HttpMockResponse {
        let (id, name) = player;
        if method != "GET" {
            self.changes.push(format!("{method} {path}"));
            if let Some(status) = self.refuses_changes {
                return refusal(status, "");
            }
        }
        let looks = self.looks.entry(name).or_default();
        match (method, path) {
            ("GET", "/minecraft/profile") => {}
            ("POST", "/minecraft/profile/skins") => {
                let form = request.body_ref();
                let find = |wanted: &[u8]| form.windows(wanted.len()).position(|at| at == wanted);
                let start = find(b"\x89PNG").unwrap();
                let end = start + find(b"IEND").unwrap() - start + 8;
                let is_slim = find(b"\r\n\r\nslim\r\n").is_some();
                let variant = if is_slim { "SLIM" } else { "CLASSIC" };
                looks.skin = Some((form[start..end].to_vec(), variant));
            }
            ("DELETE", "/minecraft/profile/skins/active") => looks.skin = None,
            ("PUT", "/minecraft/profile/capes/active") => {
                let body: Value = serde_json::from_slice(request.body_ref()).unwrap();
                looks.cape = Some(body["capeId"].as_str().unwrap().to_string());
            }
            ("DELETE", "/minecraft/profile/capes/active") => looks.cape = None,
            _ => return refusal(404, ""),
        }
        let state = |is_worn: bool| if is_worn { "ACTIVE" } else { "INACTIVE" };
        let skins = looks.skin.iter().map(|(picture, variant)| {
            let address = format!("{base}/texture/{}", texture_name(picture));
            json!({ "id": "skin", "state": "ACTIVE", "url": address, "variant": variant })
        });
        let capes = looks.capes.iter().map(|cape| {
            let is_worn = looks.cape.as_deref() == Some(cape);
            let address = format!("{base}/texture/{cape}");
            json!({ "id": cape, "state": state(is_worn), "url": address, "alias": cape })
        });
        json_answer(json!({
            "id": id.replace('-', ""), "name": name,
            "skins": skins.collect::<Vec<_>>(), "capes": capes.collect::<Vec<_>>(),
        }))
    }

    fn texture(&self, name: &str) -> HttpMockResponse {
        let skins = self.looks.values().filter_map(|looks| looks.skin.as_ref());
        let mut pictures = skins.map(|(picture, _)| picture);
        let has_cape = self.looks.values().any(|looks| looks.capes.contains(&name));
        let picture = match pictures.find(|picture| texture_name(picture) == name) {
            Some(skin) => skin.clone(),
            None if has_cape => picture(64, 32, 9),
            None => return refusal(404, ""),
        };
        HttpMockResponse::builder()
            .status(200)
            .body(picture)
            .build()
    }

    fn api(&mut self, method: &str, route: &str, body: &Value) -> HttpMockResponse {
        self.received += &body.to_string();
        if self.api_down {
            return refusal(503, "");
        }
        let mut parts = route.trim_matches('/').split('/');
        let (first, what) = (parts.next().unwrap(), parts.next());
        let works_when_off = matches!(
            (method, what),
            ("GET", None) | ("DELETE", None) | ("PUT", Some("default"))
        );
        if !self.enabled && !works_when_off {
            return answer(404, "", "Minecraft accounts are not available");
        }
        if self.lacks_scope {
            return answer(403, "insufficient_scope", "Insufficient scope");
        }
        match (method, first, what) {
            ("GET", "", None) => return self.status(),
            ("POST", "connect", Some("start")) => return self.start(body),
            ("POST", "connect", Some("finish")) => return self.finish(body),
            _ => {}
        }
        let id = ConnectionId(first.parse().unwrap());
        let at = self.rows.iter().position(|row| row.id == id);
        if (method, what) == ("PUT", Some("sealed")) {
            return self.store_sealed(id, body);
        }
        let Some(at) = at else {
            return refusal(404, "minecraft_not_connected");
        };
        match (method, what) {
            ("DELETE", None) => {
                self.rows.remove(at);
                self.status()
            }
            ("PUT", Some("default")) => {
                let row = self.rows.remove(at);
                self.rows.insert(0, row);
                self.status()
            }
            ("GET", Some("sealed")) => {
                let row = &self.rows[at];
                match row.protection {
                    Protection::Password => {
                        json_answer(json!({ "envelope": row.stored, "revision": row.revision }))
                    }
                    Protection::Server => answer(404, "", "This Minecraft sign-in has no password"),
                }
            }
            ("POST", Some("unseal")) => {
                let used = body["refresh_token"].as_str().unwrap().to_string();
                if let Some(meddle) = self.meddle.take() {
                    self.change(id, meddle);
                }
                if !self.is_sealed_at(id, &body["expected_revision"]) {
                    return refusal(409, "minecraft_revision_conflict");
                }
                match self.microsoft(&used) {
                    Ok(token) => self.replace(id, Protection::Server, token),
                    Err(refused) => return refused,
                }
                self.connection(id)
            }
            ("POST", Some("token")) => self.renew(id, body),
            ("PUT", Some("profile")) => self.store_profile(id, body),
            _ => refusal(404, ""),
        }
    }

    fn status(&self) -> HttpMockResponse {
        let connections = self.rows.iter().map(|row| self.describe(row));
        json_answer(json!({
            "enabled": self.enabled, "connections": connections.collect::<Vec<_>>(),
        }))
    }

    fn start(&mut self, body: &Value) -> HttpMockResponse {
        let id = match body["id"].as_str() {
            Some(id) => {
                let id = ConnectionId(id.parse().unwrap());
                if self.rows.iter().all(|row| row.id != id) {
                    return refusal(404, "minecraft_not_connected");
                }
                id
            }
            None if self.rows.len() >= MOST_ACCOUNTS => {
                return refusal(409, "minecraft_too_many_accounts");
            }
            None => ConnectionId(Uuid::new_v4()),
        };
        self.pending = Some(id);
        json_answer(json!({
            "id": id,
            "authorize_url": "https://login.microsoftonline.com/authorize",
            "state": "connect-state",
        }))
    }

    fn finish(&mut self, body: &Value) -> HttpMockResponse {
        assert_eq!(body["code"], "code");
        assert_eq!(body["state"], "connect-state");
        let id = self.pending.expect("nothing was started");
        let token = self.next_token(self.player);
        let access_token = self.access_token();
        if body["protection"] == "password" {
            return json_answer(json!({
                "access_token": access_token, "expires_in": 3600, "refresh_token": token,
            }));
        }
        self.store(id, Protection::Server, token);
        let connection = self.describe(self.find(id).unwrap());
        json_answer(json!({
            "access_token": access_token, "expires_in": 3600, "connection": connection,
        }))
    }

    fn store_sealed(&mut self, id: ConnectionId, body: &Value) -> HttpMockResponse {
        let envelope = body["envelope"].as_str().unwrap().to_string();
        if let Some(meddle) = self.meddle.take() {
            self.change(id, meddle);
        }
        match &body["expected_revision"] {
            Value::Null => self.store(id, Protection::Password, envelope),
            expected if self.is_sealed_at(id, expected) => {
                self.replace(id, Protection::Password, envelope);
            }
            _ if self.find(id).is_none() => return refusal(404, "minecraft_not_connected"),
            _ => return refusal(409, "minecraft_revision_conflict"),
        }
        self.connection(id)
    }

    fn store_profile(&mut self, id: ConnectionId, body: &Value) -> HttpMockResponse {
        if self.profile_down {
            return refusal(503, "");
        }
        let expected = &body["expected_revision"];
        if !expected.is_null() && *expected != self.find(id).unwrap().revision {
            return refusal(409, "minecraft_revision_conflict");
        }
        let text = |field: &str| body[field].as_str().unwrap().to_string();
        let profile = (text("uuid"), text("name"));
        let is_same = |row: &Row| {
            row.id != id
                && row
                    .profile
                    .as_ref()
                    .is_some_and(|(uuid, _)| *uuid == profile.0)
        };
        if let Some(older) = self.rows.iter().position(is_same) {
            let newer = self.rows.iter().position(|row| row.id == id).unwrap();
            self.rows[older] = self.rows[newer].clone();
            self.rows.remove(older.max(newer));
        }
        self.change(id, |row| row.profile = Some(profile));
        if self.profile_unheard {
            return refusal(503, "");
        }
        self.connection(id)
    }

    fn renew(&mut self, id: ConnectionId, body: &Value) -> HttpMockResponse {
        if let Some(before) = self.before_renewal.take() {
            self.change(id, before);
        }
        let row = self.find(id).unwrap().clone();
        let used = match (row.protection, body["refresh_token"].as_str()) {
            (Protection::Server, Some(_)) => return refusal(409, "minecraft_revision_conflict"),
            (Protection::Password, None) => return refusal(409, "minecraft_password_required"),
            (Protection::Server, None) => row.stored.clone(),
            (Protection::Password, Some(token)) => token.to_string(),
        };
        self.renewals += 1;
        let renewed = match self.microsoft(&used) {
            Ok(token) => token,
            Err(refused) => {
                // The API can't tell which sign-in an envelope holds.
                if self.revoked && row.protection == Protection::Server {
                    self.change(id, |row| row.needs_reconnect = true);
                }
                return refused;
            }
        };
        let mut answer = json!({ "access_token": self.access_token(), "expires_in": 3600 });
        match row.protection {
            Protection::Password => answer["refresh_token"] = renewed.into(),
            Protection::Server => self.replace(id, row.protection, renewed),
        }
        json_answer(answer)
    }

    /// Microsoft's answer to a refresh token: a new one, or the API's refusal.
    fn microsoft(&mut self, used: &str) -> Result<String, HttpMockResponse> {
        if self.microsoft_down {
            return Err(refusal(502, ""));
        }
        if self.revoked {
            return Err(refusal(409, "minecraft_reconnect_needed"));
        }
        let owner = self.owners.get(used).copied().unwrap_or(self.player);
        Ok(self.next_token(owner))
    }

    fn find(&self, id: ConnectionId) -> Option<&Row> {
        self.rows.iter().find(|row| row.id == id)
    }

    fn is_sealed_at(&self, id: ConnectionId, expected: &Value) -> bool {
        self.find(id)
            .is_some_and(|row| row.protection == Protection::Password && *expected == row.revision)
    }

    /// Has another computer connect the default account anew, or the first one.
    pub(crate) fn connect(&mut self, protection: Protection, stored: String) -> ConnectionId {
        let id = self.rows.first().map(|row| row.id);
        let id = id.unwrap_or_else(|| ConnectionId(Uuid::new_v4()));
        self.store(id, protection, stored);
        id
    }

    /// Has another computer connect one more account, whose name it told.
    pub(crate) fn connect_another(&mut self, player: Player) -> ConnectionId {
        let id = ConnectionId(Uuid::new_v4());
        let token = self.next_token(Some(player));
        self.store(id, Protection::Server, token);
        self.change(id, |row| {
            row.profile = Some((player.0.to_string(), player.1.to_string()));
        });
        id
    }

    /// Stores a new sign-in. It may be another Minecraft account, so the
    /// profile goes.
    fn store(&mut self, id: ConnectionId, protection: Protection, stored: String) {
        self.revision += 1;
        let new = Row {
            id,
            protection,
            revision: self.revision,
            stored,
            profile: None,
            needs_reconnect: false,
            connected_at: 1_796_083_200 + self.revision,
        };
        match self.rows.iter_mut().find(|row| row.id == id) {
            Some(row) => *row = new,
            None => self.rows.push(new),
        }
    }

    fn replace(&mut self, id: ConnectionId, protection: Protection, stored: String) {
        self.change(id, |row| {
            row.protection = protection;
            row.stored = stored;
            row.needs_reconnect = false;
        });
    }

    /// Lets `change` work on a connection, which then has another revision.
    fn change(&mut self, id: ConnectionId, change: impl FnOnce(&mut Row)) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
            self.revision += 1;
            row.revision = self.revision;
            change(row);
        }
    }

    fn connection(&self, id: ConnectionId) -> HttpMockResponse {
        json_answer(self.describe(self.find(id).unwrap()))
    }

    fn describe(&self, row: &Row) -> Value {
        json!({
            "id": row.id,
            "is_default": self.rows[0].id == row.id,
            "protection": row.protection,
            "revision": row.revision,
            "needs_reconnect": row.needs_reconnect,
            "uuid": row.profile.as_ref().map(|(uuid, _)| uuid),
            "name": row.profile.as_ref().map(|(_, name)| name),
            "connected_at": row.connected_at,
        })
    }

    fn next_token(&mut self, owner: Option<Player>) -> String {
        self.tokens += 1;
        let token = format!("refresh-{}", self.tokens);
        self.owners.insert(token.clone(), owner);
        token
    }

    /// The one that came with the last refresh token.
    fn access_token(&self) -> String {
        format!("microsoft-{}", self.tokens)
    }
}

/// Minecraft names a picture after what is in it.
fn texture_name(picture: &[u8]) -> String {
    use sha1::{Digest as _, Sha1};
    Sha1::digest(picture)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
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
