//! Host and guest connected directly, if both agreed to it.
//!
//! iroh looks for the way. Both know an iroh relay server from the API, which
//! tells each how the outside sees it and carries what they say until a direct
//! way is found. mjolnir's tunnel runs on top with the keys it always has.
//!
//! **Two endpoints that are connected tell each other their IP addresses**,
//! also before mjolnir knows who it is. So [`bind`] is the only place that makes
//! one, and it is for somebody who agreed, once the API named somebody else who
//! did. Nothing that leaves the process may be made of [`Endpoint::addr`], and
//! of an error only its kind is logged.
//!
//! The host binds one and has mjolnir serve it. A guest has a [`Door`], which
//! falls back on the way through Quadrant's relay. Whoever has an endpoint ends
//! it with [`hang_up`], or the other side waits for them for 15 seconds.

use std::{convert::Infallible, future::pending, pin::pin, sync::OnceLock, time::Duration};

use anyhow::{Context as _, anyhow};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use mjolnir::tunnel::{
    Backoff, ClientConfig, Dialer, TunnelClient,
    iroh::{
        self, Endpoint, EndpointAddr, EndpointId, IrohDialer, Paths, RelayUrl, SecretKey,
        iroh::{
            NetReportConfig, RelayConfig, RelayMap, RelayMode, dns::DnsResolver, tls::CaTlsConfig,
        },
    },
};
use quadrant_core::{Result, error::ErrorCode};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, sleep, sleep_until, timeout},
};

use super::tunnel::{self, local};

/// How long somebody who wants to play waits for a direct way, counted from when
/// it began to be looked for.
const PATIENCE: Duration = Duration::from_secs(8);
/// For how long a host who can't be reached is tried while nobody waits. Their
/// Quadrant can take 20 seconds to hear of a new guest.
const SEARCH: Duration = Duration::from_secs(45);
/// How long for the relay, once the host is known to be there.
const SHORT_PATIENCE: Duration = Duration::from_secs(10);
/// Between attempts to open the door again. The relay keeps a key out that
/// connects more than 30 times a minute.
const AGAIN: Duration = Duration::from_secs(5);
/// How long the other side has to hear that it is over.
const GOODBYE: Duration = Duration::from_secs(2);

/// The iroh relay server that the API names.
#[derive(Debug, Clone)]
pub(super) struct Meeting {
    url: RelayUrl,
    port: u16,
    certificate: Vec<u8>,
}

impl Meeting {
    /// `url` is `https://host:port`, and `certificate` the server's own, DER in
    /// base64. What is wrong with that one shows when an endpoint is bound.
    pub(super) fn read(url: &str, certificate: &str) -> Result<Self> {
        let certificate = BASE64_STANDARD.decode(certificate);
        let certificate = certificate.context(ErrorCode::BadResponse)?;
        let url: RelayUrl = url.parse().context(ErrorCode::BadResponse)?;
        let port = url.port_or_known_default();
        let port = port.filter(|_| url.scheme() == "https" && url.host().is_some());
        let port = port.ok_or(ErrorCode::BadResponse)?;
        Ok(Self {
            url,
            port,
            certificate,
        })
    }
}

/// An endpoint that tells whoever connects to it this computer's addresses.
pub(super) async fn bind(key: SecretKey, at: &Meeting) -> Result<Endpoint> {
    let mut relay = RelayConfig::from(at.url.clone());
    // Else it asks another port for its address, and without an answer hardly
    // anybody is reached directly.
    if let Some(discovery) = &mut relay.quic {
        discovery.port = at.port;
    }
    let mut probes = NetReportConfig::default();
    // It would ask port 80, where the server has something else.
    probes.captive_portal_check = false;
    // Never the public ones of others.
    let names = DnsResolver::builder()
        .with_system_defaults()
        .disable_fallback()
        .build();
    let endpoint = iroh::endpoint([at.url.clone()], Paths::Direct)
        .secret_key(key)
        .relay_mode(RelayMode::Custom(RelayMap::from(relay)))
        .ca_tls_config(CaTlsConfig::custom_roots([at.certificate.clone().into()]))
        .net_report_config(probes)
        .dns_resolver(names);
    // Without what caused it, which may name an address.
    endpoint.bind().await.map_err(|error| anyhow!("{error}"))
}

