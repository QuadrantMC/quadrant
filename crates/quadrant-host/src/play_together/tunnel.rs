//! What both sides do with mjolnir's tunnels. They connect directly, not
//! through the proxy of the settings.

use std::{future::pending, time::Duration};

use anyhow::Context as _;
use mjolnir::{
    PrivateKey, PublicKey,
    tunnel::{self, Backoff, ClientConfig, Jump, TunnelClient},
};
use quadrant_core::{
    Result,
    account::play::{Relay, Way},
    error::ErrorCode,
};
use tokio::time::{Instant, sleep, timeout};

/// One attempt to connect has its own limits for each step.
const ATTEMPT: Duration = Duration::from_secs(25);
/// The longest wait before the relay is tried again after it was lost. Each
/// update of the API ends it for some seconds, and who plays would sit in front
/// of a world that is long back.
pub(super) const LONGEST_WAIT: Duration = Duration::from_secs(15);

pub(super) fn local(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

pub(super) fn public_key(text: &str) -> Result<PublicKey> {
    text.parse().context(ErrorCode::BadResponse)
}

/// The host's way: a port of the relay leads to `port` here.
pub(super) fn to_relay(
    relay: &Relay,
    relay_port: u16,
    key: PrivateKey,
    port: u16,
) -> Result<ClientConfig> {
    let peer = public_key(&relay.public_key)?;
    let mut config = ClientConfig::new(&relay.address, key, peer);
    config.remote = vec![format!("{}:{}", local(relay_port), local(port)).parse()?];
    Ok(config)
}

/// The guest's way: through the relay to the host, whose `ports` are then ports
/// of this computer.
pub(super) fn to_host(way: &Way, key: PrivateKey, ports: &[u16]) -> Result<ClientConfig> {
    let specs = ports
        .iter()
        .map(|port| format!("127.0.0.1:0:{}", local(*port)).parse());
    let host = public_key(&way.host_key)?;
    let mut config = ClientConfig::new(local(way.relay_port), key, host);
    config.jumps = vec![Jump {
        addr: way.relay.address.parse().context(ErrorCode::BadResponse)?,
        peer: public_key(&way.relay.public_key)?,
    }];
    config.local = specs.collect::<Result<_>>()?;
    Ok(config)
}

/// Connects, trying again for as long as `patience`: who just got a key can be
/// unknown for some seconds.
pub(super) async fn connect(config: &ClientConfig, patience: Duration) -> Result<TunnelClient> {
    let given_up = Instant::now() + patience;
    let mut wait = Duration::from_millis(500);
    loop {
        let failed = match attempt(config, ATTEMPT).await {
            Ok(client) => return Ok(client),
            Err(error) => error,
        };
        if Instant::now() + wait > given_up {
            return Err(failed);
        }
        log::debug!("The tunnel isn't there yet: {failed:#}");
        sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(5));
    }
}

/// Keeps the way open, and opens it again on the same port after it was lost.
pub(super) async fn stay_open(client: TunnelClient) {
    let mut backoff = Backoff::default();
    backoff.max = LONGEST_WAIT;
    client.run_reconnecting(backoff, pending()).await;
}

async fn attempt(config: &ClientConfig, at_most: Duration) -> Result<TunnelClient> {
    let (error, code) = match timeout(at_most, TunnelClient::connect(config.clone())).await {
        Ok(Ok(client)) => return Ok(client),
        Ok(Err(error)) => {
            let code = blame(config, Some(&error));
            (error.into(), code)
        }
        Err(late) => (late.into(), blame(config, None)),
    };
    Err(anyhow::Error::context(error, code))
}

/// Which of the two can't be reached. An attempt that ran out of time has no
/// error of the tunnel's.
fn blame(config: &ClientConfig, error: Option<&tunnel::Error>) -> ErrorCode {
    let at_the_relay = config.jumps.is_empty() || error.is_some_and(|it| it.jump().is_some());
    match at_the_relay {
        true => ErrorCode::RelayUnreachable,
        false => ErrorCode::HostUnreachable,
    }
}

#[cfg(test)]
mod tests {
    use mjolnir::tunnel::{
        Authorize, Event, Events, Permits, Question, ServerConfig, TunnelServer,
    };
    use tokio::{net::TcpListener, sync::mpsc};

