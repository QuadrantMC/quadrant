//! Whether requests go out through a proxy, and through which.
//!
//! [`set`] says it for the whole process, and [`route`] is what every client
//! asks before it opens a connection. So a change is there with the next one,
//! while a connection that is open serves to its end. What is on this computer
//! is always reached directly: the sign-in and a development API are.

use std::{
    net::IpAddr,
    sync::{LazyLock, PoisonError, RwLock},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use hyper_util::client::proxy::matcher::{Intercept, Matcher};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::{Host, Url};

use crate::{Result, error::ErrorCode};

/// Which proxy to use. The password isn't among it, since the settings are no
/// place for one.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ProxyChoice {
    /// The one that the system's settings name on Windows and macOS, and the
    /// variables `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and `NO_PROXY`
    /// everywhere.
    #[default]
    System,
    None,
    Own(OwnProxy),
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OwnProxy {
    pub protocol: ProxyProtocol,
    /// A name or an address, an IPv6 one without brackets.
    pub host: String,
    pub port: u16,
    /// Who the proxy knows the user as, if it asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ProxyProtocol {
    #[default]
    Http,
    /// As `Http`, with the way to the proxy encrypted too.
    Https,
    Socks5,
}

impl ProxyProtocol {
    pub const ALL: [Self; 3] = [Self::Http, Self::Https, Self::Socks5];

    pub fn name(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Socks5 => "socks5",
        }
    }

    /// The scheme that has the proxy look up names, so that they aren't asked
    /// for past it.
    fn scheme(self) -> &'static str {
        match self {
            Self::Socks5 => "socks5h",
            other => other.name(),
        }
    }

    fn port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
            Self::Socks5 => 1080,
        }
    }
}

impl OwnProxy {
    /// Reads an address such as `socks5://alex@proxy.example:1080`. Without a
    /// protocol it is an HTTP one. Fails for one with a password in it, which
    /// is asked for by itself.
    pub fn parse(typed: &str) -> Result<Self> {
        Self::read(typed.trim()).ok_or_else(|| ErrorCode::InvalidProxy.into())
    }

    fn read(typed: &str) -> Option<Self> {
        let (protocol, rest) = typed.split_once("://").unwrap_or(("http", typed));
        let protocol = match protocol.to_ascii_lowercase().as_str() {
            "socks5h" => ProxyProtocol::Socks5,
            name => ProxyProtocol::ALL
                .into_iter()
                .find(|protocol| protocol.name() == name)?,
        };
        // As a web address, whose rules for a host are the strict ones.
        let url = Url::parse(&format!("http://{rest}")).ok()?;
        let is_bare = matches!(url.path(), "" | "/") && url.query().is_none();
        if !is_bare || url.fragment().is_some() || url.password().is_some() {
            return None;
        }
        let user = urlencoding::decode(url.username()).ok()?.into_owned();
        let port = match rest.trim_end_matches('/').ends_with(":80") {
            // The one that a web address drops.
            true => 80,
            false => url.port().unwrap_or(protocol.port()),
        };
        let own = Self {
            protocol,
            host: url.host_str()?.trim_matches(['[', ']']).to_string(),
            port,
            user: (!user.is_empty()).then_some(user),
        };
        own.is_usable().then_some(own)
    }

    /// Whether it names a proxy at all.
    pub fn is_usable(&self) -> bool {
        self.port != 0 && self.url(None).is_some()
    }

    /// `None` when that isn't the address of anything.
    fn url(&self, password: Option<&str>) -> Option<Url> {
        let host = match self.host.parse::<IpAddr>() {
            Ok(address @ IpAddr::V6(_)) => format!("[{address}]"),
            _ => match Host::parse(&self.host).ok()? {
                Host::Domain(name) if name.is_empty() => return None,
                host => host.to_string(),
            },
        };
        let scheme = self.protocol.scheme();
        let mut url = Url::parse(&format!("{scheme}://{host}:{}", self.port)).ok()?;
        if let Some(user) = &self.user {
            url.set_username(user).ok()?;
            url.set_password(password).ok()?;
        }
        Some(url)
    }
}

/// Without the password, which isn't here.
impl std::fmt::Display for OwnProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}://", self.protocol.name())?;
        if let Some(user) = &self.user {
            write!(f, "{}@", urlencoding::encode(user))?;
        }
        match self.host.contains(':') {
            true => write!(f, "[{}]:{}", self.host, self.port),
            false => write!(f, "{}:{}", self.host, self.port),
        }
    }
}

impl From<ProxyChoice> for Value {
    fn from(choice: ProxyChoice) -> Self {
        json!(choice)
    }
}

/// [`ProxyChoice`] as it is used, with the password.
enum Chosen {
    System,
    None,
    Own(Url),
}

static CHOSEN: RwLock<Chosen> = RwLock::new(Chosen::System);

static SYSTEM: LazyLock<Matcher> = LazyLock::new(Matcher::from_system);