/// Ends all connections of `endpoint` so that the others know.
pub(super) async fn hang_up(endpoint: &Endpoint) {
    if timeout(GOODBYE, endpoint.close()).await.is_err() {
        log::debug!("Not everybody heard that the direct way is over");
    }
}

/// What it takes to reach a host who agreed too. For each of the guest's keys
/// another one.
#[derive(Debug, Clone)]
pub(super) struct Direct {
    /// The guest's own.
    pub(super) key: SecretKey,
    pub(super) host: EndpointId,
    pub(super) meeting: Meeting,
}

/// Which way the game goes at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WayTaken {
    Direct,
    /// Through a server, be it Quadrant's relay or iroh's.
    Relay,
}

/// A port of this computer that leads into the host's world. The direct way is
/// looked for from the start, and the one through Quadrant's relay is taken once
/// somebody asks for the [`Self::address`] and there is no direct one. What was
/// taken stays, but for a direct way that breaks: then the same port leads
/// through the relay.
///
/// [`Self::close`] it. Dropped, it ends at once, and the host isn't told.
pub(super) struct Door {
    asks: mpsc::Sender<Ask>,
    open: watch::Receiver<Option<Open>>,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

/// Somebody who waits for the address.
type Ask = oneshot::Sender<Result<String>>;

enum Open {
    Directly(IrohDialer),
    ThroughRelay,
}

impl Drop for Door {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Door {
    /// `relayed` is the way through Quadrant's relay, to one port of the host.
    /// Needs a Tokio runtime.
    pub(super) fn new(relayed: ClientConfig, direct: Option<Direct>) -> Self {
        let (asks, asked) = mpsc::channel(1);
        let (opened, open) = watch::channel(None);
        let (stop, stopped) = oneshot::channel();
        Self {
            asks,
            open,
            stop: Some(stop),
            task: tokio::spawn(keep(relayed, direct, asked, opened, stopped)),
        }
    }

    /// Where the world is, once a way is chosen. Can be asked again after it
    /// failed.
    pub(super) async fn address(&self) -> Result<String> {
        let (ask, answer) = oneshot::channel();
        let asked = self.asks.send(ask).await;
        asked.map_err(|_| ErrorCode::HostUnreachable)?;
        answer.await.context(ErrorCode::HostUnreachable)?
    }

    /// `None` while the door is shut. It can change at any time.
    pub(super) fn way(&self) -> Option<WayTaken> {
        self.open.borrow().as_ref().map(|open| match open {
            Open::Directly(dialer) if is_direct(dialer) => WayTaken::Direct,
            _ => WayTaken::Relay,
        })
    }

