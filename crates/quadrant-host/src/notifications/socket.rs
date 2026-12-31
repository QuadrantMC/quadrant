//! The connection the API sends new notifications through.

use std::time::Duration;

use anyhow::anyhow;
use futures::StreamExt as _;
use quadrant_core::{
    Result,
    http::{backend_base_url, client_builder},
};
use reqwest::{RequestBuilder, StatusCode, Upgraded, header, redirect};
use tokio::time::{Instant, timeout};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message, Utf8Bytes,
        handshake::{client::generate_key, derive_accept_key},
        protocol::Role,
    },
};
use url::Url;

/// The most notifications the server replays after connecting.
pub(super) const REPLAY_LIMIT: usize = 500;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The API pings every 30 seconds, so this much silence means the connection
/// is gone even though no error reached the socket.
const READ_TIMEOUT: Duration = Duration::from_secs(90);

/// What the API is told when connecting.
pub(super) struct Connection<'a> {
    pub(super) token: &'a str,
    pub(super) user_agent: &'a str,
    pub(super) connection_id: &'a str,
    /// The time of the last notification that needs no replay.
    pub(super) since: Option<&'a str>,
}

impl Connection<'_> {
    pub(super) async fn open(&self) -> Result<Socket> {
        // Only HTTP/1.1 can turn a request into a socket.
        let client = client_builder()
            .http1_only()
            .redirect(redirect::Policy::none())
            .user_agent(self.user_agent)
            .build()?;
        Socket::open(client.get(self.url()?).bearer_auth(self.token)).await
    }

    fn url(&self) -> Result<Url> {
        let mut url = Url::parse(&backend_base_url())?;
        let base_path = url.path().trim_end_matches('/');
        url.set_path(&format!("{base_path}/account/notifications/ws"));
        let mut query = url.query_pairs_mut();
        if let Some(since) = self.since {
            query.append_pair("since", since);
        }
        query.append_pair("replay_limit", &REPLAY_LIMIT.to_string());
        query.append_pair("modpack_sync", "true");
        query.append_pair("connection_id", self.connection_id);
        drop(query);
        Ok(url)
    }
}

pub(super) struct Socket {
    stream: WebSocketStream<Upgraded>,
    opened: Instant,
}

impl Socket {
    /// Turns the answer to `request` into a socket. It is a request like any
    /// other so that it takes the same way, through a proxy too.
    async fn open(request: RequestBuilder) -> Result<Self> {
        let stream = timeout(CONNECT_TIMEOUT, upgrade(request))
            .await
            .map_err(|_| anyhow!("notification websocket connect timed out"))??;
        Ok(Self {
            stream: WebSocketStream::from_raw_socket(stream, Role::Client, None).await,
            opened: Instant::now(),
        })
    }

    /// The next text the API sends. Every way a connection ends is an error.
    pub(super) async fn next(&mut self) -> Result<Utf8Bytes> {
        loop {
            let message = match timeout(READ_TIMEOUT, self.stream.next()).await {
                Ok(Some(message)) => message?,
                Ok(None) => return Err(anyhow!("notification websocket stream ended")),
                Err(_) => return Err(anyhow!("notification websocket went silent")),
            };
            match message {
                Message::Text(text) => return Ok(text),
                Message::Close(frame) => {
                    let reason = frame
                        .map(|frame| frame.reason.to_string())
                        .unwrap_or_else(|| "closed".to_string());
                    return Err(anyhow!("notification websocket closed: {reason}"));
                }
                Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => {}
            }
        }
    }

    pub(super) fn uptime(&self) -> Duration {
        self.opened.elapsed()
    }
}

async fn upgrade(request: RequestBuilder) -> Result<Upgraded> {
    let key = generate_key();
    let response = request
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_VERSION, "13")
        .header(header::SEC_WEBSOCKET_KEY, &key)
        .send()
        .await?;
    if response.status() != StatusCode::SWITCHING_PROTOCOLS {
        return Err(anyhow!(
            "notification websocket refused with {}",
            response.status()
        ));
    }
    let accepted = response.headers().get(header::SEC_WEBSOCKET_ACCEPT);
    if accepted.is_none_or(|accepted| accepted != derive_accept_key(key.as_bytes()).as_str()) {
        return Err(anyhow!("notification websocket answered by something else"));
    }
    Ok(response.upgrade().await?)
}

/// How long to wait before connecting again.
#[derive(Default)]
pub(super) struct Backoff {
    /// The connections in a row that didn't last.
    attempts: usize,
}

impl Backoff {
    const DELAYS_SECS: [u64; 6] = [1, 2, 5, 10, 30, 60];
    /// A connection that stayed open this long was healthy, so the next drop is
    /// retried quickly again. One the server accepts and then drops at once
    /// keeps backing off instead of being retried every second.
    const STABLE_UPTIME: Duration = Duration::from_secs(30);

