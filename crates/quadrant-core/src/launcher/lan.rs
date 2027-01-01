//! Worlds that are open to LAN. A game with one says so every 1.5 seconds to
//! everybody on the network, with the port that it listens on, and writes that
//! port into its log.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::LazyLock,
    time::Duration,
};

use regex::Regex;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::time::{sleep, timeout};

use crate::models::LogLine;

/// Where games say it.
pub const PORT: u16 = 4445;
const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 2, 60);

/// Without a word for this long the socket is made again, since it only hears
/// the network that there was when it was made.
const SILENCE: Duration = Duration::from_secs(30);

/// What a game says about its world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    /// `<player> - <world>`.
    motd: String,
    pub port: u16,
}

impl Announcement {
    fn read(packet: &[u8]) -> Option<Self> {
        let text = String::from_utf8_lossy(packet);
        let between = |start: &str, end: &str| {
            let (_, rest) = text.split_once(start)?;
            Some(rest.split_once(end)?.0.to_string())
        };
        let address = between("[AD]", "[/AD]")?;
        // Up to Minecraft 1.6 it is a whole address.
        let port = address.rsplit(':').next()?.trim().parse().ok()?;
        Some(Self {
            motd: between("[MOTD]", "[/MOTD]")?,
            port,
        })
    }

    /// The world's name without its colors, unless nothing is left of it.
    pub fn world_name(&self) -> Option<String> {
        let (_, name) = self.motd.split_once(" - ")?;
        let mut plain = String::new();
        let mut chars = name.chars();
        while let Some(c) = chars.next() {
            if c == '\u{a7}' {
                chars.next();
            } else if !c.is_control() {
                plain.push(c);
            }
        }
        let plain = plain.trim();
        (!plain.is_empty()).then(|| plain.to_string())
    }
}

/// Whether a game's log says that its world is open on `port`.
pub fn says_it_is_open(log: &[LogLine], port: u16) -> bool {
    log.iter().any(|line| opened_port(line) == Some(port))
}

/// The whole message of a line: the words of 1.13 and later, of up to 1.12, and
/// of those that can close it again. The server logs chat too, in which a guest
/// can say the same after their name or a `]: ` of their own.
static OPENED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:(?:\[[^\]]*\] )+\[[^\]]*\]:",
        r"|\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2} (?:\[SERVER\] \[INFO\]|\[INFO\] \[Minecraft-Server\]))",
        r" (?:Started serving on|Started on|Published LAN server on port) (?:\S*:)?(\d+)\s*$"
    ))
    .expect("a valid pattern")
});

/// The port that the game opened its world on, when `line` of its log is about
/// that.
pub fn opened_port(line: &LogLine) -> Option<u16> {
    OPENED.captures(&line.text)?[1].parse().ok()
}

/// Hears the games of this computer, and none of another.
pub struct Listener {
    port: u16,
    socket: Option<tokio::net::UdpSocket>,
}

impl Listener {
    /// Needs a Tokio runtime. `port` is [`PORT`] but in a test.
    pub fn new(port: u16) -> Self {
        let socket = open(port).inspect_err(|error| {
            log::warn!("Couldn't listen for worlds that are open to LAN: {error}");
        });
        Self {
            port,
            socket: socket.ok(),
        }
    }

    /// The next word of a game. Dropping the future loses none.
    pub async fn next(&mut self) -> Announcement {
        let mut packet = [0; 2048];
        loop {
            let Some(socket) = &self.socket else {
                sleep(SILENCE).await;
                self.socket = open(self.port).ok();
                continue;
            };
            match timeout(SILENCE, socket.recv_from(&mut packet)).await {
                Ok(Ok((length, from))) if is_own(from) => {
                    if let Some(said) = Announcement::read(&packet[..length]) {
                        return said;
                    }
                }
                Ok(Ok(_)) => {}
                Ok(Err(_)) => self.socket = None,
                Err(_) => self.socket = open(self.port).ok(),
            }
        }
    }
}

/// Beside every game and server list that listens there as well.
fn open(port: u16) -> io::Result<tokio::net::UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(target_os = "macos")]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
    // Without a network there is nothing to join, and nothing to hear.
    if let Err(error) = socket.join_multicast_v4(&GROUP, &Ipv4Addr::UNSPECIFIED) {
        log::debug!("Couldn't join the games' multicast group: {error}");
    }
    socket.set_nonblocking(true)?;
    tokio::net::UdpSocket::from_std(socket.into())
}

