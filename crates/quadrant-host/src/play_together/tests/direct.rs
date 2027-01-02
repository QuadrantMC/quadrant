//! A host and a guest in two homes, each behind a router of its own, and the
//! relay between them. `scripts/play-direct-linux.sh` lays the network, starts
//! the relay, and starts this test twice, as the host and as the guest, who tell
//! the relay and each other in files what the API would. The guest goes through
//! the case.

use std::{env, path::PathBuf, process::Command, sync::OnceLock};

use mjolnir::{
    PublicKey,
    tunnel::{Event, Events, Origin, iroh::SecretKey},
};
use quadrant_core::account::play::{DirectHost, MeetingPoint, Relay, Way};

use super::*;
use crate::play_together::{
    direct::{Direct, Door, hang_up, serve},
    tunnel,
};

/// The host's port at Quadrant's relay.
const RELAY_PORT: u16 = 20_001;

fn given(name: &str) -> String {
    env::var(format!("QUADRANT_TEST_DIRECT_{name}"))
        .expect("scripts/play-direct-linux.sh runs this test")
}

fn file(name: &str) -> PathBuf {
    PathBuf::from(given("FILES")).join(name)
}

fn tell(name: &str, what: impl ToString) {
    let unfinished = file(&format!("{name}.new"));
    fs::write(&unfinished, what.to_string()).unwrap();
    fs::rename(unfinished, file(name)).unwrap();
}

async fn told(name: &str) -> String {
    let begun = Instant::now();
    loop {
        if let Ok(what) = fs::read_to_string(file(name)) {
            return what;
        }
        assert!(begun.elapsed() < Duration::from_secs(60), "no {name}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Does something to the network, as the script says.
fn outside(words: &[&str]) -> String {
    let done = Command::new(given("DO")).arg("do").args(words).output();
    let done = done.unwrap();
    assert!(done.status.success(), "{words:?}: {done:?}");
    String::from_utf8(done.stdout).unwrap()
}

/// What went by until now.
#[derive(Debug, Clone, Copy)]
struct Seen {
    /// Packets from one home to the other, also those that were dropped.
    between_homes: u64,
    /// Bytes to and from the relay, in tunnels and for iroh, which can have
    /// the game too.
    tunnels: u64,
    iroh: u64,
    /// The questions how the outside sees a home, which the relay passes on to
    /// nobody.
    asks: u64,
}

impl Seen {
    fn now() -> Self {
        let seen = outside(&["seen"]);
        let mut seen = seen.split_whitespace().map(|it| it.parse().unwrap());
        let mut next = || seen.next().unwrap();
        Self {
            between_homes: next(),
            tunnels: next(),
            iroh: next(),
            asks: next(),
        }
    }

    fn since(self, before: Self) -> Self {
        Self {
            between_homes: self.between_homes - before.between_homes,
            tunnels: self.tunnels - before.tunnels,
            iroh: self.iroh - before.iroh,
            asks: self.asks - before.asks,
        }
    }
}

/// Whether the relay may not carry the game.
fn is_only_direct() -> bool {
    given("CASE").starts_with("only")
}

/// Lets in the guest whom the file names.
struct ByFile {
    world: String,
}

impl Authorize for ByFile {
    async fn permits(&self, question: Question) -> anyhow::Result<Option<Permits>> {
        let key = fs::read_to_string(file("guest.key")).ok();
        let key = key.and_then(|key| key.parse::<PublicKey>().ok());
        let mut permits = Permits::default();
        // As `hosting` has it.
        if !is_only_direct() || matches!(question.from, Origin::Named(_)) {
            permits.open = vec![self.world.parse()?];
        }
        Ok((key == Some(question.key)).then_some(permits))
    }
}

fn at_relay() -> Relay {
    Relay {
        address: given("RELAY"),
        public_key: given("RELAY_KEY"),
    }
}

fn meeting() -> MeetingPoint {
    MeetingPoint {
        relay_url: format!("https://{}", given("RELAY")),
        relay_cert: given("CERTIFICATE"),
    }
}

/// Says everything back.
async fn world() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut player, _)) = listener.accept().await {
            tell("world.entered", "");
            tokio::spawn(async move {
                let (mut hears, mut says) = player.split();
                let _ = tokio::io::copy(&mut hears, &mut says).await;
            });
        }
    });
    port
}

