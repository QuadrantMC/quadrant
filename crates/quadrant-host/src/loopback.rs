//! A one-shot web server on this computer that takes the answer to a sign-in
//! in the browser: Quadrant ID's and Microsoft's.

use std::{
    future::{Future, pending},
    io,
    net::{Ipv4Addr, Ipv6Addr},
    ops::RangeInclusive,
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use url::Url;

/// The ports of the redirect URIs registered at both.
pub const PORTS: RangeInclusive<u16> = 4000..=4005;
/// How long a sign-in waits for the browser before giving up.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long one connection gets to send its request, so an idle connection a
/// browser opens ahead of time can't hold up the answer behind it.
pub(crate) const READ_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REQUEST_HEAD: usize = 16 * 1024;

/// Why the browser brought no code.
#[derive(Debug)]
pub enum NoAnswer {
    /// Something else holds every one of [`PORTS`].
    PortsBusy,
    /// Nobody answered in the browser.
    TimedOut,
    Cancelled,
    /// Refused in the browser, for this reason.
    Denied(String),
    Failed(anyhow::Error),
}

impl From<io::Error> for NoAnswer {
    fn from(error: io::Error) -> Self {
        Self::Failed(error.into())
    }
}

/// What the browser tab says once it has brought an answer.
#[derive(Clone, Debug)]
pub struct AnswerPages {
    pub signed_in: String,
    pub denied: String,
    /// For an answer to another sign-in, such as a stale tab's.
    pub foreign: String,
}

/// How a redirect URI names this computer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Name {
    /// `127.0.0.1`
    Address,
    /// `localhost`, which a browser may take for `::1` too. Only Microsoft's
    /// sign-in uses it.
    #[cfg_attr(not(feature = "launcher"), allow(dead_code))]
    Localhost,
}

pub(crate) struct Loopback {
    v4: TcpListener,
    /// Missing where the system has no IPv6.
    v6: Option<TcpListener>,
    port: u16,
}

impl Loopback {
    /// Listens on the first free one of [`PORTS`].
    pub(crate) async fn start(name: Name) -> Result<Self, NoAnswer> {
        for port in PORTS {
            if let Ok(loopback) = Self::on(port, name).await {
                return Ok(loopback);
            }
        }
        Err(NoAnswer::PortsBusy)
    }

