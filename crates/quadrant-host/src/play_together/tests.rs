//! Two Quadrants that play together, with a made-up API and games, a real relay
//! in between, and a server that greets in place of the world.

use std::{
    collections::HashMap,
    fs,
    net::{Ipv4Addr, UdpSocket},
    os::unix::fs::PermissionsExt as _,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use httpmock::HttpMockResponse;
use mjolnir::{
    PrivateKey,
    tunnel::{
        Authorize, Permits, Question, ServerConfig, ServerHandle, TunnelServer, iroh::SecretKey,
    },
};
use quadrant_core::{
    account::play::{GuestState, JoinBy, Visibility},
    error::ErrorCode,
    events::{HostEvent, PlayTogetherChange},
    fs::sha512_hex,
    launcher::{instance::NewInstance, options::InstanceOptions},
    models::{InstalledMod, JavaChoice, Notification, PackServer, modpack_path},
    modpacks,
    settings::{LAUNCHER_JAVA, PLAY_DIRECTLY},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

use super::{
    OpenWorld, WayTaken,
    direct::{bound, tests::CERTIFICATE},
    hosting::{HostStep, OpenSession},
    joining::{JoinStep, PackHere, Plan},
    pack::Offer,
    worlds::last_port,
};
use crate::{
    QuadrantHost,
    launcher::{PlayOptions, Stop},
    testing::{Fixture, Folders, PACK, next_event, notification, serve_version},
};

mod direct;
mod direct_only;
mod live;

const ALL: [&str; 3] = ["launcher", "social", "p2p"];

/// Runs until its file is gone.
const GAME: &str = r#"#!/bin/sh
case "$*" in *-XshowSettings*) echo ' java.version = 21.0.5' >&2; exit 0;; esac
echo "arguments: $*"
trap 'exit 0' TERM
while [ -e "$0" ]; do sleep 0.05; done
"#;

/// The one session of the made-up API.
#[derive(Default)]
struct Session {
    is_open: bool,
    host_key: String,
    about: Value,
    visibility: String,
    /// By the access tokens of the guests: id, key and state.
    guests: HashMap<String, (String, Option<String>, String)>,
    /// The ids for direct connections that came, by the access tokens of who
    /// sent them.
    endpoints: HashMap<String, String>,
    /// Where two who agreed find each other.
    direct: Value,
    /// Answers with that whoever agreed, as no API may.
    is_careless: bool,
    /// Whether the relay may carry the game. An API from before doesn't say.
    relayed: Option<bool>,
    /// What came, without the keys.
    requests: Vec<String>,
    /// How often the relay asked about a guest's key.
    guests_at_relay: usize,
    /// Refuses everything with this code.
    refuses: Option<&'static str>,
    /// Answers nothing for as long.
    is_slow: bool,
}

#[derive(Clone)]
struct FakeApi {
    session: Arc<Mutex<Session>>,
    relay: Value,
    relay_port: u16,
}

fn person(token: &str) -> Value {
    json!({ "username": token, "display_name": token.to_uppercase() })
}

impl Session {
    fn with_relayed(&self, mut answer: Value) -> Value {
        if let Some(relayed) = self.relayed {
            answer["relayed"] = relayed.into();
        }
        answer
    }
}

impl FakeApi {
    fn now(&self) -> std::sync::MutexGuard<'_, Session> {
        self.session.lock().unwrap()
    }

    fn direct(&self, now: &Session, is_agreed: bool) -> Value {
        match is_agreed || now.is_careless {
            true => now.direct.clone(),
            false => Value::Null,
        }
    }

    fn session(&self, now: &Session) -> Value {
        let guests = now.guests.iter().map(|(token, (id, key, state))| {
            json!({ "id": id, "person": person(token), "guest_key": key, "state": state })
        });
        now.with_relayed(json!({
            "id": "s", "relay": self.relay, "relay_port": self.relay_port,
            "visibility": now.visibility, "max_guests": 8, "guests": guests.collect::<Vec<_>>(),
            "direct": self.direct(now, now.endpoints.contains_key("access")),
        }))
    }

    fn join(&self, now: &Session, token: &str) -> Value {
        let (id, _, state) = &now.guests[token];
        let is_in = state == "accepted";
        let only_in = |value: Value| if is_in { value } else { Value::Null };
        let about = |key: &str| now.about[key].clone();
        let hosts = now.endpoints.get("access");
        let is_agreed = hosts.is_some() && now.endpoints.contains_key(token);
        let mut direct = self.direct(now, is_agreed);
        if direct.is_object() {
            let other = || SecretKey::generate().public().to_string();
            direct["endpoint_id"] = hosts.cloned().unwrap_or_else(other).into();
        }
        now.with_relayed(json!({
            "id": id, "session_id": "s", "state": state, "host": person("access"),
            "world_name": about("world_name"), "minecraft_version": about("minecraft_version"),
            "loader": about("loader"), "pack_name": about("pack_name"),
            "mod_count": about("mod_count"), "relay": only_in(self.relay.clone()),
            "relay_port": only_in(self.relay_port.into()),
            "host_key": only_in(now.host_key.clone().into()), "direct": only_in(direct),
        }))
    }

    fn answer(&self, token: &str, method: &str, path: &str, body: &Value) -> (u16, Value) {
        self.now().requests.push(format!("{token} {method} {path}"));
        while self.now().is_slow {
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut now = self.now();
        if let Some(code) = now.refuses {
            return (403, code.into());
        }
        let over = (404, json!("play_session_not_found"));
        let is_strict = now.relayed == Some(false) && !now.is_careless;
        if (method, path) == ("POST", "/play/look") {
            return match now.relayed {
                Some(_) => (200, now.with_relayed(json!({}))),
                None => (404, Value::Null),
            };
        }
        if let ("POST", "/play/sessions" | "/play/joins") = (method, path) {
            assert_eq!(body["without_relay"], true);
            if is_strict && body["endpoint_id"].is_null() {
                return (409, "play_direct_only".into());
            }
            match body["endpoint_id"].as_str() {
                Some(id) => now.endpoints.insert(token.into(), id.into()),
                None => now.endpoints.remove(token),
            };
        }
        let parts: Vec<_> = path.trim_start_matches("/play/").split('/').collect();
        if (method, parts.as_slice()) == ("POST", &["sessions"]) {
            now.is_open = true;
            now.guests.clear();
            now.host_key = body["host_key"].as_str().unwrap().into();
            now.visibility = body["visibility"].as_str().unwrap().into();
            now.about = body.clone();
            let mut opened = self.session(&now);
            opened["code"] = "01ABCDEFGH".into();
            return (201, opened);
        }
        if is_strict && !now.endpoints.contains_key("access") {
            now.is_open = false;
        }
        if !now.is_open {
            return over;
        }
        let by_id = |now: &Session, id: &str| {
            let mut guests = now.guests.iter();
            guests
                .find(|(_, guest)| guest.0 == id)
                .map(|it| it.0.clone())
        };
        match (method, parts.as_slice()) {
            ("POST", ["sessions", "s", "alive"]) => (200, self.session(&now)),
            ("DELETE", ["sessions", "s"]) => {
                now.is_open = false;
                (204, Value::Null)
            }
            ("POST", ["sessions", "s", "guests", id]) => {
                let guest = by_id(&now, id).unwrap();
                let state = match body["accept"].as_bool().unwrap() {
                    true => "accepted",
                    false => "refused",
                };
                now.guests.get_mut(&guest).unwrap().2 = state.into();
                let session = self.session(&now);
                let mut guests = session["guests"].as_array().unwrap().iter();
                (200, guests.find(|it| it["id"] == *id).unwrap().clone())
            }
            ("DELETE", ["sessions", "s", "guests", id]) => {
                let guest = by_id(&now, id).unwrap();
                now.guests.get_mut(&guest).unwrap().2 = "refused".into();
                (204, Value::Null)
            }
            ("POST", ["joins"]) => {
                if body["code"] != "01ABCDEFGH" && body["session_id"] != "s" {
                    return (404, "play_code_unknown".into());
                }
                let key = body["guest_key"].as_str().map(str::to_string);
                let new = (format!("g-{token}"), None, "asking".to_string());
                let guest = now.guests.entry(token.into()).or_insert(new);
                guest.1 = key;
                if guest.2 == "invited" {
                    guest.2 = "accepted".into();
                }
                (200, self.join(&now, token))
            }
            ("GET", ["joins", _]) => (200, self.join(&now, token)),
            ("DELETE", ["joins", _]) => {
                now.guests.remove(token);
                (204, Value::Null)
            }
            _ => panic!("{method} {path}"),
        }
    }

    fn serve(&self, fixture: &Fixture) {
        let api = self.clone();
        fixture.server.mock(|when, then| {
            when.path_prefix("/play/");
            then.respond_with(move |request| {
                let token = request.headers()["authorization"]
                    .to_str()
                    .unwrap()
                    .to_string();
                let token = token.trim_start_matches("Bearer ");
                let body = serde_json::from_slice(request.body_ref()).unwrap_or_default();
                let (path, method) = (
                    request.uri().path().to_string(),
                    request.method().to_string(),
                );
                let (status, answer) = api.answer(token, &method, &path, &body);
                let mut response = HttpMockResponse::builder().status(status);
                if let (400.., Some(code)) = (status, answer.as_str()) {
                    response = response.header("X-Quadrant-Error-Code", code);
                }
                response.body(answer.to_string()).build()
            });
        });
    }
}

/// What the API tells its relay.
impl Authorize for FakeApi {
    async fn permits(&self, question: Question) -> anyhow::Result<Option<Permits>> {
        let mut now = self.now();
        let key = question.key.to_string();
        let mut permits = Permits::default();
        let port = || vec![super::tunnel::local(self.relay_port).parse().unwrap()];
        if !now.is_open {
            return Ok(None);
        }
        if key == now.host_key {
            permits.listen = port();
            return Ok(Some(permits));
        }
        now.guests_at_relay += 1;
        let mut guests = now.guests.values();
        let is_in = guests.any(|(_, its, state)| its.as_ref() == Some(&key) && state == "accepted");
        permits.open = port();
        Ok(is_in.then_some(permits))
    }
}

/// Somebody's computer with a Quadrant on it.
struct Computer {
    quadrant: QuadrantHost,
}

impl Computer {
    fn new(folders: &Folders, server: &str) -> Self {
        let java = folders.path().join("java");
        fs::write(&java, GAME).unwrap();
        fs::set_permissions(&java, fs::Permissions::from_mode(0o755)).unwrap();
        let path = java.to_str().unwrap().to_string();
        folders.set(&LAUNCHER_JAVA, JavaChoice::Path { path });
        Self {
            quadrant: folders.host_from(server, &ALL),
        }
    }

    fn joined(&self) -> JoinStep {
        self.quadrant.joining().unwrap().step
    }

    async fn until_ready(&self) -> Plan {
        until("the plan", || match self.joined() {
            JoinStep::Ready(plan) => Some(plan),
            JoinStep::Ended(why) => panic!("{why}"),
            _ => None,
        })
        .await
    }

    async fn until_out(&self) -> ErrorCode {
        until("the end of joining", || match self.joined() {
            JoinStep::Ended(why) => Some(why),
            _ => None,
        })
        .await
    }

    fn open(&self) -> Option<OpenSession> {
        match self.quadrant.hosting()?.step {
            HostStep::Open(session) => Some(session),
            HostStep::Opening => None,
            HostStep::Ended(why) => panic!("{why}"),
        }
    }

    /// As the server would.
    async fn notify(&self, kind: &str, about: Value) {
        static COUNT: Mutex<usize> = Mutex::new(0);
        let count = {
            let mut count = COUNT.lock().unwrap();
            *count += 1;
            *count
        };
        let news = Notification {
            notification_type: Some(kind.to_string()),
            resource_id: Some("g-guest".to_string()),
            message: about.to_string(),
            ..notification(&format!("n{count}"))
        };
        let notifications = &self.quadrant.inner.notifications;
        notifications.take_in(vec![news]).await.unwrap();
    }

    fn worlds(&self) -> Vec<String> {
        let worlds = self.quadrant.open_worlds().into_iter();
        worlds.map(|world| world.name).collect()
    }
}

async fn until<T>(what: &str, mut is_there: impl FnMut() -> Option<T>) -> T {
    let begun = Instant::now();
    loop {
        if let Some(there) = is_there() {
            return there;
        }
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "waited for {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A world that is open to LAN. It greets whoever comes, and says it goes on
/// saying where it is until it is closed.
struct World {
    port: u16,
    tasks: Vec<JoinHandle<()>>,
}

impl World {
    async fn open(game_folder: &std::path::Path, said_on: u16) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        fs::create_dir_all(game_folder.join("logs")).unwrap();
        fs::write(
            game_folder.join("logs/latest.log"),
            format!("[12:00:00] [Server thread/INFO]: Started serving on {port}\n"),
        )
        .unwrap();
        let greets = tokio::spawn(async move {
            while let Ok((mut player, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let _ = player.write_all(b"welcome").await;
                    // Stays until the player goes.
                    let _ = player.read(&mut [0]).await;
                });
            }
        });
        let says = tokio::spawn(async move {
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let words = format!("[MOTD]Alex - Home[/MOTD][AD]{port}[/AD]");
            loop {
                let _ = socket.send_to(words.as_bytes(), (Ipv4Addr::LOCALHOST, said_on));
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });
        Self {
            port,
            tasks: vec![greets, says],
        }
    }

    fn close(self) {
        self.tasks.iter().for_each(JoinHandle::abort);
    }
}

fn free_port() -> u16 {
    let socket = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    socket.local_addr().unwrap().port()
}

async fn relay(api: &Arc<Mutex<Session>>) -> (FakeApi, ServerHandle, JoinHandle<()>) {
    let key = PrivateKey::generate();
    let port = free_port();
    let api = FakeApi {
        session: api.clone(),
        relay: json!({
            "address": format!("127.0.0.1:{port}"),
            "public_key": key.public_key().to_string(),
        }),
        relay_port: 20_000 + port % 10_000,
    };
    let mut config = ServerConfig::new(key, api.clone());
    config.limits.sessions_per_key = 2;
    let listen = format!("127.0.0.1:{port}").parse().unwrap();
    let server = TunnelServer::bind(listen, config).await.unwrap();
    let handle = server.handle();
    let task = tokio::spawn(async move { drop(server.run().await) });
    (api, handle, task)
}

/// What the server behind `address` says first, unless nobody gets there.
async fn greeting(address: &str) -> String {
    let asked = async {
        let mut world = TcpStream::connect(address).await?;
        let mut said = [0; 7];
        world.read_exact(&mut said).await?;
        std::io::Result::Ok(said)
    };
    match tokio::time::timeout(Duration::from_secs(10), asked).await {
        Ok(Ok(said)) => String::from_utf8_lossy(&said).into_owned(),
        _ => "nobody".to_string(),
    }
}

/// The server that the game of `instance` was started into.
fn went_to(quadrant: &QuadrantHost, instance: &str) -> Option<String> {
    let log = quadrant.launcher().log(instance).ok()?;
    let line = log
        .iter()
        .rev()
        .find(|line| line.text.contains("--server"))?;
    let mut words = line.text.split(' ').skip_while(|word| *word != "--server");
    let host = words.nth(1)?;
    Some(format!("{host}:{}", words.nth(1)?))
}

fn demo() -> PlayOptions {
    PlayOptions {
        demo: true,
        ..PlayOptions::default()
    }
}

struct Party {
    host: Computer,
    guest: Computer,
    api: FakeApi,
    relay: ServerHandle,
    relay_task: JoinHandle<()>,
    /// Where the games here say that they are open.
    lan: u16,
    follows: JoinHandle<()>,
    instance: String,
}

impl Drop for Party {
    fn drop(&mut self) {
        self.follows.abort();
        self.relay_task.abort();
    }
}

impl Party {
    /// The server hears it after the app shows it.
    async fn until_closed(&self) {
        until("the server to hear it", || {
            (!self.api.now().is_open).then_some(())
        })
        .await;
    }

    /// A game runs at the host's with a modpack, and nobody hosts yet.
    async fn new(fixture: &Fixture, guest: &Folders) -> Self {
        serve_version(&fixture.server);
        let (api, relay, relay_task) = relay(&Arc::default()).await;
        api.serve(fixture);
        fixture.serve_account("access", &[]);
        guest.store_tokens("guest");

        write_hosts_pack(&fixture.server, &fixture.folders);

        let host = Computer::new(&fixture.folders, &fixture.server.base_url());
        let guest = Computer::new(guest, &fixture.server.base_url());
        let new = NewInstance {
            name: "a".to_string(),
            minecraft_version: "1.21.1".to_string(),
            loader: None,
            options: InstanceOptions::default(),
        };
        let launcher = host.quadrant.launcher();
        let made = launcher.create_with_modpack(new, PACK, false).await;
        let instance = made.unwrap().id().to_string();
        let lan = free_port();
        let follows = tokio::spawn({
            let quadrant = host.quadrant.clone();
            async move { quadrant.follow_worlds_on(lan).await }
        });
        launcher.play(&instance, demo()).await.unwrap();
        Self {
            host,
            guest,
            api,
            relay,
            relay_task,
            lan,
            follows,
            instance,
        }
    }

    async fn open_world(&self) -> World {
        let folder = self.host.quadrant.launcher().game_folder(&self.instance);
        World::open(&folder.unwrap(), self.lan).await
    }

    /// Opens a world and waits until friends can come.
    async fn open_to_friends(&self) -> World {
        let world = self.open_world().await;
        let quadrant = &self.host.quadrant;
        until("the world", || {
            (!self.host.worlds().is_empty()).then_some(())
        })
        .await;
        quadrant
            .host_world(&self.instance, Visibility::Invited, false)
            .unwrap();
        until("the session", || self.host.open()).await;
        world
    }

    /// The guest asks with the code and is let in.
    async fn let_guest_in(&self) -> Plan {
        let code = self.host.open().unwrap().code;
        self.guest
            .quadrant
            .join_world(JoinBy::Code(code), false)
            .unwrap();
        until("the question", || {
            matches!(self.guest.joined(), JoinStep::Asking).then_some(())
        })
        .await;
        self.host
            .notify("play_join_request", self.about_guest())
            .await;
        until("the guest", || self.host.open()?.guests.first().cloned()).await;
        self.host
            .quadrant
            .answer_guest("g-guest", true)
            .await
            .unwrap();
        self.guest
            .notify(
                "play_join_answer",
                json!({ "session_id": "s", "accepted": true }),
            )
            .await;
        self.guest.until_ready().await
    }

    fn about_guest(&self) -> Value {
        json!({ "session_id": "s", "guest_id": "g-guest", "person": person("guest") })
    }

    /// As if the host had invited them.
    fn invite_guest(&self) {
        let guest = ("g-guest".to_string(), None, "invited".to_string());
        self.api.now().guests.insert("guest".into(), guest);
    }

    /// Has the host hear of `guest` at once, who may come in by now.
    async fn announce(&self, guest: &Computer) {
        until("the place", || guest.quadrant.joining()?.world).await;
        self.host
            .notify("play_guest_joined", self.about_guest())
            .await;
    }

    async fn until_asked(&self, request: &str) {
        until(request, || {
            let now = self.api.now();
            now.requests.iter().any(|it| it == request).then_some(())
        })
        .await;
    }

    /// What the guest's Quadrant changed at the server.
    fn guests_changes(&self) -> Vec<String> {
        let mut requests = self.requests();
        requests.retain(|it| it.starts_with("guest ") && !it.contains(" GET "));
        requests
    }

    fn requests(&self) -> Vec<String> {
        std::mem::take(&mut self.api.now().requests)
    }
}

/// The pack for a game without a loader, which the stand-in for Mojang has.
fn write_vanilla_pack(folders: &Folders, mods: &[InstalledMod]) {
    folders.write_pack(mods);
    let manifest = folders.pack_file("modConfigV2.json");
    let text = fs::read_to_string(&manifest).unwrap();
    let mut pack: Value = serde_json::from_str(&text).unwrap();
    pack["modLoader"] = "Unknown".into();
    fs::write(manifest, pack.to_string()).unwrap();
}

/// One with a mod that `server` has, beside a file that nobody else can get.
fn write_hosts_pack(server: &httpmock::MockServer, folders: &Folders) {
    server.mock(|when, then| {
        when.method("GET").path("/shared.jar");
        then.status(200).body("jar of shared");
    });
    let shared = InstalledMod {
        name: "shared".to_string(),
        sha512: Some(sha512_hex(b"jar of shared")),
        ..InstalledMod::minimal(
            "shared".to_string(),
            quadrant_core::models::ModSource::Modrinth,
            server.url("/shared.jar"),
        )
    };
    write_vanilla_pack(folders, &[shared]);
    let server = PackServer::new("Ours", "play.example.com").unwrap();
    modpacks::set_server(&folders.mc_folder, PACK, Some(server)).unwrap();
    fs::write(folders.pack_file("shared.jar"), b"jar of shared").unwrap();
    fs::write(folders.pack_file("own.jar"), b"only here").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_friend_gets_the_modpack_and_into_the_world() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let party = Party::new(&fixture, &folders).await;
    let (host, guest) = (&party.host, &party.guest);
    let mut events = host.quadrant.subscribe_events();

    let refused = host
        .quadrant
        .host_world(&party.instance, Visibility::Invited, false);
    assert_eq!(
        ErrorCode::classify(&refused.unwrap_err()),
        Some(ErrorCode::WorldNotOpen)
    );
    let world = party.open_to_friends().await;
    let opened = HostEvent::PlayTogether(PlayTogetherChange::WorldOpened {
        instance: party.instance.clone(),
    });
    next_event(&mut events, |event| *event == opened).await;
    assert_eq!(host.worlds(), ["Home"]);
    let about = party.api.now().about.clone();
    assert_eq!(
        (
            &about["world_name"],
            &about["loader"],
            &about["pack_name"],
            &about["mod_count"]
        ),
        (&json!("Home"), &json!("Vanilla"), &json!(PACK), &json!(1))
    );

    let plan = party.let_guest_in().await;
    let pack = plan.modpack.unwrap();
    let worlds = host.quadrant.open_worlds();
    let offer = Offer::of(&host.quadrant, &worlds[0]).await.unwrap();
    let offered = offer.modpack.unwrap();
    assert_eq!((offered.server, &pack.contents.server), (None, &None));
    // The guest has one of this name, which has nothing to do with it.
    assert_eq!(
        (pack.contents.name.as_str(), pack.here),
        ("pack 2", PackHere::Missing)
    );
    assert_eq!(
        (plan.only_on_host, plan.instance),
        (vec!["own.jar".to_string()], None)
    );
    assert!(!modpack_path(&folders.mc_folder, "pack 2").exists());

    guest.quadrant.play_joined_world(demo()).await.unwrap();
    let JoinStep::Playing { instance } = guest.joined() else {
        panic!("{:?}", guest.joined());
    };
    let jar = modpack_path(&folders.mc_folder, "pack 2").join("shared.jar");
    assert_eq!(fs::read(jar).unwrap(), b"jar of shared");
    let info = guest.quadrant.launcher().get(&instance).unwrap();
    assert_eq!(info.modpack.as_deref(), Some("pack 2"));
    let address = until("the game", || went_to(&guest.quadrant, &instance)).await;
    assert_ne!(address, format!("127.0.0.1:{}", world.port));
    assert_eq!(greeting(&address).await, "welcome");
    let way = || guest.quadrant.joining().unwrap().way;
    assert_eq!(way(), Some(WayTaken::Relay));

    // The relay starts anew in between.
    let relay_keys = [party.api.now().host_key.clone()];
    party.relay.end(&relay_keys[0].parse().unwrap());
    until("the way to be lost", || {
        (!host.open()?.is_connected).then_some(())
    })
    .await;
    until("the way to be back", || {
        host.open()?.is_connected.then_some(())
    })
    .await;
    let begun = Instant::now();
    while greeting(&address).await != "welcome" {
        assert!(begun.elapsed() < Duration::from_secs(30));
    }

    // After the game there is no way in, but the next one is quick.
    let launcher = guest.quadrant.launcher();
    launcher.stop(&instance, Stop::Politely).await.unwrap();
    let plan = guest.until_ready().await;
    assert_eq!(plan.modpack.unwrap().here, PackHere::Same);
    assert_eq!(plan.instance, Some(instance.clone()));
    assert_eq!(greeting(&address).await, "nobody");
    assert_eq!(way(), None);
    // Somebody who plays elsewhere gets the address alone.
    let address = guest.quadrant.joined_address().await.unwrap();
    assert_eq!(way(), Some(WayTaken::Relay));
    assert_eq!(
        guest.quadrant.joining().unwrap().address,
        Some(address.clone())
    );
    assert_eq!(greeting(&address).await, "welcome");

    world.close();
    let why = until("the end of hosting", || {
        match host.quadrant.hosting()?.step {
            HostStep::Ended(why) => Some(why),
            _ => None,
        }
    });
    assert_eq!(why.await, ErrorCode::WorldNotOpen);
    party.until_closed().await;
    assert_eq!(greeting(&address).await, "nobody");
    guest
        .notify(
            "play_invite",
            json!({ "session_id": "s", "person": person("access"), "world_name": "Home" }),
        )
        .await;
    assert_eq!(guest.until_out().await, ErrorCode::PlayOver);
    assert!(host.worlds().is_empty());
}

impl Computer {
    fn connects_directly(&self, answer: bool) {
        let change = |values: &mut _| PLAY_DIRECTLY.write(values, answer);
        self.quadrant.change_settings(change).unwrap();
    }
}

impl Party {
    /// Where nobody helps to find each other, and the URL of it.
    fn meets_nowhere(&self, certificate: &str) -> String {
        let url = format!("https://127.0.0.1:{}", free_port());
        self.api.now().direct = json!({ "relay_url": url, "relay_cert": certificate });
        url
    }

    /// The host lets friends in, and the guest comes as one who was invited.
    async fn meet(&self) {
        self.meet_for_once(false, false).await;
    }

    /// With who agrees to direct connections for this world alone.
    async fn meet_for_once(&self, host_agrees: bool, guest_agrees: bool) {
        let host = &self.host.quadrant;
        host.host_world(&self.instance, Visibility::Invited, host_agrees)
            .unwrap();
        until("the session", || self.host.open()).await;
        self.invite_guest();
        let by = JoinBy::Session("s".to_string());
        self.guest.quadrant.join_world(by, guest_agrees).unwrap();
        self.announce(&self.guest).await;
        self.guest.until_ready().await;
    }

    async fn part(&self) {
        let (host, guest) = (&self.host.quadrant, &self.guest.quadrant);
        tokio::join!(host.stop_playing_together(), guest.stop_playing_together());
        assert!(!self.api.now().is_open);
    }
}

/// Two endpoints that meet tell each other their addresses, so nobody may have
/// one without two who agreed. An app from before that is like one without an
/// answer: it sends no id.
#[tokio::test(flavor = "multi_thread")]
async fn a_direct_way_takes_two_who_agreed() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let party = Party::new(&fixture, &folders).await;
    let (host, guest) = (&party.host, &party.guest);
    let _world = party.open_world().await;
    until("the world", || (!host.worlds().is_empty()).then_some(())).await;

    let mut ids = Vec::new();
    for (case, hosts, guests, certificate, is_careless, bound_by) in [
        ("nobody was asked", None, None, CERTIFICATE, false, 0),
        ("a careless API", None, None, CERTIFICATE, true, 0),
        ("the guest", None, Some(true), CERTIFICATE, false, 0),
        ("the host", Some(true), Some(false), CERTIFICATE, false, 1),
        (
            "the host again",
            Some(true),
            Some(false),
            CERTIFICATE,
            true,
            1,
        ),
        ("no", Some(false), Some(false), CERTIFICATE, true, 0),
        ("unreadable", Some(true), Some(true), "?", false, 0),
        ("both", Some(true), Some(true), CERTIFICATE, false, 2),
        ("an API without it", Some(true), Some(true), "", false, 0),
    ] {
        for (who, answer) in [(host, hosts), (guest, guests)] {
            if let Some(answer) = answer {
                who.connects_directly(answer);
            }
        }
        let url = party.meets_nowhere(certificate);
        party.api.now().is_careless = is_careless;
        if certificate.is_empty() {
            party.api.now().direct = Value::Null;
        }

        party.meet().await;
        let sent = party.api.now().endpoints.clone();
        for (who, answer) in [("access", hosts), ("guest", guests)] {
            let id = sent.get(who);
            assert_eq!(id.is_some(), answer == Some(true), "{case}: {who}");
            ids.extend(id.cloned());
        }
        assert_eq!(guest.quadrant.joining().unwrap().way, None, "{case}");
        let begun = Instant::now();
        let address = guest.quadrant.joined_address().await.unwrap();
        let waited = begun.elapsed();
        assert_eq!(greeting(&address).await, "welcome", "{case}");
        let way = guest.quadrant.joining().unwrap().way;
        assert_eq!(way, Some(WayTaken::Relay), "{case}");
        let at_most = if bound_by == 2 { 10 } else { 4 };
        assert!(waited < Duration::from_secs(at_most), "{case}: {waited:?}");
        let bound = until("the host's endpoint", || {
            let bound = bound::at(&url);
            (bound.len() >= bound_by).then_some(bound)
        })
        .await;
        assert_eq!(bound.len(), bound_by, "{case}");

        party.part().await;
        bound::are_free(bound.concat()).await;
        assert_eq!(bound::at(&url).len(), bound_by, "{case}");
    }
    // None came twice.
    let count = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), count);
}