/// Has every request from now on go where `choice` says.
pub fn set(choice: &ProxyChoice, password: Option<&str>) -> Result<()> {
    let chosen = match choice {
        ProxyChoice::System => Chosen::System,
        ProxyChoice::None => Chosen::None,
        ProxyChoice::Own(own) => Chosen::Own(own.url(password).ok_or(ErrorCode::InvalidProxy)?),
    };
    *CHOSEN.write().unwrap_or_else(PoisonError::into_inner) = chosen;
    Ok(())
}

/// The proxy for a request to `to`, with its name and password, or `None` for
/// the direct way.
pub(crate) fn route(to: &Url) -> Option<Url> {
    if is_here(to) {
        return None;
    }
    match &*CHOSEN.read().unwrap_or_else(PoisonError::into_inner) {
        Chosen::System => {
            let found = SYSTEM.intercept(&to.as_str().parse().ok()?)?;
            address(&found)
        }
        Chosen::None => None,
        Chosen::Own(proxy) => Some(proxy.clone()),
    }
}

/// What makes a Java program take the user's way to `to`. Java asks for the
/// name and password of a proxy in a way of its own, so those stay out.
#[cfg(feature = "launcher")]
pub(crate) fn for_java(to: &Url) -> Vec<String> {
    let Some(proxy) = route(to) else {
        return Vec::new();
    };
    let host = proxy.host_str().unwrap_or_default();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port = proxy.port_or_known_default().unwrap_or(1080);
    let named = |name: &str| {
        [
            format!("-D{name}Host={host}"),
            format!("-D{name}Port={port}"),
        ]
    };
    if proxy.scheme().starts_with("socks") {
        named("socksProxy").into()
    } else {
        [named("http.proxy"), named("https.proxy")].concat()
    }
}

/// Whether `url` is on this computer.
fn is_here(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            name == "localhost" || name.ends_with(".localhost")
        }
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => {
            let mapped = address.to_ipv4_mapped();
            address.is_loopback() || mapped.is_some_and(|address| address.is_loopback())
        }
        None => false,
    }
}

