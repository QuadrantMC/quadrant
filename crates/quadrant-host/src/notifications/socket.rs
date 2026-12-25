//! The connection the API sends new notifications through.

use std::time::Duration;

use anyhow::anyhow;
use futures::StreamExt as _;
use quadrant_core::{Result, http::backend_base_url};
use tokio::{
    net::TcpStream,
    time::{Instant, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, Utf8Bytes, client::IntoClientRequest as _, handshake::client::Request},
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
        let mut request = self.url()?.as_str().into_client_request()?;
        let headers = request.headers_mut();
        headers.insert("Authorization", format!("Bearer {}", self.token).parse()?);
        headers.insert("User-Agent", self.user_agent.parse()?);
        Socket::open(request).await
    }

    fn url(&self) -> Result<Url> {
        let mut url = Url::parse(&backend_base_url())?;
        let scheme = match url.scheme() {
            "https" => "wss",
            "http" => "ws",
            _ => return Err(anyhow!("unsupported backend scheme")),
        };
        url.set_scheme(scheme)
            .map_err(|()| anyhow!("invalid ws scheme"))?;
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
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
    opened: Instant,
}

impl Socket {
    async fn open(request: Request) -> Result<Self> {
        // The socket panics when rustls is built with two crypto providers, as a
        // frontend's dependencies can cause, unless one is the default. An error
        // means one already is.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let (stream, _) = timeout(CONNECT_TIMEOUT, connect_async(request))
            .await
            .map_err(|_| anyhow!("notification websocket connect timed out"))??;
        Ok(Self {
            stream,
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
    use crate::testing::ApiBase;
    use futures::SinkExt as _;
    use tokio::net::TcpListener;
    use tokio_tungstenite::{
        accept_async,
        tungstenite::protocol::{CloseFrame, frame::coding::CloseCode},
    };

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
            "wss://example.test/custom/api/account/notifications/ws\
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
        let url = format!("wss://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { drop(listener.accept().await.unwrap()) });

        assert!(
            Socket::open(url.into_client_request().unwrap())
                .await
                .is_err()
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_socket_gives_the_texts_and_fails_once_it_is_closed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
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

        let mut socket = Socket::open(url.into_client_request().unwrap())
            .await
            .unwrap();
        assert_eq!(socket.next().await.unwrap().as_str(), "news");
        let error = socket.next().await.unwrap_err();
        assert!(error.to_string().ends_with("restarting"), "{error}");
        server.await.unwrap();
    }
}