#[tokio::test(flavor = "multi_thread")]
async fn whoever_quits_leaves_no_endpoint() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let party = Party::new(&fixture, &folders).await;
    let (host, guest) = (&party.host, &party.guest);
    let _world = party.open_world().await;
    until("the world", || (!host.worlds().is_empty()).then_some(())).await;
    host.connects_directly(true);
    guest.connects_directly(true);
    let url = party.meets_nowhere(CERTIFICATE);
    party.meet().await;
    // The guest still looks for the host.
    let bound = until("both endpoints", || {
        let bound = bound::at(&url);
        (bound.len() == 2).then_some(bound)
    })
    .await;
    let socket = bound[1][0];
    assert!(UdpSocket::bind(socket).is_err());
    party.requests();
    party.part().await;
    let mut requests = party.requests();
    requests.retain(|it| it.contains(" DELETE "));
    requests.sort();
    let all = [
        "access DELETE /play/sessions/s",
        "guest DELETE /play/joins/g-guest",
    ];
    assert_eq!(requests, all);
    bound::are_free(bound.concat()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guest_who_is_taken_out_is_out_at_once() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let party = Party::new(&fixture, &folders).await;
    let (host, guest) = (&party.host, &party.guest);
    let _world = party.open_to_friends().await;
    party.let_guest_in().await;
    let address = guest.quadrant.joined_address().await.unwrap();
    let mut player = TcpStream::connect(&address).await.unwrap();
    player.read_exact(&mut [0; 7]).await.unwrap();

    // Something else waits for the server then, which takes its time.
    party.requests();
    party.api.now().is_slow = true;
    host.notify("play_join_request", party.about_guest()).await;
    party
        .until_asked("access POST /play/sessions/s/alive")
        .await;
    let removes = tokio::spawn({
        let quadrant = host.quadrant.clone();
        async move { quadrant.remove_guest("g-guest").await }
    });
    let mut rest = [0; 1];
    let cut = tokio::time::timeout(Duration::from_secs(5), player.read(&mut rest));
    assert!(
        matches!(cut.await, Ok(Ok(0) | Err(_))),
        "the connection stayed"
    );
    party.api.now().is_slow = false;
    removes.await.unwrap().unwrap();
    assert_eq!(host.open().unwrap().guests[0].state, GuestState::Refused);
    assert_eq!(greeting(&address).await, "nobody");
    guest
        .notify(
            "play_join_answer",
            json!({ "session_id": "s", "accepted": false }),
        )
        .await;
    assert_eq!(guest.until_out().await, ErrorCode::PlayRefused);

    // Whoever stops says so to the server.
    party.requests();
    let quadrant = &host.quadrant;
    quadrant.stop_playing_together().await;
    assert_eq!(quadrant.hosting(), None);
    assert_eq!(party.requests(), ["access DELETE /play/sessions/s"]);
    let refused = quadrant.new_world_code().await.unwrap_err();
    assert_eq!(ErrorCode::classify(&refused), Some(ErrorCode::NotHosting));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_goes_wrong_is_told_by_its_code() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let party = Party::new(&fixture, &folders).await;
    let (host, guest) = (&party.host, &party.guest);
    let world = party.open_to_friends().await;
    let code = host.open().unwrap().code;

    let unknown = quadrant_core::links::PlayCode::parse("ZZZZZ-ZZZZZ").unwrap();
    guest
        .quadrant
        .join_world(JoinBy::Code(unknown), false)
        .unwrap();
    assert_eq!(guest.until_out().await, ErrorCode::PlayCodeUnknown);

    // The guest is refused, and then leaves while asking.
    guest
        .quadrant
        .join_world(JoinBy::Code(code.clone()), false)
        .unwrap();
    until("the question", || {
        matches!(guest.joined(), JoinStep::Asking).then_some(())
    })
    .await;
    host.notify("play_join_request", party.about_guest()).await;
    until("the guest", || host.open()?.guests.first().cloned()).await;
    host.quadrant.answer_guest("g-guest", false).await.unwrap();
    guest
        .notify(
            "play_join_answer",
            json!({ "session_id": "s", "accepted": false }),
        )
        .await;
    assert_eq!(guest.until_out().await, ErrorCode::PlayRefused);
    party.api.now().guests.clear();
    guest
        .quadrant
        .join_world(JoinBy::Code(code), false)
        .unwrap();
    until("the question", || {
        matches!(guest.joined(), JoinStep::Asking).then_some(())
    })
    .await;
    guest.quadrant.stop_playing_together().await;
    assert!(guest.quadrant.joining().is_none() && party.api.now().guests.is_empty());

    // The account can't play together any more.
    party.api.now().refuses = Some("p2p_not_available");
    host.notify("play_join_request", party.about_guest()).await;
    let ended = |why| {
        move || {
            let step = host.quadrant.hosting()?.step;
            (step == HostStep::Ended(why)).then_some(())
        }
    };
    until("the end", ended(ErrorCode::PlayUnavailable)).await;
    party.api.now().refuses = None;

    // The server ended it. The host has nobody to ask.
    let quadrant = &host.quadrant;
    quadrant
        .host_world(&party.instance, Visibility::Invited, false)
        .unwrap();
    until("the session", || match quadrant.hosting()?.step {
        HostStep::Open(_) => Some(()),
        _ => None,
    })
    .await;
    party.api.now().is_open = false;
    let refused = quadrant.new_world_code().await.unwrap_err();
    assert_eq!(ErrorCode::classify(&refused), Some(ErrorCode::NotHosting));
    host.notify("play_join_request", party.about_guest()).await;
    until("the end", ended(ErrorCode::NotHosting)).await;

    // Nobody answers where the relay should be.
    party.relay_task.abort();
    host.quadrant
        .host_world(&party.instance, Visibility::Friends, false)
        .unwrap();
    until("the end", ended(ErrorCode::RelayUnreachable)).await;
    party.until_closed().await;

    world.close();
    until("the world to close", || {
        host.worlds().is_empty().then_some(())
    })
    .await;
}