    pub(crate) async fn on(port: u16, name: Name) -> io::Result<Self> {
        let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let port = v4.local_addr()?.port();
        let v6 = match name {
            Name::Address => None,
            Name::Localhost => match TcpListener::bind((Ipv6Addr::LOCALHOST, port)).await {
                Ok(v6) => Some(v6),
                // The browser could bring the code to whatever holds it.
                Err(error) if error.kind() == io::ErrorKind::AddrInUse => return Err(error),
                Err(_) => None,
            },
        };
        Ok(Self { v4, v6, port })
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    /// The code the browser brings for the sign-in with this `state`.
    /// `cancelled` ends the wait.
    pub(crate) async fn code(
        self,
        state: &str,
        pages: &AnswerPages,
        cancelled: impl Future<Output = ()>,
    ) -> Result<String, NoAnswer> {
        tokio::select! {
            code = timeout(ANSWER_TIMEOUT, self.wait_for_answer(state, pages)) => {
                code.map_err(|_| NoAnswer::TimedOut)?
            }
            () = cancelled => Err(NoAnswer::Cancelled),
        }
    }

    /// Answers requests until the one that brings this sign-in's code.
    async fn wait_for_answer(&self, state: &str, pages: &AnswerPages) -> Result<String, NoAnswer> {
        loop {
            let mut stream = self.accept().await?;
            let Ok(Some(target)) = timeout(READ_TIMEOUT, read_request_target(&mut stream)).await
            else {
                continue;
            };
            let Some(answer) = parse_answer(&target) else {
                // Such as the browser's favicon fetch.
                respond(&mut stream, "404 Not Found", "").await;
                continue;
            };
            // Refusing it and waiting on keeps a stale tab from cancelling this one.
            if answer.state.as_deref() != Some(state) {
                respond(&mut stream, "400 Bad Request", &page(&pages.foreign)).await;
                continue;
            }
            let shown = if answer.outcome.is_ok() {
                &pages.signed_in
            } else {
                &pages.denied
            };
            respond(&mut stream, "200 OK", &page(shown)).await;
            return answer.outcome.map_err(NoAnswer::Denied);
        }
    }

    async fn accept(&self) -> io::Result<TcpStream> {
        let v6 = async {
            match &self.v6 {
                Some(v6) => v6.accept().await,
                None => pending().await,
            }
        };
        let (stream, _) = tokio::select! {
            accepted = self.v4.accept() => accepted,
            accepted = v6 => accepted,
        }?;
        Ok(stream)
    }
}

/// What the sign-in sends the browser back with.
struct Answer {
    state: Option<String>,
    /// The code, or the error it was refused with.
    outcome: std::result::Result<String, String>,
}

/// Reads a request target like `/?code=..&state=..`.
fn parse_answer(target: &str) -> Option<Answer> {
    let url = Url::parse("http://127.0.0.1").ok()?.join(target).ok()?;
    let param = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    let outcome = match param("error") {
        Some(error) => Err(error),
        None => Ok(param("code")?),
    };
    Some(Answer {
        state: param("state"),
        outcome,
    })
}

async fn read_request_target(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut buffer = [0u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = stream.read(&mut buffer).await.ok()?;
        if read == 0 || head.len() > MAX_REQUEST_HEAD {
            break;
        }
        head.extend_from_slice(&buffer[..read]);
    }
    let head = String::from_utf8_lossy(&head);
    let mut request_line = head.lines().next()?.split_whitespace();
    let _method = request_line.next()?;
    request_line.next().map(str::to_string)
}

async fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn page(message: &str) -> String {
    format!("<html><body><h1>{message}</h1></body></html>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    fn pages() -> AnswerPages {
        AnswerPages {
            signed_in: "signed in".into(),
            denied: "denied".into(),
            foreign: "another sign-in".into(),
        }
    }

    async fn visit(address: impl Into<SocketAddr>) -> String {
        let mut stream = TcpStream::connect(address.into()).await.unwrap();
        let request = b"GET /?code=code&state=state HTTP/1.1\r\nHost: localhost\r\n\r\n";
        stream.write_all(request).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }

    #[tokio::test]
    async fn localhost_is_answered_whichever_loopback_the_browser_takes() {
        let loopback = Loopback::on(0, Name::Localhost).await.unwrap();
        let address = (Ipv4Addr::LOCALHOST, loopback.port());
        let answers = pages();
        let answer = loopback.code("state", &answers, pending());
        let (code, page) = tokio::join!(answer, visit(address));
        assert_eq!(code.unwrap(), "code");
        assert!(page.contains("<h1>signed in</h1>"), "{page}");

        let loopback = Loopback::on(0, Name::Localhost).await.unwrap();
        if loopback.v6.is_none() {
            eprintln!("skipped the rest: this computer has no IPv6 loopback");
            return;
        }
        let address = (Ipv6Addr::LOCALHOST, loopback.port());
        let answer = loopback.code("state", &answers, pending());
        let (code, _) = tokio::join!(answer, visit(address));
        assert_eq!(code.unwrap(), "code");
    }

    #[tokio::test]
    async fn a_port_someone_else_has_on_either_loopback_is_not_free_for_localhost() {
        let Ok(other) = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).await else {
            eprintln!("skipped: this computer has no IPv6 loopback");
            return;
        };
        let port = other.local_addr().unwrap().port();
        assert!(Loopback::on(port, Name::Localhost).await.is_err());
        assert!(Loopback::on(port, Name::Address).await.is_ok());
    }
}