/// As somebody who agreed hosts, until the file `host.ends` is there.
async fn host() {
    let world = world().await;
    let key = PrivateKey::generate();
    let may = ByFile {
        world: tunnel::local(world),
    };
    let mut config = ServerConfig::new(key.clone(), may);
    config.events = Events::new(|event| match event {
        Event::SessionUp { from, .. } => {
            let guest = fs::read_to_string(file("guest.id"));
            if guest.is_ok_and(|id| from.to_string().contains(&id)) {
                tell("met.over.iroh", "");
            }
        }
        Event::SessionEnded { .. } => tell("guest.left", ""),
        _ => {}
    });
    let server = TunnelServer::bind("127.0.0.1:0".parse().unwrap(), config);
    let server = server.await.unwrap();
    let port = server.local_addr().unwrap().port();
    let handle = server.handle();
    tokio::spawn(server.run());

    tell("host.key", key.public_key());
    let way = tunnel::to_relay(&at_relay(), RELAY_PORT, key, port).unwrap();
    let client = tunnel::connect(&way, Duration::from_secs(20)).await;
    let client = client.unwrap();
    tokio::spawn(tunnel::stay_open(client));

    let id = SecretKey::generate();
    // The API knows it before the relay asks.
    tell("host.id", id.public());
    tell("world.port", world);
    let (endpoint, at) = (OnceLock::new(), meeting());
    let ends = async {
        while !file("host.ends").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        () = serve(id, &at, handle, &endpoint) => panic!("nobody can come directly"),
        () = ends => {}
    }
    hang_up(endpoint.into_inner().unwrap()).await;
}

/// Numbered bytes to the world and back, in place of a game.
struct Game {
    came: Arc<Mutex<Came>>,
    task: JoinHandle<()>,
}

struct Came {
    bytes: u64,
    last: Instant,
    longest_wait: Duration,
}