fn address(found: &Intercept) -> Option<Url> {
    let mut url = Url::parse(&found.uri().to_string()).ok()?;
    let basic = found.basic_auth().and_then(|header| {
        let encoded = header.to_str().ok()?.strip_prefix("Basic ")?;
        let text = String::from_utf8(STANDARD.decode(encoded).ok()?).ok()?;
        let (user, password) = text.split_once(':')?;
        Some((user.to_string(), password.to_string()))
    });
    let raw = found
        .raw_auth()
        .map(|(user, password)| (user.to_string(), password.to_string()));
    if let Some((user, password)) = basic.or(raw) {
        url.set_username(&user).ok()?;
        url.set_password(Some(&password)).ok()?;
    }
    Some(url)
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::{TcpListener, TcpStream},
        sync::Mutex,
    };

    use super::*;

    /// The choice is one for the whole process.
    static ALONE: Mutex<()> = Mutex::const_new(());

    fn own(address: &str) -> OwnProxy {
        OwnProxy::parse(address).unwrap()
    }

    #[cfg(feature = "launcher")]
    #[tokio::test]
    async fn a_java_program_takes_the_same_way() {
        let _alone = ALONE.lock().await;
        let to = Url::parse("https://maven.example/a.jar").unwrap();
        for (proxy, arguments) in [
            (
                "http://me@proxy.example:3128",
                &[
                    "-Dhttp.proxyHost=proxy.example",
                    "-Dhttp.proxyPort=3128",
                    "-Dhttps.proxyHost=proxy.example",
                    "-Dhttps.proxyPort=3128",
                ][..],
            ),
            (
                "socks5://[fd00::1]:9050",
                &["-DsocksProxyHost=fd00::1", "-DsocksProxyPort=9050"],
            ),
        ] {
            set(&ProxyChoice::Own(own(proxy)), Some("secret")).unwrap();
            assert_eq!(for_java(&to), arguments);
        }
        set(&ProxyChoice::None, None).unwrap();
        assert!(for_java(&to).is_empty());
        set(&ProxyChoice::System, None).unwrap();
    }

    #[test]
    fn an_address_is_read_as_people_write_it() {
        for (typed, protocol, host, port, user) in [
            (
                "proxy.example:3128",
                ProxyProtocol::Http,
                "proxy.example",
                3128,
                None,
            ),
            (
                "http://proxy.example:80/",
                ProxyProtocol::Http,
                "proxy.example",
                80,
                None,
            ),
            (
                "https://proxy.example",
                ProxyProtocol::Https,
                "proxy.example",
                443,
                None,
            ),
            (
                "socks5://proxy.example:80",
                ProxyProtocol::Socks5,
                "proxy.example",
                80,
                None,
            ),
            (
                " SOCKS5://al%40ex@10.0.0.2 ",
                ProxyProtocol::Socks5,
                "10.0.0.2",
                1080,
                Some("al@ex"),
            ),
            (
                "socks5h://[fd00::1]:9050",
                ProxyProtocol::Socks5,
                "fd00::1",
                9050,
                None,
            ),
        ] {
            let read = own(typed);
            let expected = OwnProxy {
                protocol,
                host: host.to_string(),
                port,
                user: user.map(str::to_string),
            };
            assert_eq!(read, expected, "{typed}");
            assert_eq!(own(&read.to_string()), read, "{typed}");
        }
        for typed in [
            "",
            "ftp://proxy.example:21",
            "http://",
            "http://proxy.example:0",
            "http://proxy.example/path",
            "http://alex:secret@proxy.example:1",
            "http://two words:1",
        ] {
            assert!(OwnProxy::parse(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn this_computer_is_reached_directly() {
        let _alone = ALONE.blocking_lock();
        set(
            &ProxyChoice::Own(own("socks5://al@proxy.example")),
            Some("s:e@c"),
        )
        .unwrap();
        let route = |url: &str| route(&Url::parse(url).unwrap()).map(|url| url.to_string());
        for here in [
            "http://localhost:80/",
            "http://api.localhost/",
            "http://127.0.0.1:5000/",
            "http://127.8.0.1/",
            "http://[::1]:1/",
            "http://[::ffff:127.0.0.1]/",
        ] {
            assert_eq!(route(here), None, "{here}");
        }
        for elsewhere in ["https://localhost.example/", "http://10.0.0.1/"] {
            assert_eq!(
                route(elsewhere).as_deref(),
                Some("socks5h://al:s%3Ae%40c@proxy.example:1080")
            );
        }
        set(&ProxyChoice::None, None).unwrap();
        assert_eq!(route("https://example.test/"), None);
        set(&ProxyChoice::System, None).unwrap();
    }

    #[test]
    fn the_systems_proxy_keeps_its_name_and_password() {
        for (proxy, address_of) in [
            (
                "http://al:p%40s@proxy.example:1",
                "http://al:p%40s@proxy.example:1/",
            ),
            (
                "socks5://al:p%40s@proxy.example:1",
                "socks5://al:p%40s@proxy.example:1/",
            ),
        ] {
            let system = Matcher::builder().all(proxy).build();
            let found = system.intercept(&"https://example.test/".parse().unwrap());
            assert_eq!(address(&found.unwrap()).unwrap().as_str(), address_of);
        }
    }

    async fn head(stream: &mut TcpStream) -> String {
        let mut read = Vec::new();
        while !read.ends_with(b"\r\n\r\n") {
            read.push(stream.read_u8().await.unwrap());
        }
        String::from_utf8(read).unwrap()
    }

    const ANSWER: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\nconnection: close\r\n\r\nproxy";

    #[tokio::test]
    async fn every_client_goes_through_the_chosen_proxy() {
        let _alone = ALONE.lock().await;
        // Made before the choice, as those that live as long as the process.
        let client = crate::http::client_builder().build().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let get = async || {
            let answer = client.get("http://name.invalid/file").send().await.unwrap();
            answer.text().await.unwrap()
        };

        set(
            &ProxyChoice::Own(own(&format!("http://alex@{at}"))),
            Some("secret"),
        )
        .unwrap();
        let serve = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let head = head(&mut stream).await;
            stream.write_all(ANSWER).await.unwrap();
            head
        };
        let (head_sent, text) = tokio::join!(serve, get());
        assert_eq!(text, "proxy");
        assert!(head_sent.starts_with("GET http://name.invalid/file HTTP/1.1\r\n"));
        let auth = format!("Basic {}", STANDARD.encode("alex:secret"));
        assert!(head_sent.contains(&auth), "{head_sent}");

        set(
            &ProxyChoice::Own(own(&format!("socks5://alex@{at}"))),
            Some("secret"),
        )
        .unwrap();
        let serve = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut hello = [0; 2];
            stream.read_exact(&mut hello).await.unwrap();
            let mut ways = vec![0; hello[1].into()];
            stream.read_exact(&mut ways).await.unwrap();
            stream.write_all(&[5, 2]).await.unwrap();
            let mut login = [0; 1 + 1 + 4 + 1 + 6];
            stream.read_exact(&mut login).await.unwrap();
            assert_eq!(&login, b"\x01\x04alex\x06secret");
            stream.write_all(&[1, 0]).await.unwrap();
            // The name comes to the proxy as one, and isn't looked up here.
            let mut wanted = [0; 4 + 1 + 12 + 2];
            stream.read_exact(&mut wanted).await.unwrap();
            assert_eq!(&wanted, b"\x05\x01\x00\x03\x0cname.invalid\x00\x50");
            stream
                .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
                .await
                .unwrap();
            head(&mut stream).await;
            stream.write_all(ANSWER).await.unwrap();
        };
        let ((), text) = tokio::join!(serve, get());
        assert_eq!(text, "proxy");
        set(&ProxyChoice::System, None).unwrap();
    }
}
