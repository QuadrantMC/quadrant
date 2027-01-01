//! A host and a guest in two homes, each behind a router of its own, and the
//! relays between them. `scripts/play-direct-linux.sh` lays the network and
//! starts this test three times, as the relay, the host and the guest, who tell
//! each other what the API would in files. The guest goes through the case.

use std::{env, path::PathBuf, process::Command};

use mjolnir::{
    PublicKey,
    tunnel::{
        Backoff, Event, Events,
        iroh::{self, SecretKey},
    },
};
use quadrant_core::account::play::{MeetingPoint, Relay, Way};

use super::*;
use crate::play_together::{
    direct::{Direct, Door, Meeting, WayTaken, bind, hang_up},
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
    /// Bytes to and from Quadrant's relay, and iroh's.
    play_relay: u64,
    iroh_relay: u64,
}

impl Seen {
    fn now() -> Self {
        let seen = outside(&["seen"]);
        let mut seen = seen.split_whitespace().map(|it| it.parse().unwrap());
        let mut next = || seen.next().unwrap();
        Self {
            between_homes: next(),
            play_relay: next(),
            iroh_relay: next(),
        }
    }

    fn since(self, before: Self) -> Self {
        Self {
            between_homes: self.between_homes - before.between_homes,
            play_relay: self.play_relay - before.play_relay,
            iroh_relay: self.iroh_relay - before.iroh_relay,
        }
    }
}

/// Lets in whom the files name.
struct ByFile {
    listens: Option<&'static str>,
    opens: &'static str,
    target: String,
}

impl Authorize for ByFile {
    async fn permits(&self, question: Question) -> anyhow::Result<Option<Permits>> {
        let is = |name: &str| {
            let key = fs::read_to_string(file(name)).ok();
            key.and_then(|key| key.parse::<PublicKey>().ok()) == Some(question.key)
        };
        let mut permits = Permits::default();
        let target = vec![self.target.parse()?];
        if self.listens.is_some_and(is) {
            permits.listen = target;
        } else if is(self.opens) {
            permits.open = target;
        } else {
            return Ok(None);
        }
        Ok(Some(permits))
    }
}

async fn relay() {
    let key = PrivateKey::generate();
    let may = ByFile {
        listens: Some("host.key"),
        opens: "guest.key",
        target: tunnel::local(RELAY_PORT),
    };
    let config = ServerConfig::new(key.clone(), may);
    let server = TunnelServer::bind("0.0.0.0:7780".parse().unwrap(), config);
    let server = server.await.unwrap();
    tell("relay.key", key.public_key());
    server.run().await.unwrap();
}

async fn at_relay() -> Relay {
    Relay {
        address: given("RELAY"),
        public_key: told("relay.key").await,
    }
}

async fn meeting() -> Meeting {
    let at = MeetingPoint {
        relay_url: given("IROH"),
        relay_cert: given("CERTIFICATE"),
    };
    Meeting::read(&at).unwrap()
}

/// Says everything back.
async fn world() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut player, _)) = listener.accept().await {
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
        listens: None,
        opens: "guest.key",
        target: tunnel::local(world),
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
    let way = tunnel::to_relay(&at_relay().await, RELAY_PORT, key, port).unwrap();
    let client = tunnel::connect(&way, Duration::from_secs(20)).await;
    let client = client.unwrap();
    tokio::spawn(client.run_reconnecting(Backoff::default(), std::future::pending()));

    let id = SecretKey::generate();
    let endpoint = bind(id.clone(), &meeting().await).await.unwrap();
    tokio::spawn(iroh::serve(endpoint.clone(), handle));
    tell("host.id", id.public());
    tell("world.port", world);
    while !file("host.ends").exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    hang_up(endpoint).await;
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

/// Bytes that iroh's relay may see in ten seconds without a game: that somebody
/// is there, and from each side the question how the outside sees it, which is
/// 10 KB every 20 seconds or so. Relayed, the game is 7 MB.
const WITHOUT_GAME: u64 = 30_000;

/// A game of ten seconds that only the two homes carry.
async fn is_between_homes(game: &Game) {
    // What was on its way.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (before, had) = (Seen::now(), game.bytes());
    let waited = game.plays_for(Duration::from_secs(10)).await;
    let (seen, came) = (Seen::now().since(before), game.bytes() - had);
    println!("== {came} bytes back in 10 s, at most {waited:?} apart: {seen:?}");
    assert!(came > 500_000, "{came}");
    assert!(seen.between_homes > 500, "{seen:?}");
    assert!(seen.play_relay < 1_000, "{seen:?}");
    assert!(seen.iroh_relay < WITHOUT_GAME, "{seen:?}");
}

/// The same through Quadrant's relay.
async fn is_relayed(game: &Game) {
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (before, had) = (Seen::now(), game.bytes());
    let waited = game.plays_for(Duration::from_secs(10)).await;
    let (seen, came) = (Seen::now().since(before), game.bytes() - had);
    println!("== {came} bytes back in 10 s, at most {waited:?} apart: {seen:?}");
    assert!(came > 500_000, "{came}");
    assert!(seen.play_relay > came * 2, "{seen:?}");
    assert!(seen.iroh_relay < WITHOUT_GAME, "{seen:?}");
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
        relay: at_relay().await,
        relay_port: RELAY_PORT,
        host_key: told("host.key").await,
        direct: None,
    };
    let relayed = tunnel::to_host(&way, key, &[world]).unwrap();
    let id = SecretKey::generate();
    tell("guest.id", id.public());
    let direct = Direct {
        key: id,
        host: told("host.id").await.parse().unwrap(),
        meeting: meeting().await,
    };
    let agreed = case != "no-consent";
    let begun = Instant::now();
    let door = Door::new(relayed, agreed.then_some(direct));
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
            // A tunnel that iroh's relay carries isn't a direct one.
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
            outside(&["kill-iroh"]);
            // Longer than iroh keeps a silent connection.
            let waited = game.plays_for(Duration::from_secs(40)).await;
            println!("== without iroh's relay, at most {waited:?} apart");
            assert!(waited < Duration::from_secs(1), "{waited:?}");
            assert_eq!(door.way(), Some(WayTaken::Direct));
        }
        "all-gone" => {
            outside(&["kill-iroh"]);
            outside(&["cut"]);
            let ended = || game.task.is_finished();
            let took = until("the game still stands", Duration::from_secs(60), ended).await;
            println!("== the game ended after {took:?}");
            let opens = || std::net::TcpStream::connect(&address).is_ok();
            let took = until("the door stays shut", Duration::from_secs(10), opens).await;
            println!("== the same port leads to the host again {took:?} later");
            assert_eq!(door.way(), Some(WayTaken::Relay));
            assert_eq!(door.address().await.unwrap(), address);
            is_relayed(&Game::start(&address).await).await;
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
        "relay" => relay().await,
        "host" => host().await,
        "guest" => guest(&given("CASE")).await,
        role => panic!("{role}"),
    }
}
