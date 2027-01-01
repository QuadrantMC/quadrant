//! A Minecraft server as its name and address, and the address as a player
//! types it.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};
use url::Host;

use crate::{Result, error::ErrorCode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub host: Host,
    pub port: Option<u16>,
}

impl Address {
    pub const PORT: u16 = 25565;

    /// Reads `host`, `host:port`, `[v6]:port` or a bare IPv6 address. What is no
    /// letter, digit, `-`, `_` or `.` in a host is refused: the game fills in
    /// `${…}`, and a `-` at the start makes it an option.
    pub fn parse(address: &str) -> Result<Self> {
        let invalid = || anyhow::Error::from(ErrorCode::InvalidServerAddress);
        let (host, port) = match address.rsplit_once(':') {
            // An IPv6 address has more of them, and a port only after a bracket.
            Some((host, port)) if !host.contains(':') || host.ends_with(']') => (host, Some(port)),
            _ => (address, None),
        };
        let host = if host.contains(':') && !host.starts_with('[') {
            Host::Ipv6(host.parse().map_err(|_| invalid())?)
        } else {
            Host::parse(host).map_err(|_| invalid())?
        };
        let port = port.map(str::parse).transpose().map_err(|_| invalid())?;
        let is_safe = |domain: &str| {
            let is_known = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
            domain.chars().all(is_known)
                && !domain.starts_with(['-', '.'])
                && !domain.contains("..")
        };
        let is_wrong = matches!(&host, Host::Domain(domain) if !is_safe(domain));
        let address = Self { host, port };
        if is_wrong || address.to_string().len() > 255 || port == Some(0) {
            return Err(invalid());
        }
        Ok(address)
    }

    /// Whether both are the same server, as far as the addresses say.
    pub fn is_same(&self, other: &Self) -> bool {
        let port = |address: &Self| address.port.unwrap_or(Self::PORT);
        self.host == other.host && port(self) == port(other)
    }

    /// The domain whose records can name another server, which the game asks only
    /// for the usual port.
    pub fn domain(&self) -> Option<&str> {
        match &self.host {
            Host::Domain(domain) if self.port.is_none_or(|port| port == Self::PORT) => Some(domain),
            _ => None,
        }
    }

    /// What to connect to and what to tell the server it was called.
    pub fn host(&self) -> String {
        match &self.host {
            Host::Domain(domain) => domain.clone(),
            Host::Ipv4(ip) => ip.to_string(),
            Host::Ipv6(ip) => ip.to_string(),
        }
    }
}

/// As the game and [`ping`](crate::launcher::servers::ping) connect to it. A host
/// that isn't ASCII is in Punycode, so no letter looks like another.
impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let host = self.host();
        match (&self.host, self.port) {
            (Host::Ipv6(_), Some(port)) => write!(f, "[{host}]:{port}"),
            (_, Some(port)) => write!(f, "{host}:{port}"),
            (_, None) => f.write_str(&host),
        }
    }
}

/// The server that a modpack is for. It comes with modpacks from other people,
/// so it only ever holds an address that can be one and a name to show. Nothing
/// connects to it unless the player asks for that.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PackServer {
    name: String,
    address: String,
}

impl PackServer {
    pub const MAX_NAME: usize = 80;