/// The server may have thrown somebody out meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn nobody_stays_in_while_the_server_says_nothing_for_long() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let party = Party::new(&fixture, &folders).await;
    let (host, guest) = (&party.host, &party.guest);
    let _world = party.open_to_friends().await;
    party.let_guest_in().await;
    let address = guest.quadrant.joined_address().await.unwrap();
    let asks = async || {
        party.requests();
        host.notify("play_join_request", party.about_guest()).await;
        party
            .until_asked("access POST /play/sessions/s/alive")
            .await;
    };

    party.api.now().refuses = Some("broken");
    asks().await;
    assert_eq!(greeting(&address).await, "welcome");
    host.quadrant
        .hears_nothing_for(Duration::from_secs(11 * 60));
    asks().await;
    let begun = Instant::now();
    while greeting(&address).await == "welcome" {
        assert!(begun.elapsed() < Duration::from_secs(30), "still in");
    }
    party.api.now().refuses = None;
    asks().await;
    let begun = Instant::now();
    while greeting(&address).await != "welcome" {
        assert!(begun.elapsed() < Duration::from_secs(60), "not back in");
    }
}

/// An invitation works once, so a try that fails must not give it back.
#[tokio::test(flavor = "multi_thread")]
async fn whoever_tries_again_keeps_their_place() {
    const JOIN: &str = "guest POST /play/joins";
    const LEAVE: &str = "guest DELETE /play/joins/g-guest";
    let fixture = Fixture::new();
    let folders = Folders::new();
    let party = Party::new(&fixture, &folders).await;
    let guest = &party.guest.quadrant;
    let _world = party.open_to_friends().await;
    party.invite_guest();
    party.requests();

    let modpacks = folders.mc_folder.join("modpacks");
    let allow = |mode| fs::set_permissions(&modpacks, fs::Permissions::from_mode(mode)).unwrap();
    fs::create_dir_all(&modpacks).unwrap();
    allow(0o000);
    let by = || JoinBy::Session("s".to_string());
    guest.join_world(by(), false).unwrap();
    assert_eq!(party.guest.until_out().await, ErrorCode::FileAccess);
    allow(0o755);
    guest.join_world(by(), false).unwrap();
    party.announce(&party.guest).await;
    party.guest.until_ready().await;
    assert_eq!(party.guests_changes(), [JOIN, JOIN]);

    // The code of the same world is another way in.
    let code = party.host.open().unwrap().code;
    guest.join_world(JoinBy::Code(code), false).unwrap();
    until("the next place", || {
        (party.api.now().guests.get("guest")?.2 == "asking").then_some(())
    })
    .await;
    assert_eq!(party.guests_changes(), [LEAVE, JOIN]);

    // Somebody who stops before the server answers has no place after it.
    guest.stop_playing_together().await;
    assert_eq!(party.guests_changes(), [LEAVE]);
    party.api.now().is_slow = true;
    guest.join_world(by(), false).unwrap();
    party.until_asked(JOIN).await;
    guest.leave_world();
    party.api.now().is_slow = false;
    party.until_asked(LEAVE).await;
    assert_eq!(party.guests_changes(), [JOIN, LEAVE]);
    assert!(party.api.now().guests.is_empty());
}

