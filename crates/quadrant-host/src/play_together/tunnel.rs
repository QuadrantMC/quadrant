//! What both sides do with mjolnir's tunnels. They connect directly, not
//! through the proxy of the settings.

use std::time::Duration;

use anyhow::Context as _;
use mjolnir::{
    PrivateKey, PublicKey,
    tunnel::{ClientConfig, Jump, TunnelClient},
};
use quadrant_core::{
    Result,
    account::play::{Relay, Way},
    error::ErrorCode,
};
use tokio::{
    net::lookup_host,
    time::{Instant, sleep, timeout},
};

/// One attempt to connect has its own limits for each step.
const ATTEMPT: Duration = Duration::from_secs(25);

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
    Ok(ClientConfig {
        remote: vec![format!("{}:{}", local(relay_port), local(port)).parse()?],
        ..ClientConfig::new(&relay.address, key, peer)
    })
}

/// The guest's way: through the relay to the host, whose `ports` are then ports
/// of this computer.
pub(super) fn to_host(way: &Way, key: PrivateKey, ports: &[u16]) -> Result<ClientConfig> {
    let specs = ports
        .iter()
        .map(|port| format!("127.0.0.1:0:{}", local(*port)).parse());
    Ok(ClientConfig {
        jumps: vec![Jump {
            addr: way.relay.address.parse().context(ErrorCode::BadResponse)?,
            peer: public_key(&way.relay.public_key)?,
        }],
        local: specs.collect::<Result<_>>()?,
        ..ClientConfig::new(local(way.relay_port), key, public_key(&way.host_key)?)
    })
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

async fn attempt(config: &ClientConfig, at_most: Duration) -> Result<TunnelClient> {
    let attempt = async {
        let relay = match config.jumps.first() {
            Some(relay) => relay.addr.to_string(),
            None => config.addr.clone(),
        };
        let _ = lookup_host(relay)
            .await
            .context(ErrorCode::RelayUnreachable)?;
        TunnelClient::connect(config.clone())
            .await
            .map_err(|error| {
                let code = blame(config, &error);
                error.context(code)
            })
    };
    timeout(at_most, attempt).await.unwrap_or_else(|late| {
        let late = anyhow::Error::from(late);
        let code = blame(config, &late);
        Err(late.context(code))
    })
}

/// Which of the two can't be reached. mjolnir names the relay in what went wrong
/// before the host came into play.
fn blame(config: &ClientConfig, error: &anyhow::Error) -> ErrorCode {
    let at_the_relay = config.jumps.is_empty()
        || error
            .chain()
            .any(|cause| cause.to_string().starts_with("jump host "));
    match at_the_relay {
        true => ErrorCode::RelayUnreachable,
        false => ErrorCode::HostUnreachable,
    }
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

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
        };
        let guest = to_host(&way, PrivateKey::generate(), &[1]).unwrap();
        assert_eq!(code(guest).await, Some(ErrorCode::HostUnreachable));
    }
}