    /// Fails with [`ErrorCode::InvalidServerAddress`]. Without a name it is
    /// called by its address.
    pub fn new(name: &str, address: &str) -> Result<Self> {
        let address = Address::parse(address.trim())?.to_string();
        let name: String = visible(name).chars().take(Self::MAX_NAME).collect();
        let name = name.trim_end();
        Ok(Self {
            name: if name.is_empty() { &address } else { name }.to_string(),
            address,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    /// Reads that of a manifest. One that no server can have is as none, and
    /// doesn't make the modpack unreadable.
    pub(crate) fn read_lenient<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Option<Self>, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            name: String,
            address: String,
        }
        let raw = serde_json::Value::deserialize(deserializer)?;
        if raw.is_null() {
            return Ok(None);
        }
        let raw = serde_json::from_value::<Raw>(raw).ok();
        let server = raw.and_then(|raw| Self::new(&raw.name, &raw.address).ok());
        if server.is_none() {
            // Without what is in it, which can be somebody's address.
            log::warn!("Ignoring the server of a modpack, which has no address that can be one");
        }
        Ok(server)
    }
}

/// `text` without the game's marks for colors, without what can't be seen and
/// without what turns the text around it.
pub(crate) fn visible(text: &str) -> String {
    let hides = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}'
            )
            || matches!(
                c,
                '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{2800}'
            )
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}')
            || matches!(c, '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}')
            || matches!(c, '\u{feff}' | '\u{ffa0}' | '\u{e0000}'..='\u{e0fff}')
    };
    let mut shown = String::new();
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character == '\u{a7}' {
            characters.next();
        } else if !hides(character) {
            shown.push(character);
        }
    }
    shown.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_has_an_address_that_can_be_one_and_a_name_to_show() {
        let server = PackServer::new(" Our\n server\u{202e} ", " play.example.net:25566 ").unwrap();
        assert_eq!(
            (server.name(), server.address()),
            ("Our server", "play.example.net:25566")
        );
        assert_eq!(PackServer::new("", "10.0.0.7").unwrap().name(), "10.0.0.7");
        assert!(PackServer::new("Ours", "http://a.example/").is_err());
        for nothing in ["\u{3164}", "\u{a7}c\u{a7}l", "\u{e0041} \u{fe0f}"] {
            let server = PackServer::new(nothing, "10.0.0.7").unwrap();
            assert_eq!(server.name(), "10.0.0.7", "{nothing:?}");
        }
        assert_eq!(
            PackServer::new("\u{a7}cRed", "a.example").unwrap().name(),
            "Red"
        );
        let long = PackServer::new(&"я".repeat(500), "::1").unwrap();
        assert_eq!(long.name().chars().count(), PackServer::MAX_NAME);
    }

    #[test]
    fn an_address_says_where_the_game_connects() {
        for (typed, address) in [
            ("play%2Eexample.net", "play.example.net"),
            ("PLAY.example.net\u{fe0f}:25566", "play.example.net:25566"),
            ("p\u{34f}lay.example", "play.example"),
            ("play。example", "play.example"),
            ("раypal.com", "xn--ypal-43d9g.com"),
            ("1", "0.0.0.1"),
            ("[::0001]:5", "[::1]:5"),
            ("::1", "::1"),
        ] {
            let server = PackServer::new("", typed).unwrap();
            assert_eq!(server.address(), address, "{typed:?}");
            let again = PackServer::new("", address).unwrap();
            assert_eq!(server, again);
        }
        let parse = |address| Address::parse(address).unwrap();
        assert!(parse("A.example").is_same(&parse("a.example:25565")));
        assert!(!parse("a.example").is_same(&parse("a.example:1")));
    }

    #[test]
    fn an_address_is_a_host_and_maybe_a_port() {
        for (typed, host, port) in [
            ("play.example.net", "play.example.net", None),
            ("play.example.net:25566", "play.example.net", Some(25566)),
            ("Сервер.укр", "xn--b1afb6bcb.xn--j1amh", None),
            ("10.0.0.7:1", "10.0.0.7", Some(1)),
            ("::1", "::1", None),
            ("[::1]:25565", "::1", Some(25565)),
            ("my_server.example", "my_server.example", None),
        ] {
            let address = Address::parse(typed).unwrap();
            assert_eq!((&address.host()[..], address.port), (host, port), "{typed}");
        }
        let domain = |typed| Address::parse(typed).unwrap().domain().map(String::from);
        assert_eq!(domain("a.example:25565").as_deref(), Some("a.example"));
        assert_eq!(domain("a.example:1"), None);
        assert_eq!(domain("10.0.0.7"), None);
        let long = "a".repeat(300);
        for wrong in [
            "",
            ":1",
            "a b",
            "a/b",
            "a:b",
            "a:99999",
            "a:0",
            "a@b",
            "-a",
            ".a",
            "a..b",
            "-a.example:1",
            "${auth_access_token}.example",
            "a$b.example",
            "a'b.example",
            &long,
        ] {
            assert!(Address::parse(wrong).is_err(), "{wrong:?}");
        }
    }
}