impl Drop for Game {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Game {
    async fn start(address: &str) -> Self {
        let socket = TcpStream::connect(address).await.unwrap();
        let (mut hears, mut says) = socket.into_split();
        let came = Arc::new(Mutex::new(Came {
            bytes: 0,
            last: Instant::now(),
            longest_wait: Duration::ZERO,
        }));
        let counts = came.clone();
        let plays = async move {
            let mut number = 0_u64;
            loop {
                let block: Vec<_> = (number..number + 256).flat_map(u64::to_be_bytes).collect();
                number += 256;
                if says.write_all(&block).await.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let listens = async move {
            let mut number = 0;
            while let Ok(next) = hears.read_u64().await {
                assert_eq!(next, number, "a byte is missing or came twice");
                number += 1;
                let mut came = counts.lock().unwrap();
                came.bytes += 8;
                came.longest_wait = came.longest_wait.max(came.last.elapsed());
                came.last = Instant::now();
            }
        };
        let task = tokio::spawn(async move {
            tokio::select! {
                () = plays => {}
                () = listens => {}
            }
        });
        let game = Self { came, task };
        game.goes_on(Duration::from_secs(5)).await;
        game
    }

    fn bytes(&self) -> u64 {
        self.came.lock().unwrap().bytes
    }

    /// Waits until more comes back.
    async fn goes_on(&self, at_most: Duration) {
        let before = self.bytes();
        let more = || self.bytes() > before;
        until("the game stands still", at_most, more).await;
    }

    /// The longest time without a byte during `time`.
    async fn plays_for(&self, time: Duration) -> Duration {
        self.came.lock().unwrap().longest_wait = Duration::ZERO;
        tokio::time::sleep(time).await;
        let came = self.came.lock().unwrap();
        came.longest_wait.max(came.last.elapsed())
    }
}

async fn until(otherwise: &str, at_most: Duration, is_so: impl Fn() -> bool) -> Duration {
    let begun = Instant::now();
    while !is_so() {
        assert!(begun.elapsed() < at_most, "{otherwise} after {at_most:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    begun.elapsed()
}

/// Bytes that iroh's relay may see in ten seconds without a game. Without any, it
/// saw up to 57 KB at once after a way was lost, when each side looks at its
/// network anew. Relayed, the game is 7 MB.
const WITHOUT_GAME: u64 = 100_000;

/// Plays for ten seconds. Most of them iroh's relay hears next to nothing, which
/// can't be if it has the game: even the slowest it lets through is 2 KB a second.
async fn plays_beside_iroh(game: &Game) -> (Seen, u64) {
    // What was on its way.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (before, had) = (Seen::now(), game.bytes());
    let (mut last, mut heard, mut waited) = (before, Vec::new(), Duration::ZERO);
    for _ in 0..10 {
        waited = waited.max(game.plays_for(Duration::from_secs(1)).await);
        let now = Seen::now();
        heard.push(now.since(last).iroh);
        last = now;
    }
    let (seen, came) = (last.since(before), game.bytes() - had);
    println!("== {came} bytes back in 10 s, at most {waited:?} apart: {seen:?}, iroh {heard:?}");
    heard.sort_unstable();
    assert!(heard[5] < 1_000, "{heard:?}");
    assert!(seen.iroh < WITHOUT_GAME, "{seen:?}");
    assert!(came > 500_000, "{came}");
    (seen, came)
}

/// A game of ten seconds that only the two homes carry.
async fn is_between_homes(game: &Game) {
    let (seen, _) = plays_beside_iroh(game).await;
    assert!(seen.between_homes > 500, "{seen:?}");
    assert!(seen.tunnels < 1_000, "{seen:?}");
}

/// The same through Quadrant's relay.
async fn is_relayed(game: &Game) {
    let (seen, came) = plays_beside_iroh(game).await;
    assert!(seen.tunnels > came * 2, "{seen:?}");
}

/// Nothing but a direct way, so there can be none at all.
async fn guest_without_relay(case: &str, direct: Direct) {
    let (begun, before) = (Instant::now(), Seen::now());
    let door = Door::new(None, Some(direct));
    let address = door.address().await;
    let waited = begun.elapsed();
    println!("== {case}: {:?} after {waited:?}", door.way());
    if case == "only-symmetric" {
        let code = ErrorCode::classify(&address.unwrap_err());
        assert_eq!(code, Some(ErrorCode::PlayNoDirectWay));
        let expected = Duration::from_secs(44)..Duration::from_secs(47);
        assert!(expected.contains(&waited), "{waited:?}");
        let met = file("met.over.iroh").exists();
        println!("== they met over iroh: {met}, all in all {:?}", Seen::now());
        assert!(met);
        assert!(!file("world.entered").exists(), "somebody got to the world");
        door.close().await;
        return;
    }
    let address = address.unwrap();
    assert_eq!(door.way(), Some(WayTaken::Direct));
    assert!(waited < Duration::from_secs(15), "{waited:?}");
    let game = Game::start(&address).await;
    is_between_homes(&game).await;

    if case == "only-break" {
        outside(&["cut"]);
        tokio::time::sleep(Duration::from_secs(5)).await;
        outside(&["mend"]);
        let mended = Instant::now();
        game.goes_on(Duration::from_secs(10)).await;
        println!("== the same game goes on {:?} after it", mended.elapsed());
        is_between_homes(&game).await;
        assert!(!game.task.is_finished());
    }
    if case == "only-dies" {
        outside(&["cut"]);
        let cut = Instant::now();
        let ended = || game.task.is_finished();
        until("the game still stands", Duration::from_secs(40), ended).await;
        println!("== the game ended {:?} after the cut", cut.elapsed());
        assert_eq!(door.way(), Some(WayTaken::Lost));
        // Longer than one connection looks for a direct way.
        tokio::time::sleep(Duration::from_secs(15)).await;
        assert!(TcpStream::connect(&address).await.is_err());
        assert_eq!(door.way(), Some(WayTaken::Lost));
        outside(&["mend"]);
        let is_back = || door.way() == Some(WayTaken::Direct);
        let took = until("it isn't back", Duration::from_secs(40), is_back).await;
        println!("== direct again {took:?} after packets pass");
        assert_eq!(door.address().await.unwrap(), address);
        is_between_homes(&Game::start(&address).await).await;
    }
    let seen = Seen::now().since(before);
    println!("== all in all {seen:?}");
    assert!(seen.tunnels < 20_000, "{seen:?}");
    door.close().await;
}

/// Sockets for UDP in this home, whoever has them.
fn udp_sockets() -> usize {
    let tables = ["/proc/self/net/udp", "/proc/self/net/udp6"];
    let lines = tables.map(|table| fs::read_to_string(table).unwrap().lines().count() - 1);
    lines.iter().sum()
}

async fn guest(case: &str) {
    let key = PrivateKey::generate();
    tell("guest.key", key.public_key());
    let world: u16 = told("world.port").await.parse().unwrap();
    let way = Way {
        relay: at_relay(),
        relay_port: RELAY_PORT,
        host_key: told("host.key").await,
        direct: None,
    };
    let relayed = tunnel::to_host(&way, key, &[world]).unwrap();
    let agreed = case != "no-consent";
    let mut direct = None;
    if agreed {
        let id = SecretKey::generate();
        tell("guest.id", id.public());
        let host = DirectHost {
            endpoint_id: told("host.id").await,
            at: meeting(),
        };
        direct = Some(Direct::read(id, &host, &relayed).unwrap());
    }
    if is_only_direct() {
        return guest_without_relay(case, direct.unwrap()).await;
    }
    let begun = Instant::now();
    let door = Door::new(Some(relayed), direct);
    let address = door.address().await.unwrap();
    let waited = begun.elapsed();
    println!("== {case}: {:?} after {waited:?}", door.way());
    let game = Game::start(&address).await;

    match case {
        "symmetric" | "no-udp" | "no-consent" => {
            assert_eq!(door.way(), Some(WayTaken::Relay));
            let met = file("met.over.iroh").exists();
            println!("== they met over iroh: {met}, until then {:?}", Seen::now());
            match agreed {
                true => {
                    let there = Duration::from_secs(8)..Duration::from_secs(10);
                    assert!(there.contains(&waited), "{waited:?}");
                }
                false => assert!(waited < Duration::from_secs(3), "{waited:?}"),
            }
            // A tunnel that the relay carries for iroh isn't a direct one.
            assert_eq!(met, agreed);
            is_relayed(&game).await;
            assert_eq!(udp_sockets(), 0);
            println!("== no UDP socket is left");
            if !agreed {
                assert_eq!(Seen::now().between_homes, 0);
                println!("== nothing went between the homes");
            }
        }
        _ => {
            assert_eq!(door.way(), Some(WayTaken::Direct));
            assert!(waited < Duration::from_secs(8), "{waited:?}");
            is_between_homes(&game).await;
        }
    }

    match case {
        "dies" => {
            outside(&["cut"]);
            let cut = Instant::now();
            tokio::time::sleep(Duration::from_secs(1)).await;
            game.goes_on(Duration::from_secs(19)).await;
            println!("== the same game goes on {:?} after the cut", cut.elapsed());
            assert_eq!(door.way(), Some(WayTaken::Relay));
            game.plays_for(Duration::from_secs(3)).await;
            assert!(!game.task.is_finished());
            outside(&["mend"]);
            let is_direct = || door.way() == Some(WayTaken::Direct);
            let took = until("it isn't direct again", Duration::from_secs(90), is_direct).await;
            println!("== direct again {took:?} after packets pass");
            is_between_homes(&game).await;
        }
        "relay-gone" => {
            outside(&["kill-relay"]);
            // Longer than iroh keeps a silent connection.
            let waited = game.plays_for(Duration::from_secs(40)).await;
            println!("== without the relay, at most {waited:?} apart");
            assert!(waited < Duration::from_secs(1), "{waited:?}");
            assert_eq!(door.way(), Some(WayTaken::Direct));
        }
        "all-gone" => {
            outside(&["kill-relay"]);
            outside(&["cut"]);
            let ended = || game.task.is_finished();
            let took = until("the game still stands", Duration::from_secs(60), ended).await;
            println!("== the game ended after {took:?}");
            outside(&["start-relay"]);
            // The host tries again every 15 seconds.
            let opens = || door.way().is_some();
            let took = until("the door stays shut", Duration::from_secs(30), opens).await;
            println!("== the same port leads to the host {took:?} after the relay is back");
            assert_eq!(door.way(), Some(WayTaken::Relay));
            assert_eq!(door.address().await.unwrap(), address);
            is_relayed(&Game::start(&address).await).await;
            assert_eq!(udp_sockets(), 0);
        }
        "quit-guest" => {
            assert!(!file("guest.left").exists());
            let left = Instant::now();
            door.close().await;
            println!("== the guest was gone after {:?}", left.elapsed());
            let is_known = || file("guest.left").exists();
            until("the host doesn't know", Duration::from_secs(3), is_known).await;
            println!("== the host knew after {:?}", left.elapsed());
            assert!(left.elapsed() < Duration::from_secs(3));
            return;
        }
        "quit-host" => {
            tell("host.ends", "");
            let ended = || game.task.is_finished();
            let took = until("the guest doesn't know", Duration::from_secs(3), ended).await;
            println!("== the guest knew after {took:?}");
        }
        _ => {}
    }
    door.close().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the network that scripts/play-direct-linux.sh lays"]
async fn two_homes() {
    crate::start_logging();
    match given("ROLE").as_str() {
        "host" => host().await,
        "guest" => guest(&given("CASE")).await,
        role => panic!("{role}"),
    }
}
