//! The address of a server as a player types it.

use url::Host;

use crate::{Result, error::ErrorCode};

pub const PORT: u16 = 25565;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub host: Host,
    pub port: Option<u16>,
}

impl Address {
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
            Host::Domain(domain) if self.port.is_none_or(|port| port == PORT) => Some(domain),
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

#[cfg(test)]
mod tests {
    use super::*;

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