    use super::*;

    #[tokio::test]
    async fn only_the_relay_can_be_late_without_a_host() {
        let key = || PrivateKey::generate().public_key().to_string();
        // It never says anything.
        let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay = Relay {
            address: silent.local_addr().unwrap().to_string(),
            public_key: key(),
        };
        let code = async |config: ClientConfig| {
            let late = attempt(&config, Duration::ZERO).await.err().unwrap();
            assert!(late.is::<tokio::time::error::Elapsed>(), "{late:#}");
            ErrorCode::classify(&late)
        };
        let host = to_relay(&relay, 20_001, PrivateKey::generate(), 1).unwrap();
        assert_eq!(code(host).await, Some(ErrorCode::RelayUnreachable));
        let way = Way {
            relay,
            relay_port: 20_001,
            host_key: key(),
            direct: None,
        };
        let guest = to_host(&way, PrivateKey::generate(), &[1]).unwrap();
        assert_eq!(code(guest).await, Some(ErrorCode::HostUnreachable));
    }

    /// Lets one key in, to a port that nobody listens on.
    struct Only(PublicKey);

    impl Authorize for Only {
        async fn permits(&self, question: Question) -> Result<Option<Permits>> {
            let mut permits = Permits::default();
            permits.open = vec![local(1).parse()?];
            Ok((question.key == self.0).then_some(permits))
        }
    }

    #[tokio::test]
    async fn a_guest_is_told_whether_the_relay_or_the_host_is_missing() {
        let (relay, guest) = (PrivateKey::generate(), PrivateKey::generate());
        let config = ServerConfig::new(relay.clone(), Only(guest.public_key()));
        let server = TunnelServer::bind(local(0).parse().unwrap(), config);
        let server = server.await.unwrap();
        let address = server.local_addr().unwrap().to_string();
        let serves = tokio::spawn(server.run());

        let code = async |address: &str, key: &PrivateKey| {
            let way = Way {
                relay: Relay {
                    address: address.to_string(),
                    public_key: relay.public_key().to_string(),
                },
                relay_port: 1,
                host_key: PrivateKey::generate().public_key().to_string(),
                direct: None,
            };
            let config = to_host(&way, key.clone(), &[1]).unwrap();
            let failed = attempt(&config, ATTEMPT).await.err().unwrap();
            ErrorCode::classify(&failed)
        };
        let (at_relay, at_host) = (ErrorCode::RelayUnreachable, ErrorCode::HostUnreachable);
        assert_eq!(code(&address, &guest).await, Some(at_host));
        let unknown = PrivateKey::generate();
        assert_eq!(code(&address, &unknown).await, Some(at_relay));
        assert_eq!(code("relay.invalid:1", &guest).await, Some(at_relay));
        serves.abort();
        let _ = serves.await;
        assert_eq!(code(&address, &guest).await, Some(at_relay));
    }

    #[tokio::test]
    async fn a_relay_that_is_gone_is_tried_every_15_seconds() {
        let (relay, guest) = (PrivateKey::generate(), PrivateKey::generate());
        let config = ServerConfig::new(relay.clone(), Only(guest.public_key()));
        let server = TunnelServer::bind(local(0).parse().unwrap(), config);
        let server = server.await.unwrap();
        let address = server.local_addr().unwrap().to_string();
        let serves = tokio::spawn(server.run());

        let (says, mut said) = mpsc::unbounded_channel();
        let mut config = ClientConfig::new(address, guest, relay.public_key());
        config.local = vec![format!("127.0.0.1:0:{}", local(1)).parse().unwrap()];
        config.events = Events::new(move |event| {
            if let Event::ReconnectFailed { retry_in, .. } = event {
                let _ = says.send(retry_in);
            }
        });
        let client = TunnelClient::connect(config).await.unwrap();
        serves.abort();
        tokio::time::pause();
        let stays = tokio::spawn(stay_open(client));
        let mut longest = Duration::ZERO;
        for _ in 0..10 {
            longest = longest.max(said.recv().await.unwrap());
        }
        assert_eq!(longest, Duration::from_secs(15));
        stays.abort();
    }
}
