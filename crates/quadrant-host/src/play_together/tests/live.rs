//! The same with nothing made up but the games: the real API and relay, and a
//! server of Minecraft for the host's world. `scripts/play-together-linux.sh`
//! starts all of it and then this test.

use std::{env, path::Path, process::Command};

use quadrant_core::{
    account::{
        notice::{Body, FriendNotice, Notice, PlayNotice},
        play::Guest,
        social::Asked,
    },
    launcher::lan,
};

use super::*;
use crate::sign_in::AnswerPages;

fn given(name: &str) -> String {
    env::var(format!("QUADRANT_TEST_PLAY_{name}"))
        .expect("scripts/play-together-linux.sh runs this test")
}

/// Does something outside of the Quadrants, as the script says.
fn outside(words: &[&str]) {
    let done = Command::new(given("DO")).arg("do").args(words).status();
    assert!(done.unwrap().success(), "{words:?}");
}

fn step(what: &str) {
    println!("== {} {what}", chrono::Local::now().format("%H:%M:%S%.3f"));
}

/// Somebody's computer, on which they sign in as in the app.
struct Player {
    name: &'static str,
    quadrant: QuadrantHost,
    folders: Folders,
    events: tokio::sync::broadcast::Receiver<HostEvent>,
    follows: JoinHandle<()>,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.follows.abort();
    }
}

impl Player {
    async fn new(name: &'static str, folders: Folders, games: &str, java: &str) -> Self {
        let script = folders.path().join("java");
        fs::write(&script, java).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let path = script.to_str().unwrap().to_string();
        folders.set(&LAUNCHER_JAVA, JavaChoice::Path { path });
        // Only what the account has is shown.
        let quadrant = folders.host_from(games, &[]);
        assert!(!quadrant.shows_social() && !quadrant.shows_play_together());

        let pages = AnswerPages {
            signed_in: String::new(),
            denied: String::new(),
            foreign: String::new(),
        };
        let open = |address: &url::Url| {
            let address = address.to_string();
            std::thread::spawn(move || outside(&["consent", name, &address]));
        };
        let signed_in = quadrant.sign_in(open, std::future::pending(), pages);
        signed_in.await.unwrap();
        assert!(quadrant.shows_social() && quadrant.shows_play_together());
        let events = quadrant.subscribe_events();
        quadrant.start_background_workers().await.unwrap();
        let follows = tokio::spawn({
            let quadrant = quadrant.clone();
            async move { quadrant.follow_worlds().await }
        });
        Self {
            name,
            quadrant,
            folders,
            events,
            follows,
        }
    }

    /// The next notification that `is_it`.
    async fn told<T>(&mut self, what: &str, is_it: impl Fn(Body) -> Option<T>) -> T {
        let begun = Instant::now();
        loop {
            let next = next_event(&mut self.events, |event| {
                matches!(event, HostEvent::NotificationsChanged(_))
            });
            let HostEvent::NotificationsChanged(list) = next.await else {
                unreachable!();
            };
            let mut bodies = list.iter().map(|it| Notice::from(it).body);
            if let Some(told) = bodies.find_map(&is_it) {
                println!("   {} hears of {what}, {:?}", self.name, begun.elapsed());
                return told;
            }
        }
    }

    /// Nothing that came before counts.
    fn forget_events(&mut self) {
        self.events = self.quadrant.subscribe_events();
    }

    fn hosting(&self) -> HostStep {
        self.quadrant.hosting().unwrap().step
    }

    fn open(&self) -> Option<OpenSession> {
        match self.hosting() {
            HostStep::Open(session) => Some(session),
            HostStep::Opening => None,
            HostStep::Ended(why) => panic!("{why}"),
        }
    }

    async fn open_world(&self, instance: &str) -> OpenWorld {
        let launcher = self.quadrant.launcher();
        launcher.play(instance, demo()).await.unwrap();
        until("the world", || self.quadrant.open_worlds().pop()).await
    }

    async fn open_to(&self, instance: &str, visibility: Visibility, agrees: bool) -> OpenSession {
        self.quadrant
            .host_world(instance, visibility, agrees)
            .unwrap();
        until("the session", || self.open()).await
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
        let begun = Instant::now();
        let why = until("the end of joining", || match self.joined() {
            JoinStep::Ended(why) => Some(why),
            _ => None,
        });
        let why = why.await;
        println!("   {} is out: {why:?}, {:?}", self.name, begun.elapsed());
        why
    }