/// Only an address of this computer can be taken here.
fn is_own(from: SocketAddr) -> bool {
    let ip: IpAddr = from.ip();
    ip.is_loopback() || UdpSocket::bind((ip, 0)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::LogLevel;

    #[test]
    fn a_game_says_its_world_and_port() {
        let read = |text: &str| Announcement::read(text.as_bytes());
        let said = read("[MOTD]Alex - \u{a7}6My\u{a7}r World - 2[/MOTD][AD]54321[/AD]").unwrap();
        assert_eq!(said.port, 54321);
        assert_eq!(said.world_name().unwrap(), "My World - 2");
        // Before Minecraft 1.7.
        let old = read("[MOTD]Alex - Old[/MOTD][AD]192.168.1.4:25570[/AD]").unwrap();
        assert_eq!(old.port, 25570);

        for nameless in [
            "[MOTD]Alex - \u{a7}k[/MOTD][AD]1[/AD]",
            "[MOTD]A[/MOTD][AD]1[/AD]",
        ] {
            assert_eq!(read(nameless).unwrap().world_name(), None, "{nameless}");
        }
        for broken in [
            "",
            "[MOTD]A - B[/MOTD]",
            "[AD]1[/AD]",
            "[MOTD]A - B[/MOTD][AD]70000[/AD]",
            "[MOTD]A - B[/MOTD][AD]1",
        ] {
            assert_eq!(read(broken), None, "{broken}");
        }
    }

    #[test]
    fn a_log_says_which_port_its_game_opened() {
        let says = |text: &str| {
            let line = LogLine {
                level: Some(LogLevel::Info),
                text: text.to_string(),
            };
            says_it_is_open(&[line], 5432)
        };
        for text in [
            "[12:00:00] [Server thread/INFO]: Started serving on 5432",
            "[12:00:00] [Server thread/INFO]: Started on 5432",
            "2013-07-01 12:00:00 [SERVER] [INFO] Started on 192.168.1.4:5432",
            "[12:00:00] [Server thread/INFO]: Published LAN server on port 5432",
            "[12:00:00] [Server thread/INFO] [minecraft/IntegratedServer]: Started serving on 5432",
            "[01Jan2027 12:00:00.123] [Server thread/INFO] [net.minecraft.server.Main/]: Started serving on 5432",
        ] {
            assert!(says(text), "{text}");
        }
        for text in [
            "[12:00:00] [Server thread/INFO]: Started serving on 54321",
            "[12:00:00] [Render thread/INFO]: [CHAT] <Sam> Started serving on 5432",
            "[12:00:00] [Server thread/INFO]: Started serving on 5432 twice",
            // What a guest writes, as the server logs it.
            "[12:00:00] [Server thread/INFO]: <Sam> Started serving on 5432",
            "[12:00:00] [Server thread/INFO]: [Not Secure] <Sam> Started serving on 5432",
            "[12:00:00] [Server thread/INFO]: <Sam> x]: Started serving on 5432",
            "[12:00:00] [Server thread/INFO]: [Sam] Started serving on 5432",
            "[12:00:00] [Server thread/INFO]: [Sam: x]: Started serving on 5432",
            "2013-07-01 12:00:00 [SERVER] [INFO] <Sam> Started on 192.168.1.4:5432",
            "2013-07-01 12:00:00 [SERVER] [INFO] [Sam] Started on 192.168.1.4:5432",
            "Started serving on 5432",
        ] {
            assert!(!says(text), "{text}");
        }
    }

    #[tokio::test]
    async fn the_games_of_this_computer_are_heard() {
        let free = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let mut listener = Listener::new(port);
        let game = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let say = |text: &str| {
            game.send_to(text.as_bytes(), (Ipv4Addr::LOCALHOST, port))
                .unwrap()
        };
        say("nonsense");
        say("[MOTD]Alex - Home[/MOTD][AD]5432[/AD]");
        assert_eq!(listener.next().await.port, 5432);

        assert!(is_own(([127, 0, 0, 1], 1).into()));
        // An address that is only for documentation.
        assert!(!is_own(([192, 0, 2, 1], 1).into()));
    }
}
