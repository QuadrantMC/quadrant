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
    ClientConfig, Dialer, ServerHandle, TunnelClient,
    iroh::{
        self, Endpoint, EndpointAddr, EndpointId, IrohDialer, Paths, RelayUrl, SecretKey,
        iroh::{
            NetReportConfig, RelayConfig, RelayMap, RelayMode, dns::DnsResolver, tls::CaTlsConfig,
        },
    },
};
use quadrant_core::{
    Result,
    account::play::{DirectHost, MeetingPoint},
    error::ErrorCode,
};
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
    /// The URL is `https://host:port`. What is wrong with the certificate shows
    /// when an endpoint is bound.
    pub(super) fn read(at: &MeetingPoint) -> Result<Self> {
        let certificate = BASE64_STANDARD.decode(&at.relay_cert);
        let certificate = certificate.context(ErrorCode::BadResponse)?;
        let url: RelayUrl = at.relay_url.parse().context(ErrorCode::BadResponse)?;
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
/// It asks the router for a port too, and iroh doesn't give that back: it can
/// stay open for up to two hours after the endpoint is closed.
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
    // Not the router of whoever runs the other tests.
    #[cfg(test)]
    let endpoint = match std::env::var_os("QUADRANT_TEST_DIRECT_ROLE") {
        Some(_) => endpoint,
        None => endpoint.portmapper_config(iroh::iroh::endpoint::PortmapperConfig::Disabled),
    };
    // Without what caused it, which may name an address.
    let endpoint = endpoint.bind().await.map_err(|error| anyhow!("{error}"))?;
    #[cfg(test)]
    bound::note(&at.url, &endpoint);
    Ok(endpoint)
}

/// Has guests who agreed reach `server` directly too, and puts what it binds into
/// `endpoint` for the caller to [`hang_up`]. Returns when nobody can come this
/// way any more, which is no reason to stop hosting.
pub(super) async fn serve(
    key: SecretKey,
    at: &MeetingPoint,
    server: ServerHandle,
    endpoint: &OnceLock<Endpoint>,
) {
    let bound = match Meeting::read(at) {
        Ok(meeting) => bind(key, &meeting).await,
        Err(error) => Err(error),
    };
    match bound {
        Ok(bound) => {
            let bound = endpoint.get_or_init(|| bound).clone();
            iroh::serve(bound, server).await;
            log::warn!("Guests can't connect directly any more");
        }
        Err(error) => log::warn!("Guests can't connect directly: {error}"),
    }
}

