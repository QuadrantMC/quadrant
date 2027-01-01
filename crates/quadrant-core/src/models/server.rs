//! A Minecraft server as its name and address, and the address as a player
//! types it.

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
        if address.len() > 255 || port == Some(0) {
            return Err(invalid());
        }
        Ok(Self { host, port })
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
        let address = visible(address);
        Address::parse(&address)?;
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
        let server = serde_json::from_value::<Raw>(raw)
            .map_err(anyhow::Error::from)
            .and_then(|raw| Self::new(&raw.name, &raw.address));
        Ok(server
            .inspect_err(|error| log::warn!("Ignoring the server of a modpack: {error}"))
            .ok())
    }
}

/// `text` without what can't be seen and what turns the text around it, which
/// would make an address look like another.
fn visible(text: &str) -> String {
    let hides = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}')
            || matches!(c, '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let text: String = text.chars().filter(|c| !hides(*c)).collect();
    text.trim().to_string()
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
        let long = PackServer::new(&"я".repeat(500), "::1").unwrap();
        assert_eq!(long.name().chars().count(), PackServer::MAX_NAME);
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
            "", ":1", "a b", "a/b", "a:b", "a:99999", "a:0", "a@b", &long,
        ] {
            assert!(Address::parse(wrong).is_err(), "{wrong:?}");
        }
    }
}