    async fn until_not_hosting(&self) -> ErrorCode {
        until("the end of hosting", || match self.hosting() {
            HostStep::Ended(why) => Some(why),
            _ => None,
        })
        .await
    }

    /// Starts the game and gives the instance with the address it goes to.
    async fn play(&self) -> (String, String) {
        self.quadrant.play_joined_world(demo()).await.unwrap();
        let JoinStep::Playing { instance } = self.joined() else {
            panic!("{:?}", self.joined());
        };
        let address = until("the game", || went_to(&self.quadrant, &instance)).await;
        (instance, address)
    }

    /// As the user answers, for the next world. Nobody was asked before.
    fn connects_directly(&self, answer: bool) {
        let change = |values: &mut _| PLAY_DIRECTLY.write(values, answer);
        self.quadrant.change_settings(change).unwrap();
    }

    fn way(&self) -> Option<WayTaken> {
        self.quadrant.joining().unwrap().way
    }

    async fn until_relayed(&self, is: bool) {
        let begun = Instant::now();
        until("the relay's part to change", || {
            (self.open()?.relayed == is).then_some(())
        })
        .await;
        println!("   the relay carries games: {is}, {:?}", begun.elapsed());
    }

    /// `None` for somebody who never answered.
    fn setting(&self) -> Option<Value> {
        let values = self.quadrant.config_values().unwrap();
        values.get(PLAY_DIRECTLY.key).cloned()
    }

    async fn stop(&self, instance: &str) {
        let launcher = self.quadrant.launcher();
        launcher.stop(instance, Stop::Politely).await.unwrap();
    }
}

fn play_notice(body: Body) -> Option<PlayNotice> {
    match body {
        Body::Play { about, .. } => Some(about),
        _ => None,
    }
}

fn invitation(body: Body) -> Option<String> {
    match play_notice(body)? {
        PlayNotice::Invite { session_id, .. } => Some(session_id),
        _ => None,
    }
}

fn number(mut value: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let low = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            bytes.push(low);
            return bytes;
        }
        bytes.push(low | 0x80);
    }
}

async fn read_number(from: &mut TcpStream) -> std::io::Result<u32> {
    let mut value = 0;
    for shift in (0..35).step_by(7) {
        let byte = from.read_u8().await?;
        value |= u32::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            break;
        }
    }
    Ok(value)
}

/// What Minecraft's server behind `address` says of itself when a server list
/// asks, with the connection, which it keeps open for a while.
async fn status(address: &str) -> std::io::Result<(Value, TcpStream)> {
    let asked = async {
        let mut server = TcpStream::connect(address).await?;
        let (host, port) = address.rsplit_once(':').unwrap();
        let packet = |body: Vec<u8>| [number(body.len() as u32), body].concat();
        let hello = [
            number(0),
            number(767),
            number(host.len() as u32),
            host.as_bytes().to_vec(),
            port.parse::<u16>().unwrap().to_be_bytes().to_vec(),
            number(1),
        ];
        let words = [packet(hello.concat()), packet(number(0))].concat();
        server.write_all(&words).await?;
        let _length = read_number(&mut server).await?;
        let _packet = read_number(&mut server).await?;
        let mut json = vec![0; read_number(&mut server).await? as usize];
        server.read_exact(&mut json).await?;
        Ok((serde_json::from_slice(&json)?, server))
    };
    let late = |_| std::io::Error::from(std::io::ErrorKind::TimedOut);
    tokio::time::timeout(Duration::from_secs(5), asked)
        .await
        .map_err(late)?
}

async fn assert_is_the_world(address: &str) -> TcpStream {
    let (said, connection) = status(address).await.unwrap();
    assert_eq!(said["version"]["name"], "1.21.1", "{said}");
    assert!(
        said["description"]
            .to_string()
            .contains("The world of Alex"),
        "{said}"
    );
    connection
}