    /// Shuts it, and waits a moment for the host to hear of it.
    pub(super) async fn close(mut self) {
        self.stop = None;
        let _ = (&mut self.task).await;
    }
}

/// Whether the tunnel's packets go to the other computer itself. That there is a
/// connection is not enough, since iroh's relay carries it too.
fn is_direct(dialer: &IrohDialer) -> bool {
    dialer.connection().is_some_and(|connection| {
        let paths = connection.paths();
        paths.iter().any(|path| path.is_selected() && path.is_ip())
    })
}

async fn keep(
    relayed: ClientConfig,
    direct: Option<Direct>,
    mut asks: mpsc::Receiver<Ask>,
    opened: watch::Sender<Option<Open>>,
    stopped: oneshot::Receiver<()>,
) {
    let endpoint = OnceLock::new();
    let hang_up = async || {
        if let Some(endpoint) = endpoint.get() {
            hang_up(endpoint).await;
        }
    };
    let ways = async {
        let (port, ask) = match direct {
            Some(direct) => go_directly(&relayed, direct, &endpoint, &mut asks, &opened).await,
            None => (0, None),
        };
        opened.send_replace(None);
        let through_relay = go_through_relay(relayed, port, ask, &mut asks, &opened);
        tokio::join!(hang_up(), through_relay).1
    };
    tokio::select! {
        biased;
        _ = stopped => {}
        never = ways => match never {},
    }
    hang_up().await;
}

/// Looks for the direct way and keeps to it while it is there. Then somebody may
/// still wait for an address, or have the one with this port. It is 0 if nobody
/// does.
async fn go_directly(
    relayed: &ClientConfig,
    direct: Direct,
    endpoint: &OnceLock<Endpoint>,
    asks: &mut mpsc::Receiver<Ask>,
    opened: &watch::Sender<Option<Open>>,
) -> (u16, Option<Ask>) {
    let latest = Instant::now() + PATIENCE;
    let mut ask = None;
    let mut found = pin!(search(relayed, direct, endpoint));
    let (client, dialer) = loop {
        tokio::select! {
            biased;
            found = &mut found => match found {
                Some(found) => break found,
                None => return (0, ask),
            },
            Some(next) = asks.recv(), if ask.is_none() => ask = Some(next),
            () = sleep_until(latest), if ask.is_some() => return (0, ask),
        }
    };
    let port = port_of(&client);
    // At once, since the host ends a connection that nobody uses.
    let mut runs = pin!(client.run());
    let first = loop {
        let is_found = async {
            while !is_direct(&dialer) {
                sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::select! {
            biased;
            _ = &mut runs => return (0, ask),
            () = is_found, if ask.is_some() => break ask.take(),
            Some(next) = asks.recv(), if ask.is_none() => ask = Some(next),
            () = sleep_until(latest), if ask.is_some() => return (0, ask),
        }
    };
    opened.send_replace(Some(Open::Directly(dialer)));
    answer(first, port);
    loop {
        tokio::select! {
            biased;
            _ = &mut runs => break,
            Some(next) = asks.recv() => answer(Some(next), port),
        }
    }
    log::info!("The direct way into the world ended");
    (port, None)
}

async fn search(
    relayed: &ClientConfig,
    direct: Direct,
    endpoint: &OnceLock<Endpoint>,
) -> Option<(TunnelClient, IrohDialer)> {
    let bound = match bind(direct.key, &direct.meeting).await {
        Ok(bound) => endpoint.get_or_init(|| bound),
        Err(error) => {
            log::warn!("Couldn't look for a direct way: {error}");
            return None;
        }
    };
    let host = EndpointAddr::new(direct.host).with_relay_url(direct.meeting.url);
    let dialer = IrohDialer::new(bound.clone(), host);
    let mut config = relayed.clone();
    config.jumps.clear();
    config.dialer = Dialer::new(dialer.clone());
    let until = Instant::now() + SEARCH;
    loop {
        match TunnelClient::connect(config.clone()).await {
            Ok(client) => return Some((client, dialer)),
            Err(error) => log::debug!("No direct way to the host yet: {:?}", error.kind()),
        }
        if Instant::now() > until {
            return None;
        }
        sleep(Duration::from_secs(2)).await;
    }
}

/// Waits until somebody asks, unless somebody has the address with this `port`
/// already.
async fn go_through_relay(
    mut config: ClientConfig,
    port: u16,
    mut ask: Option<Ask>,
    asks: &mut mpsc::Receiver<Ask>,
    opened: &watch::Sender<Option<Open>>,
) -> Infallible {
    for spec in &mut config.local {
        spec.listen.port = port;
    }
    let is_known = port != 0;
    let client = loop {
        if ask.is_none() && !is_known {
            ask = asks.recv().await;
        }
        let patience = if is_known {
            Duration::ZERO
        } else {
            SHORT_PATIENCE
        };
        match tunnel::connect(&config, patience).await {
            Ok(client) => break client,
            Err(error) => {
                log::debug!("The way through the relay isn't open: {error:#}");
                if let Some(ask) = ask.take().or_else(|| asks.try_recv().ok()) {
                    let _ = ask.send(Err(error));
                }
            }
        }
        if is_known {
            sleep(AGAIN).await;
        }
    };
    let port = port_of(&client);
    opened.send_replace(Some(Open::ThroughRelay));
    answer(ask, port);
    let answers = async {
        while let Some(next) = asks.recv().await {
            answer(Some(next), port);
        }
    };
    tokio::join!(
        client.run_reconnecting(Backoff::default(), pending()),
        answers
    );
    pending().await
}

fn port_of(client: &TunnelClient) -> u16 {
    client.local_addrs().first().map_or(0, |at| at.port())
}

fn answer(ask: Option<Ask>, port: u16) {
    if let Some(ask) = ask {
        let _ = ask.send(Ok(local(port)));
    }
}
