//! Worlds whose game the relay may not carry. Nobody here helps two to find each
//! other, so there is no direct way: `tests/direct.rs` has those.

use quadrant_core::account::play::{Relay, Way};
use tokio::time::timeout;

use super::*;
use crate::play_together::tunnel;

impl Computer {
    async fn until_not_hosting(&self) -> ErrorCode {
        until("the end of hosting", || {
            match self.quadrant.hosting()?.step {
                HostStep::Ended(why) => Some(why),
                _ => None,
            }
        })
        .await
    }

    /// `None` for somebody who never answered.
    fn setting(&self) -> Option<Value> {
        let values = self.quadrant.config_values().unwrap();
        values.get(PLAY_DIRECTLY.key).cloned()
    }

    fn way(&self) -> Option<WayTaken> {
        self.quadrant.joining().unwrap().way
    }
}

impl Party {
    /// The server says something else from now on, and both hear of it.
    async fn relay_is(&self, relayed: bool) {
        self.api.now().relayed = Some(relayed);
        self.host
            .notify("play_join_request", self.about_guest())
            .await;
        self.guest.notify("play_join_answer", accepted()).await;
    }

    async fn with_world(fixture: &Fixture, folders: &Folders) -> (Self, World) {
        let party = Self::new(fixture, folders).await;
        let world = party.open_world().await;
        until("the world", || {
            (!party.host.worlds().is_empty()).then_some(())
        })
        .await;
        (party, world)
    }

    fn host(&self, agrees: bool) {
        let host = &self.host.quadrant;
        host.host_world(&self.instance, Visibility::Invited, agrees)
            .unwrap();
    }

    fn join(&self, agrees: bool) {
        let by = JoinBy::Session("s".to_string());
        self.guest.quadrant.join_world(by, agrees).unwrap();
    }
}

fn accepted() -> Value {
    json!({ "session_id": "s", "accepted": true })
}

async fn ends(player: &mut TcpStream) -> bool {
    let end = timeout(Duration::from_secs(5), player.read(&mut [0])).await;
    matches!(end, Ok(Ok(0) | Err(_)))
}