/// Playing together goes with the launcher.
#[tokio::test(flavor = "multi_thread")]
async fn a_guest_is_out_once_it_is_hidden() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let party = Party::new(&fixture, &folders).await;
    let _world = party.open_to_friends().await;
    party.invite_guest();
    let mut account = fixture.serve_account("guest", &ALL);
    let guest = Computer {
        quadrant: folders.host_from(&fixture.server.base_url(), &[]),
    };
    guest.quadrant.get_account_info().await.unwrap();
    let by = JoinBy::Session("s".to_string());
    guest.quadrant.join_world(by, false).unwrap();
    party.announce(&guest).await;
    guest.until_ready().await;
    let address = guest.quadrant.joined_address().await.unwrap();
    assert_eq!(greeting(&address).await, "welcome");
    let request = json!({ "session_id": "s", "person": person("access"), "world_name": "Home" });
    guest.notify("play_invite", request).await;
    let mut events = guest.quadrant.subscribe_events();

    account.delete();
    fixture.serve_account("guest", &["social", "p2p"]);
    party.requests();
    guest.quadrant.get_account_info().await.unwrap();
    assert_eq!(guest.until_out().await, ErrorCode::PlayUnavailable);
    party.until_asked("guest DELETE /play/joins/g-guest").await;
    assert_eq!(greeting(&address).await, "nobody");
    let no_play = |event: &HostEvent| matches!(event, HostEvent::NotificationsChanged(list) if list.is_empty());
    next_event(&mut events, no_play).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_user_made_of_it_since_is_kept() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let party = Party::new(&fixture, &folders).await;
    // The host's lists a file twice, which is installed once.
    let manifest = fixture.folders.pack_file("modConfigV2.json");
    let mut pack: Value = serde_json::from_str(&fs::read_to_string(&manifest).unwrap()).unwrap();
    let twice = pack["mods"][0].clone();
    pack["mods"].as_array_mut().unwrap().push(twice);
    fs::write(&manifest, pack.to_string()).unwrap();

    let guest = &party.guest.quadrant;
    let launcher = guest.launcher();
    let _world = party.open_to_friends().await;
    party.let_guest_in().await;
    let play = async || {
        guest.play_joined_world(demo()).await.unwrap();
        let JoinStep::Playing { instance } = party.guest.joined() else {
            panic!("{:?}", party.guest.joined());
        };
        launcher.stop(&instance, Stop::Politely).await.unwrap();
        (instance, party.guest.until_ready().await)
    };
    let here = |plan: &Plan| plan.modpack.as_ref().unwrap().here;
    let (instance, plan) = play().await;
    assert_eq!(here(&plan), PackHere::Same);
    assert_eq!(plan.instance, Some(instance.clone()));

    // A mod that is turned off is one the world may need.
    let jar = modpack_path(&folders.mc_folder, "pack 2").join("shared.jar");
    let off = jar.with_file_name(quadrant_core::on_off::off_name("shared.jar"));
    fs::rename(&jar, &off).unwrap();
    let turn = async || {
        let by = JoinBy::Session("s".to_string());
        guest.join_world(by, false).unwrap();
        party.announce(&party.guest).await;
        party.guest.until_ready().await
    };
    assert_eq!(here(&turn().await), PackHere::Changed);
    let (again, plan) = play().await;
    assert_eq!((here(&plan), again), (PackHere::Same, instance.clone()));
    assert!(jar.exists() && !off.exists());

    // The user plays something else with the instance by now.
    launcher
        .edit(&instance, |it| it.minecraft_version = "1.20.1".to_string())
        .unwrap();
    assert_eq!(turn().await.instance, None);
}