    /// `uptime` is how long the last connection stayed open, if it ever was.
    pub(super) fn next_delay(&mut self, uptime: Option<Duration>) -> Duration {
        if uptime.is_some_and(|uptime| uptime >= Self::STABLE_UPTIME) {
            self.attempts = 0;
        }
        let delay = Self::DELAYS_SECS[self.attempts.min(Self::DELAYS_SECS.len() - 1)];
        self.attempts += 1;
        Duration::from_secs(delay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, ApiBase};
    use futures::SinkExt as _;
    use quadrant_core::proxy::{self, OwnProxy, ProxyChoice};
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::TcpListener,
    };
    use tokio_tungstenite::{
        accept_async,
        tungstenite::protocol::{CloseFrame, frame::coding::CloseCode},
    };

    fn get(url: &str) -> RequestBuilder {
        client_builder().http1_only().build().unwrap().get(url)
    }

    #[test]
    fn reconnects_back_off_until_a_connection_stays_up() {
        let secs = |delay: Duration| delay.as_secs();
        let mut backoff = Backoff::default();
        let dropped_at_once = Some(Duration::from_secs(1));
        let delays: Vec<_> = (0..7)
            .map(|_| secs(backoff.next_delay(dropped_at_once)))
            .collect();
        assert_eq!(delays, [1, 2, 5, 10, 30, 60, 60]);
        assert_eq!(secs(backoff.next_delay(None)), 60);

        assert_eq!(secs(backoff.next_delay(Some(Duration::from_secs(45)))), 1);
        assert_eq!(secs(backoff.next_delay(None)), 2);
    }

    #[test]
    fn the_url_keeps_the_path_of_a_custom_api() {
        let _api = ApiBase::set("https://example.test/custom/api");
        let mut connection = Connection {
            token: "access",
            user_agent: "Quadrant tests",
            connection_id: "connection",
            since: None,
        };
        assert_eq!(
            connection.url().unwrap().as_str(),
            "https://example.test/custom/api/account/notifications/ws\
             ?replay_limit=500&modpack_sync=true&connection_id=connection"
        );

        connection.since = Some("2026-12-01T00:00:00Z");
        let url = connection.url().unwrap();
        assert!(
            url.query_pairs()
                .any(|pair| pair == ("since".into(), "2026-12-01T00:00:00Z".into()))
        );
    }

    #[tokio::test]
    async fn a_refused_tls_handshake_is_an_error_not_a_panic() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("https://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { drop(listener.accept().await.unwrap()) });

        assert!(Socket::open(get(&url)).await.is_err());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_socket_gives_the_texts_and_fails_once_it_is_closed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut client = accept_async(stream).await.unwrap();
            client.send(Message::Ping("ping".into())).await.unwrap();
            client.send(Message::text("news")).await.unwrap();
            let goodbye = CloseFrame {
                code: CloseCode::Away,
                reason: "restarting".into(),
            };
            client.close(Some(goodbye)).await.unwrap();
        });

        let mut socket = Socket::open(get(&url)).await.unwrap();
        assert_eq!(socket.next().await.unwrap().as_str(), "news");
        let error = socket.next().await.unwrap_err();
        assert!(error.to_string().ends_with("restarting"), "{error}");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn an_answer_that_is_no_socket_is_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        for answer in [
            "HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n",
            "HTTP/1.1 101 Switching Protocols\r\nconnection: upgrade\r\nupgrade: websocket\r\nsec-websocket-accept: other\r\n\r\n",
        ] {
            let serve = async {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(stream.read_u8().await.unwrap());
                }
                stream.write_all(answer.as_bytes()).await.unwrap();
                stream
            };
            let (opened, _stream) = tokio::join!(Socket::open(get(&url)), serve);
            assert!(opened.is_err(), "{answer}");
        }
    }

    /// The API is reached through the proxy, and never past it.
    #[tokio::test]
    async fn the_socket_goes_through_the_chosen_proxy() {
        let _guard = testing::PROXY.lock().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = OwnProxy::parse(&listener.local_addr().unwrap().to_string()).unwrap();
        proxy::set(&ProxyChoice::Own(proxy), None).unwrap();
        let serve = async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut client = accept_async(stream).await.unwrap();
            client.send(Message::text("news")).await.unwrap();
        };
        let read = async {
            let mut socket = Socket::open(get("http://name.invalid/ws")).await.unwrap();
            socket.next().await.unwrap()
        };
        let (news, ()) = tokio::join!(read, serve);
        proxy::set(&ProxyChoice::System, None).unwrap();
        assert_eq!(news.as_str(), "news");
    }
}