/// Nobody listens there, soon.
async fn is_shut(address: &str) {
    let begun = Instant::now();
    while TcpStream::connect(address).await.is_ok() {
        assert!(
            begun.elapsed() < Duration::from_secs(2),
            "{address} is open"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn enters(address: &str) -> TcpStream {
    let mut player = TcpStream::connect(address).await.unwrap();
    player.read_exact(&mut [0; 7]).await.unwrap();
    player
}

#[tokio::test(flavor = "multi_thread")]
async fn without_an_agreement_nothing_is_opened_or_joined() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let (party, _world) = Party::with_world(&fixture, &folders).await;
    let (host, guest) = (&party.host, &party.guest);
    let url = party.meets_nowhere(CERTIFICATE);
    // An API from before has a relay for everybody.
    assert!(host.quadrant.look_at_play(None).await.unwrap());
    party.api.now().relayed = Some(false);
    assert!(!host.quadrant.look_at_play(None).await.unwrap());

    party.host(false);
    assert_eq!(host.until_not_hosting().await, ErrorCode::PlayDirectOnly);
    assert!(!party.api.now().is_open);
    // Their own no stays one.
    host.connects_directly(false);
    party.host(true);
    until("the session", || host.open()).await;
    assert!(!host.open().unwrap().relayed);
    assert_eq!(host.setting(), Some(json!(false)));

    party.invite_guest();
    party.join(false);
    assert_eq!(guest.until_out().await, ErrorCode::PlayDirectOnly);
    assert_eq!(party.api.now().guests["guest"].2, "invited");
    assert_eq!(bound::at(&url).len(), 1);
    party.join(true);
    party.announce(guest).await;
    // The modpack still comes through the relay.
    guest.until_ready().await;
    assert_eq!(guest.setting(), None);

    // The game doesn't, also when nothing else is found.
    let at_relay = party.api.now().guests_at_relay;
    let begun = Instant::now();
    let none = guest.quadrant.joined_address().await.unwrap_err();
    let code = ErrorCode::classify(&none);
    assert_eq!(code, Some(ErrorCode::PlayNoDirectWay));
    let waited = begun.elapsed();
    let expected = Duration::from_secs(40)..Duration::from_secs(50);
    assert!(expected.contains(&waited), "{waited:?}");
    assert_eq!(party.api.now().guests_at_relay, at_relay);
    // They are still in and can try again.
    guest.until_ready().await;
    party.part().await;
    bound::are_free(bound::at(&url).concat()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_has_no_world_for_who_comes_through_the_relay() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let (party, world) = Party::with_world(&fixture, &folders).await;
    let host = &party.host;
    party.meets_nowhere(CERTIFICATE);
    party.api.now().relayed = Some(false);
    party.host(true);
    until("the session", || host.open()).await;

    // An app that does as it likes, with a guest's key.
    let key = PrivateKey::generate();
    let name = key.public_key().to_string();
    let guest = ("g-guest".to_string(), Some(name), "accepted".to_string());
    party.api.now().guests.insert("guest".into(), guest);
    party.relay_is(false).await;
    until("the guest", || host.open()?.guests.first().cloned()).await;
    let way = Way {
        relay: Relay {
            address: party.api.relay["address"].as_str().unwrap().to_string(),
            public_key: party.api.relay["public_key"].as_str().unwrap().to_string(),
        },
        relay_port: party.api.relay_port,
        host_key: party.api.now().host_key.clone(),
        direct: None,
    };
    let config = tunnel::to_host(&way, key, &[world.port]).unwrap();
    let client = tunnel::connect(&config, Duration::from_secs(10)).await;
    let client = client.unwrap();
    let address = client.local_addrs()[0].to_string();
    let runs = tokio::spawn(client.run());
    assert_eq!(greeting(&address).await, "nobody");

    // The same connection, when the server changes its mind, and again.
    party.relay_is(true).await;
    until("the change", || host.open()?.relayed.then_some(())).await;
    let begun = Instant::now();
    while greeting(&address).await != "welcome" {
        assert!(begun.elapsed() < Duration::from_secs(5));
    }
    let mut player = enters(&address).await;
    party.relay_is(false).await;
    assert!(ends(&mut player).await, "the game stayed on the relay");
    assert!(!host.open().unwrap().relayed);
    assert_eq!(greeting(&address).await, "nobody");
    assert!(!runs.is_finished());
    runs.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guest_leaves_the_relay_at_once() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let (party, _world) = Party::with_world(&fixture, &folders).await;
    let guest = &party.guest;
    party.meets_nowhere(CERTIFICATE);
    for agrees in [true, false] {
        party.api.now().relayed = Some(true);
        party.meet_for_once(true, agrees).await;
        let address = guest.quadrant.joined_address().await.unwrap();
        assert_eq!(guest.way(), Some(WayTaken::Relay));
        let mut player = enters(&address).await;

        // Without the host, who would end it as well.
        party.api.now().relayed = Some(false);
        guest.notify("play_join_answer", accepted()).await;
        assert!(ends(&mut player).await, "the game stayed on the relay");
        is_shut(&address).await;
        if agrees {
            until("the line", || {
                (guest.way() == Some(WayTaken::Lost)).then_some(())
            })
            .await;
            // That counts from the next time.
            party.relay_is(true).await;
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert_eq!(guest.way(), Some(WayTaken::Lost));
            assert!(TcpStream::connect(&address).await.is_err());
            guest.until_ready().await;
        } else {
            assert_eq!(guest.until_out().await, ErrorCode::PlayDirectOnly);
        }
        party.part().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_world_that_nobody_reaches_directly_isnt_kept_open() {
    let fixture = Fixture::new();
    let folders = Folders::new();
    let (party, _world) = Party::with_world(&fixture, &folders).await;
    let (host, guest) = (&party.host, &party.guest);

    // There is no endpoint, for one reason or another.
    for certificate in ["?", ""] {
        party.meets_nowhere(certificate);
        if certificate.is_empty() {
            party.api.now().direct = Value::Null;
        }
        party.api.now().relayed = Some(false);
        party.host(true);
        assert_eq!(host.until_not_hosting().await, ErrorCode::PlayNoDirectWay);
        party.until_closed().await;
        // It matters only once the relay may not help any more.
        party.api.now().relayed = Some(true);
        party.host(true);
        until("the session", || host.open()).await;
        party.relay_is(false).await;
        assert_eq!(host.until_not_hosting().await, ErrorCode::PlayNoDirectWay);
        party.until_closed().await;
    }

    // Who didn't agree loses the session, as when they lose the privilege.
    party.api.now().relayed = Some(true);
    party.host(false);
    until("the session", || host.open()).await;
    party.relay_is(false).await;
    assert_eq!(host.until_not_hosting().await, ErrorCode::NotHosting);

    // The guest is let in, and hears nothing of the host's endpoint.
    party.meets_nowhere(CERTIFICATE);
    party.host(true);
    until("the session", || host.open()).await;
    party.api.now().direct = Value::Null;
    party.invite_guest();
    party.join(true);
    assert_eq!(guest.until_out().await, ErrorCode::PlayNoDirectWay);
    assert_eq!(party.api.now().guests["guest"].2, "accepted");
}