/// Asks every second until the answer is whether the world `is_there`.
async fn until_world(address: &str, is_there: bool) {
    let begun = Instant::now();
    while status(address).await.is_ok() != is_there {
        assert!(begun.elapsed() < Duration::from_secs(90), "{is_there}");
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    println!("   the world is there: {is_there}, {:?}", begun.elapsed());
}

/// Says that the world is open as the game does, for as long as it is. No
/// router and no other computer gets it.
async fn announce(port: u16) {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    socket.set_multicast_ttl_v4(0).unwrap();
    let words = format!("[MOTD]Alex - Home[/MOTD][AD]{port}[/AD]");
    loop {
        if TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .is_ok()
        {
            let _ = socket.send_to(words.as_bytes(), ("224.0.2.60", lan::PORT));
        }
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
}

/// Alex's game is the server itself.
fn game_with_a_world(port: u16) -> String {
    let server = format!("{}/server", env::var("QUADRANT_TEST_PLAY").unwrap());
    assert!(Path::new(&server).exists());
    format!(
        r#"#!/bin/sh
case "$*" in *-XshowSettings*) echo ' java.version = 21.0.5' >&2; exit 0;; esac
cd '{server}' && echo $$ >pid && rm -f logs/latest.log
(until grep -qs 'Done (' logs/latest.log; do sleep 0.2; done
echo "[12:00:00] [Server thread/INFO]: Started serving on {port}") &
exec '{}' -Xmx1G -jar server.jar nogui
"#,
        given("JAVA")
    )
}

/// Alex hosts, Sam is a friend, and Kim is a stranger with the code.
struct Everybody {
    alex: Player,
    sam: Player,
    kim: Player,
    /// Of Alex and Sam.
    friend: String,
    /// Alex's.
    instance: String,
    port: u16,
    announces: JoinHandle<()>,
}

async fn everybody(fixture: &Fixture) -> Everybody {
    unsafe { env::set_var("QUADRANT_API_BASE_URL", given("API")) };
    serve_version(&fixture.server);
    let games = fixture.server.base_url();
    let port: u16 = given("WORLD").parse().unwrap();
    let announces = tokio::spawn(announce(port));

    step("everybody signs in");
    let folders = Folders::new();
    write_hosts_pack(&fixture.server, &folders);
    let mut alex = Player::new("alex", folders, &games, &game_with_a_world(port)).await;
    let mut sam = Player::new("sam", Folders::new(), &games, GAME).await;
    let kim = Player::new("kim", Folders::new(), &games, GAME).await;

    step("Alex and Sam become friends");
    let asked = alex.quadrant.add_friend("sam").await.unwrap();
    assert_eq!(asked, Asked::Requested);
    let request = sam.told("the request", |body| match body {
        Body::Friend {
            about: FriendNotice::Request { friend_id, from },
            ..
        } => Some((friend_id, from)),
        _ => None,
    });
    let (friend, from) = request.await;
    assert_eq!(from.username, "alex");
    sam.quadrant.accept_friend(&friend).await.unwrap();
    let accepted = alex.told("the friendship", |body| match body {
        Body::Friend {
            about: FriendNotice::Accepted { friend_id, .. },
            ..
        } => Some(friend_id),
        _ => None,
    });
    assert_eq!(accepted.await, friend);

    let launcher = alex.quadrant.launcher();
    let new = NewInstance {
        name: "a".to_string(),
        minecraft_version: "1.21.1".to_string(),
        loader: None,
        options: InstanceOptions::default(),
    };
    let made = launcher.create_with_modpack(new, PACK, false).await;
    let instance = made.unwrap().id().to_string();
    Everybody {
        alex,
        sam,
        kim,
        friend,
        instance,
        port,
        announces,
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "scripts/play-together-linux.sh runs it with what it needs"]
async fn friends_play_together() {
    let fixture = Fixture::new();
    let Everybody {
        mut alex,
        mut sam,
        kim,
        friend,
        instance,
        port,
        announces,
    } = everybody(&fixture).await;

    step("Alex opens a world and invites Sam");
    let world = alex.open_world(&instance).await;
    assert_eq!(world.port, port);
    assert!(alex.quadrant.look_at_play(None).await.unwrap());
    let first = alex.open_to(&instance, Visibility::Invited, false).await;
    let seen = sam.quadrant.friends().await.unwrap();
    assert_eq!(seen.friends[0].playing, None);
    alex.quadrant.invite_to_world(&friend).await.unwrap();
    let session = sam.told("the invitation", invitation).await;
    let seen = sam.quadrant.friends().await.unwrap();
    let playing = seen.friends[0].playing.clone().unwrap();
    assert_eq!(playing.session_id, session);
    assert_eq!((playing.world_name, playing.mod_count), (world.name, 1));

    step("Sam accepts, gets the modpack and starts into the world");
    // Alex was never asked, so that isn't enough.
    sam.connects_directly(true);
    let by = JoinBy::Session(session.clone());
    sam.quadrant.join_world(by.clone(), false).unwrap();
    let plan = sam.until_ready().await;
    let pack = plan.modpack.unwrap();
    assert_eq!(pack.here, PackHere::Missing);
    assert_eq!(plan.only_on_host, ["own.jar"]);
    let (sams_game, address) = sam.play().await;
    let jar = modpack_path(&sam.folders.mc_folder, &pack.contents.name).join("shared.jar");
    assert_eq!(fs::read(jar).unwrap(), b"jar of shared");
    assert_ne!(address, format!("127.0.0.1:{port}"));
    assert_is_the_world(&address).await;
    assert_eq!(sam.way(), Some(WayTaken::Relay));

    step("Kim asks with the code and is refused");
    let code = first.code.clone();
    kim.quadrant
        .join_world(JoinBy::Code(code.clone()), false)
        .unwrap();
    let who = alex.told("the question", |body| match play_notice(body)? {
        PlayNotice::Request { guest_id, from, .. } => Some((guest_id, from)),
        _ => None,
    });
    let (kims, from) = who.await;
    assert_eq!(from.username, "kim");
    let asks = |it: &Guest| it.id == kims && it.state == GuestState::Asking;
    until("Kim in the list", || {
        alex.open()?.guests.iter().find(|it| asks(it)).cloned()
    })
    .await;
    assert!(matches!(kim.joined(), JoinStep::Asking));
    alex.quadrant.answer_guest(&kims, false).await.unwrap();
    assert_eq!(kim.until_out().await, ErrorCode::PlayRefused);
    kim.quadrant
        .join_world(JoinBy::Code(code.clone()), false)
        .unwrap();
    assert_eq!(kim.until_out().await, ErrorCode::PlayRefused);
    assert_is_the_world(&address).await;

    let in_api = !given("RELAY_IN_API").is_empty();
    let relay = if in_api { "api" } else { "relay" };
    step("the relay restarts");
    outside(&["down", relay]);
    until("the way to be lost", || {
        (!alex.open()?.is_connected).then_some(())
    })
    .await;
    assert!(status(&address).await.is_err());
    outside(&["up", relay]);
    until("the way to be back", || {
        alex.open()?.is_connected.then_some(())
    })
    .await;
    until_world(&address, true).await;

    step("the API restarts");
    outside(&["down", "api"]);
    tokio::time::sleep(Duration::from_secs(25)).await;
    // With the relay in its process the way is gone too, and has to come back by itself.
    if !in_api {
        assert_is_the_world(&address).await;
    }
    outside(&["up", "api"]);
    if in_api {
        until_world(&address, true).await;
    } else {
        tokio::time::sleep(Duration::from_secs(25)).await;
    }
    assert_is_the_world(&address).await;
    assert!(alex.open().unwrap().is_connected);

    step("Sam is taken out while connected");
    let mut connection = assert_is_the_world(&address).await;
    let guests = alex.open().unwrap().guests;
    let sams = guests.iter().find(|it| it.person.username == "sam");
    let sams = sams.unwrap().id.clone();
    let begun = Instant::now();
    alex.quadrant.remove_guest(&sams).await.unwrap();
    let mut rest = [0];
    let cut = tokio::time::timeout(Duration::from_secs(5), connection.read(&mut rest));
    assert!(matches!(cut.await, Ok(Ok(0) | Err(_))), "still connected");
    println!("   the connection is gone, {:?}", begun.elapsed());
    assert!(status(&address).await.is_err());
    assert_eq!(sam.until_out().await, ErrorCode::PlayRefused);
    sam.stop(&sams_game).await;
    sam.quadrant.join_world(by.clone(), false).unwrap();
    assert_eq!(sam.until_out().await, ErrorCode::PlayRefused);

    step("Sam may come back after all");
    sam.forget_events();
    alex.quadrant.answer_guest(&sams, true).await.unwrap();
    assert_eq!(sam.told("the invitation", invitation).await, session);
    sam.quadrant.join_world(by.clone(), false).unwrap();
    let plan = sam.until_ready().await;
    assert_eq!(plan.modpack.unwrap().here, PackHere::Same);
    assert_eq!(plan.instance.as_ref(), Some(&sams_game));
    let (_, address) = sam.play().await;
    assert_is_the_world(&address).await;

    step("Alex quits the game");
    alex.stop(&instance).await;
    assert_eq!(alex.until_not_hosting().await, ErrorCode::WorldNotOpen);
    assert_eq!(sam.until_out().await, ErrorCode::PlayOver);
    assert!(status(&address).await.is_err());
    sam.stop(&sams_game).await;
    kim.quadrant.join_world(JoinBy::Code(code), false).unwrap();
    assert_eq!(kim.until_out().await, ErrorCode::PlayCodeUnknown);
    let seen = sam.quadrant.friends().await.unwrap();
    assert_eq!(seen.friends[0].playing, None);

    step("both agreed, so Sam comes directly to a world for all friends");
    alex.connects_directly(true);
    alex.open_world(&instance).await;
    alex.open_to(&instance, Visibility::Friends, false).await;
    let come_in = async || {
        let seen = sam.quadrant.friends().await.unwrap();
        let playing = seen.friends[0].playing.clone().unwrap();
        let by = JoinBy::Session(playing.session_id);
        sam.quadrant.join_world(by, false).unwrap();
        let asking = until("Sam in the list", || {
            let guests = alex.open()?.guests;
            guests
                .into_iter()
                .find(|it| it.person.username == "sam" && it.state == GuestState::Asking)
        });
        let guest = asking.await.id;
        alex.quadrant.answer_guest(&guest, true).await.unwrap();
        sam.until_ready().await;
        sam.play().await
    };
    let come_in_directly = async || {
        let (_, address) = come_in().await;
        let connection = assert_is_the_world(&address).await;
        assert_eq!(sam.way(), Some(WayTaken::Direct));
        (address, connection)
    };
    let (address, mut connection) = come_in_directly().await;

    step("the relay restarts, and a direct game goes on");
    outside(&["down", relay]);
    until("the way to be lost", || {
        (!alex.open()?.is_connected).then_some(())
    })
    .await;
    let silent = tokio::time::timeout(Duration::from_secs(5), connection.read(&mut rest));
    assert!(silent.await.is_err(), "the game ended");
    assert_is_the_world(&address).await;
    outside(&["up", relay]);
    until("the way to be back", || {
        alex.open()?.is_connected.then_some(())
    })
    .await;
    assert_is_the_world(&address).await;
    assert_eq!(sam.way(), Some(WayTaken::Direct));

    step("Sam is taken out of a direct game");
    let mut connection = assert_is_the_world(&address).await;
    let guests = alex.open().unwrap().guests;
    let sams = guests.iter().find(|it| it.person.username == "sam");
    let begun = Instant::now();
    let removed = alex.quadrant.remove_guest(&sams.unwrap().id);
    removed.await.unwrap();
    let cut = tokio::time::timeout(Duration::from_secs(5), connection.read(&mut rest));
    assert!(matches!(cut.await, Ok(Ok(0) | Err(_))), "still connected");
    println!("   the connection is gone, {:?}", begun.elapsed());
    assert!(status(&address).await.is_err());
    assert_eq!(sam.until_out().await, ErrorCode::PlayRefused);
    sam.stop(&sams_game).await;

    step("Sam comes to the next world directly and loses the privilege");
    alex.quadrant.stop_playing_together().await;
    alex.open_to(&instance, Visibility::Friends, false).await;
    let (address, _connection) = come_in_directly().await;
    outside(&["take", "sam", "p2p"]);
    until_world(&address, false).await;
    assert_eq!(sam.until_out().await, ErrorCode::PlayUnavailable);
    until("playing together to be hidden", || {
        (!sam.quadrant.shows_play_together()).then_some(())
    })
    .await;
    assert!(sam.quadrant.shows_social());
    assert!(sam.quadrant.join_world(by.clone(), false).is_err());
    sam.stop(&sams_game).await;

    step("Sam has it again and changed their mind, and Alex loses it");
    sam.connects_directly(false);
    outside(&["give", "sam", "p2p"]);
    sam.quadrant.get_account_info().await.unwrap();
    assert!(sam.quadrant.shows_play_together());
    let (_, address) = come_in().await;
    assert_is_the_world(&address).await;
    assert_eq!(sam.way(), Some(WayTaken::Relay));
    outside(&["take", "alex", "social"]);
    assert_eq!(alex.until_not_hosting().await, ErrorCode::SocialUnavailable);
    until_world(&address, false).await;
    assert_eq!(sam.until_out().await, ErrorCode::PlayOver);
    until("everything to be hidden", || {
        let quadrant = &alex.quadrant;
        (!quadrant.shows_social() && !quadrant.shows_play_together()).then_some(())
    })
    .await;
    sam.stop(&sams_game).await;
    alex.stop(&instance).await;
    announces.abort();
}

/// The relay may not carry Alex's games at first, as for most hosts.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "scripts/play-together-linux.sh runs it with what it needs"]
async fn friends_play_without_the_relay() {
    let fixture = Fixture::new();
    let Everybody {
        alex,
        mut sam,
        kim,
        friend,
        instance,
        announces,
        ..
    } = everybody(&fixture).await;

    step("Alex opens a world only after they agreed");
    alex.open_world(&instance).await;
    assert!(!alex.quadrant.look_at_play(None).await.unwrap());
    let host = |agrees| {
        let host = &alex.quadrant;
        host.host_world(&instance, Visibility::Invited, agrees)
            .unwrap();
    };
    host(false);
    assert_eq!(alex.until_not_hosting().await, ErrorCode::PlayDirectOnly);
    let first = alex.open_to(&instance, Visibility::Invited, true).await;
    assert!(!first.relayed);

    step("Sam and Kim are asked too");
    alex.quadrant.invite_to_world(&friend).await.unwrap();
    let session = sam.told("the invitation", invitation).await;
    let by = JoinBy::Session(session);
    let code = JoinBy::Code(first.code);
    for (player, by) in [(&sam, &by), (&kim, &code)] {
        assert!(!player.quadrant.look_at_play(Some(by)).await.unwrap());
        player.quadrant.join_world(by.clone(), false).unwrap();
        assert_eq!(player.until_out().await, ErrorCode::PlayDirectOnly);
    }
    // Nobody hears of somebody who only looked.
    let guests = alex.open().unwrap().guests;
    let names: Vec<_> = guests.iter().map(|it| &*it.person.username).collect();
    assert_eq!(names, ["sam"]);

    step("Sam agrees, gets the modpack and comes directly");
    sam.quadrant.join_world(by.clone(), true).unwrap();
    let plan = sam.until_ready().await;
    assert_eq!(plan.modpack.unwrap().here, PackHere::Missing);
    let (sams_game, address) = sam.play().await;
    assert_is_the_world(&address).await;
    assert_eq!(sam.way(), Some(WayTaken::Direct));
    assert_eq!((alex.setting(), sam.setting()), (None, None));

    step("Alex gets the relay and loses it, and the direct game goes on");
    for relayed in [true, false] {
        // A server ends one that says nothing for 30 seconds.
        let mut connection = assert_is_the_world(&address).await;
        outside(&[if relayed { "give" } else { "take" }, "alex", "relay"]);
        alex.until_relayed(relayed).await;
        let mut rest = [0];
        let silent = tokio::time::timeout(Duration::from_secs(3), connection.read(&mut rest));
        assert!(silent.await.is_err(), "the game ended");
        assert_is_the_world(&address).await;
    }
    assert_eq!(sam.way(), Some(WayTaken::Direct));
    sam.stop(&sams_game).await;
    sam.quadrant.leave_world();

    step("Alex has the relay, and Sam comes through it until Alex loses it");
    outside(&["give", "alex", "relay"]);
    alex.until_relayed(true).await;
    // Whoever leaves needs another invitation.
    sam.forget_events();
    alex.quadrant.invite_to_world(&friend).await.unwrap();
    sam.told("the invitation", invitation).await;
    assert!(sam.quadrant.look_at_play(Some(&by)).await.unwrap());
    sam.quadrant.join_world(by.clone(), false).unwrap();
    sam.until_ready().await;
    let (sams_game, address) = sam.play().await;
    assert_is_the_world(&address).await;
    assert_eq!(sam.way(), Some(WayTaken::Relay));
    outside(&["take", "alex", "relay"]);
    assert_eq!(sam.until_out().await, ErrorCode::PlayDirectOnly);
    until_world(&address, false).await;
    // Alex agreed for this world, so it stays open.
    alex.until_relayed(false).await;
    sam.stop(&sams_game).await;

    step("Alex opens the next one without agreeing and loses the relay");
    alex.quadrant.stop_playing_together().await;
    outside(&["give", "alex", "relay"]);
    assert!(alex.quadrant.look_at_play(None).await.unwrap());
    let next = alex.open_to(&instance, Visibility::Invited, false).await;
    assert!(next.relayed);
    outside(&["take", "alex", "relay"]);
    // The API only says that it is over. Opening it again tells why.
    assert_eq!(alex.until_not_hosting().await, ErrorCode::NotHosting);
    host(false);
    until("the refusal", || {
        let refused = HostStep::Ended(ErrorCode::PlayDirectOnly);
        (alex.hosting() == refused).then_some(())
    })
    .await;
    assert_eq!((alex.setting(), sam.setting()), (None, None));
    alex.stop(&instance).await;
    announces.abort();
}