/// Ends all connections of `endpoint` so that the others know. It begins at once,
/// and what is returned waits a moment for it. It goes on without that too,
/// because closing an endpoint again after its `close` was dropped does nothing.
/// The sockets go with the last clone of it, so nobody may keep one.
pub(super) fn hang_up(endpoint: Endpoint) -> impl Future<Output = ()> {
    let closes = tokio::spawn(async move { endpoint.close().await });
    let closed = timeout(GOODBYE, closes);
    async {
        if closed.await.is_err() {
            log::debug!("Not everybody heard yet that the direct way is over");
        }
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

impl Direct {
    pub(super) fn read(key: SecretKey, host: &DirectHost) -> Result<Self> {
        let id = host.endpoint_id.parse();
        Ok(Self {
            key,
            host: id.context(ErrorCode::BadResponse)?,
            meeting: Meeting::read(&host.at)?,
        })
    }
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
    /// failed. Waiting for it doesn't keep the door.
    pub(super) fn address(&self) -> impl Future<Output = Result<String>> + use<> {
        let asks = self.asks.clone();
        async move {
            let (ask, answer) = oneshot::channel();
            let asked = asks.send(ask).await;
            asked.map_err(|_| ErrorCode::HostUnreachable)?;
            answer.await.context(ErrorCode::HostUnreachable)?
        }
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
    let mut stopped = pin!(stopped);
    let endpoint = OnceLock::new();
    let way = async {
        match direct {
            Some(direct) => go_directly(&relayed, direct, &endpoint, &mut asks, &opened).await,
            None => (0, None),
        }
    };
    let rest = tokio::select! {
        biased;
        _ = &mut stopped => None,
        rest = way => Some(rest),
    };
    opened.send_replace(None);
    let goodbye = endpoint.into_inner().map(hang_up);
    if let Some((port, ask)) = rest {
        tokio::select! {
            biased;
            _ = stopped => {}
            never = go_through_relay(relayed, port, ask, &mut asks, &opened) => match never {},
        }
    }
    if let Some(goodbye) = goodbye {
        goodbye.await;
    }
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
    tokio::join!(tunnel::stay_open(client), answers);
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

/// What was bound, for tests of who may not bind anything.
#[cfg(test)]
pub(super) mod bound {
    use std::{net::SocketAddr, sync::Mutex};

    use super::{Endpoint, RelayUrl};

    static BOUND: Mutex<Vec<(RelayUrl, Vec<SocketAddr>)>> = Mutex::new(Vec::new());

    pub(super) fn note(relay: &RelayUrl, endpoint: &Endpoint) {
        let sockets = endpoint.bound_sockets();
        BOUND.lock().unwrap().push((relay.clone(), sockets));
    }

    /// The sockets of each endpoint that was bound for the relay at `url`.
    #[cfg(unix)]
    pub(in crate::play_together) fn at(url: &str) -> Vec<Vec<SocketAddr>> {
        let url: RelayUrl = url.parse().unwrap();
        let bound = BOUND.lock().unwrap();
        let here = bound.iter().filter(|(relay, _)| *relay == url);
        here.map(|(_, sockets)| sockets.clone()).collect()
    }

    /// Waits until nobody has `sockets` any more.
    pub(in crate::play_together) async fn are_free(sockets: Vec<SocketAddr>) {
        let until = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        for socket in sockets {
            while let Err(error) = std::net::UdpSocket::bind(socket) {
                assert!(tokio::time::Instant::now() < until, "{socket}: {error}");
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use mjolnir::{
        PrivateKey,
        tunnel::{Authorize, Permits, Question, ServerConfig, TunnelServer},
    };
    use quadrant_core::account::play::{Relay, Way};
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::{TcpListener, TcpStream},
    };

    use super::*;

    /// Lets everybody do everything.
    struct Anybody;

    impl Authorize for Anybody {
        async fn permits(&self, _: Question) -> Result<Option<Permits>> {
            let mut permits = Permits::default();
            permits.open = vec!["*".parse()?];
            Ok(Some(permits))
        }
    }

    struct Server {
        address: String,
        key: PrivateKey,
        handle: ServerHandle,
    }

    async fn server() -> Server {
        let key = PrivateKey::generate();
        let config = ServerConfig::new(key.clone(), Anybody);
        let server = TunnelServer::bind(local(0).parse().unwrap(), config);
        let server = server.await.unwrap();
        let address = server.local_addr().unwrap().to_string();
        let handle = server.handle();
        tokio::spawn(server.run());
        Server {
            address,
            key,
            handle,
        }
    }

    /// Greets, and then waits for who came to leave.
    async fn world() -> u16 {
        let listener = TcpListener::bind(local(0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut player, _)) = listener.accept().await {
                tokio::spawn(async move {
                    player.write_all(b"welcome").await.unwrap();
                    let _ = player.read(&mut [0]).await;
                });
            }
        });
        port
    }

    /// The way through a relay to a host's world, and the host.
    async fn relayed() -> (ClientConfig, Server) {
        let (relay, host) = (server().await, server().await);
        let port = host.address.rsplit_once(':').unwrap().1;
        let way = Way {
            relay: Relay {
                address: relay.address.clone(),
                public_key: relay.key.public_key().to_string(),
            },
            relay_port: port.parse().unwrap(),
            host_key: host.key.public_key().to_string(),
            direct: None,
        };
        let ports = [world().await];
        let config = tunnel::to_host(&way, PrivateKey::generate(), &ports);
        (config.unwrap(), host)
    }

    async fn enters(address: &str) -> std::io::Result<TcpStream> {
        let mut world = TcpStream::connect(address).await?;
        let mut said = [0; 7];
        world.read_exact(&mut said).await?;
        assert_eq!(&said, b"welcome");
        Ok(world)
    }

    /// A relay's own, for the name `relay.test`.
    pub(in crate::play_together) const CERTIFICATE: &str = "\
        MIIBcTCCARigAwIBAgIUXpqW4QWCGkPgMK8xpkoxpg7DqIgwCgYIKoZIzj0EAwIwFTETMBEGA1UE\
        AwwKcmVsYXkudGVzdDAeFw0yNzAxMDExNjM5MjJaFw0zNjEyMjkxNjM5MjJaMBUxEzARBgNVBAMM\
        CnJlbGF5LnRlc3QwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAATW0EMtgnz24VZhsmAYcqGHf22o\
        FzhKZfo/Gb2v4Yz0FMBwwDCLgpcES0orZcssQkm2cplSPECS1WelIYfoSlu+o0YwRDAdBgNVHQ4E\
        FgQUVtoxDBAAvSqURAtfbirxObZhGfkwFQYDVR0RBA4wDIIKcmVsYXkudGVzdDAMBgNVHRMBAf8E\
        AjAAMAoGCCqGSM49BAMCA0cAMEQCIDok7VWdG4vYRW5SylKOUANz9Aer+WJZW3Fofn3rFFKyAiBM\
        h8Yt2OjDpYQXNUFegjQQFkEc71kUSfLKLKkycaJG/g==";

    fn at(url: &str, certificate: &str) -> MeetingPoint {
        MeetingPoint {
            relay_url: url.to_string(),
            relay_cert: certificate.to_string(),
        }
    }

    fn direct(certificate: &str) -> Direct {
        let host = DirectHost {
            endpoint_id: SecretKey::generate().public().to_string(),
            // Nobody listens there.
            at: at("https://127.0.0.1:1", certificate),
        };
        Direct::read(SecretKey::generate(), &host).unwrap()
    }

    #[test]
    fn only_a_server_with_tls_and_a_port_helps() {
        let meeting = Meeting::read(&at("https://relay.test:7780", CERTIFICATE)).unwrap();
        assert_eq!(meeting.port, 7780);
        let meeting = Meeting::read(&at("https://relay.test:443", CERTIFICATE)).unwrap();
        assert_eq!(meeting.port, 443);
        for (url, certificate) in [
            ("http://relay.test:7780", CERTIFICATE),
            ("relay.test:7780", CERTIFICATE),
            ("", CERTIFICATE),
            ("https://relay.test:7780", "not base64"),
        ] {
            let error = Meeting::read(&at(url, certificate)).unwrap_err();
            let code = ErrorCode::classify(&error);
            assert_eq!(code, Some(ErrorCode::BadResponse), "{url}");
        }
    }

    #[tokio::test]
    async fn a_certificate_that_is_none_isnt_waited_for() {
        let (relayed, _) = relayed().await;
        let begun = Instant::now();
        let door = Door::new(relayed, Some(direct("bm90IGEgY2VydGlmaWNhdGU=")));
        enters(&door.address().await.unwrap()).await.unwrap();
        assert!(begun.elapsed() < PATIENCE / 2, "{:?}", begun.elapsed());
        assert_eq!(door.way(), Some(WayTaken::Relay));
        door.close().await;
    }

    #[tokio::test]
    async fn a_direct_way_that_leads_nowhere_is_given_up() {
        let (relayed, _) = relayed().await;
        let door = Door::new(relayed, Some(direct(CERTIFICATE)));
        assert_eq!(door.way(), None);
        let begun = Instant::now();
        enters(&door.address().await.unwrap()).await.unwrap();
        let waited = begun.elapsed();
        // The search began a moment before.
        let least = PATIENCE - Duration::from_secs(1);
        assert!((least..PATIENCE * 2).contains(&waited), "{waited:?}");
        assert_eq!(door.way(), Some(WayTaken::Relay));
        door.close().await;
    }

    #[tokio::test]
    async fn an_endpoint_that_hung_up_leaves_no_socket() {
        let to = direct(CERTIFICATE);
        let endpoint = bind(to.key, &to.meeting).await.unwrap();
        let sockets = endpoint.bound_sockets();
        assert!(!sockets.is_empty());
        let host = EndpointAddr::new(to.host).with_relay_url(to.meeting.url);
        let dialer = IrohDialer::new(endpoint.clone(), host);
        // Nobody answers, so closing takes longer than is waited for.
        let (mut config, _) = relayed().await;
        config.jumps.clear();
        config.dialer = Dialer::new(dialer);
        let _ = timeout(Duration::from_secs(1), TunnelClient::connect(config)).await;
        hang_up(endpoint).await;
        bound::are_free(sockets).await;
    }

    /// Nobody answers, so the goodbye takes as long as it may.
    #[tokio::test]
    async fn a_door_that_closes_lets_a_goodbye_finish() {
        let (relayed, _) = relayed().await;
        let door = Door::new(relayed, Some(direct(CERTIFICATE)));
        door.address().await.unwrap();
        let begun = Instant::now();
        door.close().await;
        let waited = begun.elapsed();
        assert!(waited > GOODBYE / 2, "{waited:?}");
        assert!(waited < GOODBYE * 2, "{waited:?}");
    }

    #[tokio::test]
    async fn a_closed_door_leads_nowhere() {
        let (relayed, _) = relayed().await;
        let door = Door::new(relayed, None);
        let address = door.address().await.unwrap();
        let mut world = enters(&address).await.unwrap();
        door.close().await;
        assert!(!matches!(world.read(&mut [0]).await, Ok(1..)));
        assert!(enters(&address).await.is_err());
    }

    /// As after a direct way that broke, in the middle of a game.
    #[tokio::test]
    async fn the_door_opens_again_on_its_port_with_a_connection_still_there() {
        let (relayed, host) = relayed().await;
        let client = TunnelClient::connect(relayed.clone()).await.unwrap();
        let port = port_of(&client);
        let runs = tokio::spawn(client.run());
        let _world = enters(&local(port)).await.unwrap();
        host.handle.end(&relayed.key.public_key());
        let _ = runs.await.unwrap();

        let (_asks, mut asked) = mpsc::channel(1);
        let (opened, mut open) = watch::channel(None);
        let opens = go_through_relay(relayed, port, None, &mut asked, &opened);
        let plays = async {
            open.wait_for(Option::is_some).await.unwrap();
            enters(&local(port)).await.unwrap();
        };
        tokio::select! {
            never = opens => match never {},
            () = plays => {}
        }
    }
}