/// A firewall can keep what a game says from everybody, also on its own computer.
#[tokio::test(flavor = "multi_thread")]
async fn a_world_that_nobody_hears_of_is_found_in_the_log() {
    let fixture = Fixture::new();
    serve_version(&fixture.server);
    let world = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = world.local_addr().unwrap().port();
    let alex = Computer::new(&fixture.folders, &fixture.server.base_url());
    let says = format!("echo '[12:00:00] [Server thread/INFO]: Started serving on {port}'\ntrap");
    let game = GAME.replace("trap", &says);
    fs::write(fixture.folders.path().join("java"), game).unwrap();
    let new = NewInstance {
        name: "a".to_string(),
        minecraft_version: "1.21.1".to_string(),
        loader: None,
        options: InstanceOptions::default(),
    };
    let launcher = alex.quadrant.launcher();
    let instance = launcher.create(new).unwrap().id().to_string();
    let follow = || {
        let quadrant = alex.quadrant.clone();
        tokio::spawn(async move { quadrant.follow_worlds_on(free_port()).await })
    };

    let follows = follow();
    launcher.play(&instance, demo()).await.unwrap();
    until("the world", || (alex.worlds() == ["a"]).then_some(())).await;
    follows.abort();
    // It was open before anybody looked.
    alex.quadrant
        .inner
        .play_together
        .worlds
        .send_replace(vec![]);
    let follows = follow();
    until("the world", || (alex.worlds() == ["a"]).then_some(())).await;

    drop(world);
    until("the world to close", || {
        alex.worlds().is_empty().then_some(())
    })
    .await;
    follows.abort();

    // The log of the last run says where its world was, until the game begins
    // a new one.
    let log = launcher
        .game_folder(&instance)
        .unwrap()
        .join("logs/latest.log");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let write = |port: u16| {
        let line = format!("[12:00:00] [Server thread/INFO]: Started serving on {port}\n");
        fs::write(&log, line).unwrap();
    };
    write(4321);
    let old = std::time::SystemTime::now() - Duration::from_secs(3600);
    fs::File::options()
        .append(true)
        .open(&log)
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert_eq!(alex.quadrant.in_log(&instance, last_port).await, Some(port));
    write(4321);
    assert_eq!(alex.quadrant.in_log(&instance, last_port).await, Some(4321));
    launcher.stop(&instance, Stop::Politely).await.unwrap();
}

/// Nothing is heard, asked or shown.
#[tokio::test(flavor = "multi_thread")]
async fn without_the_privilege_there_is_nothing_of_it() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let party = Party::new(&fixture, &folders).await;
    let hidden = fixture
        .folders
        .host_from(&fixture.server.base_url(), &["launcher", "social"]);
    let follows = tokio::spawn({
        let hidden = hidden.clone();
        async move { hidden.follow_worlds_on(free_port()).await }
    });
    let _world = party.open_world().await;
    until("the world", || {
        (!party.host.worlds().is_empty()).then_some(())
    })
    .await;
    assert!(hidden.open_worlds().is_empty());
    let code = quadrant_core::links::PlayCode::parse("01ABCDEFGH").unwrap();
    let refused = [
        hidden.host_world(&party.instance, Visibility::Invited, false),
        hidden.join_world(JoinBy::Code(code), false),
        hidden.decline_world("g").await,
    ];
    for refused in refused {
        let code = ErrorCode::classify(&refused.unwrap_err());
        assert_eq!(code, Some(ErrorCode::PlayUnavailable));
    }
    assert!(party.requests().is_empty());
    follows.abort();
}
