//! What a guest needs to play along, as the host offers it through the tunnel.
//!
//! The guest opens the port, sends the host's public key as text, and gets one
//! JSON object until the end of the stream. The port is `relay_port + n *
//! 10000` of the host's computer with the least `n` from 1 to 3 that is free
//! there, so that a guest finds it without having been told. Every other one is
//! refused by the host's tunnel server.
//!
//! What is in it is as untrusted as a modpack shared by a stranger.

use std::{net::Ipv4Addr, time::Duration};

use anyhow::{Context as _, anyhow};
use mjolnir::PrivateKey;
use quadrant_core::{
    Result,
    account::play::Way,
    error::ErrorCode,
    models::{InstalledModpack, ModLoader, quadrant_version},
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};

use super::{tunnel, worlds::OpenWorld};
use crate::{QuadrantHost, launcher::InstanceState, modpacks::require_modpack};

/// A later one is for a later Quadrant.
const FORMAT: u32 = 1;
/// A modpack of some thousand mods has about a megabyte.
const MAX_OFFER: u64 = 16 * 1024 * 1024;
const TRANSFER: Duration = Duration::from_secs(60);
/// The length of a public key as text.
const KEY_LENGTH: usize = 44;
/// How many names of files the host alone has are told.
const MAX_FILES: usize = 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Offer {
    format: u32,
    pub(super) world_port: u16,
    pub(super) minecraft_version: String,
    pub(super) loader: Option<OfferedLoader>,
    /// Without what is turned off. `None` for a game without a modpack.
    pub(super) modpack: Option<InstalledModpack>,
    /// The files in the host's game that nobody else can get.
    pub(super) only_on_host: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct OfferedLoader {
    pub(super) kind: ModLoader,
    pub(super) version: String,
}

impl Offer {
    /// What the game runs that has `world` open.
    pub(super) async fn of(host: &QuadrantHost, world: &OpenWorld) -> Result<Self> {
        let info = host.launcher().get(&world.instance)?;
        let InstanceState::Running { game } = info.state else {
            return Err(ErrorCode::WorldNotOpen.into());
        };
        let (modpack, mut only_on_host) = match &info.modpack {
            Some(name) => {
                let mut pack = require_modpack(&host.inner.config_store, name).await?;
                pack.ensure_manifest_readable()?;
                pack.leave_out_off();
                let unlisted = pack.unlisted.iter().filter(|file| !file.is_off);
                let unlisted = unlisted.map(|file| file.name.clone()).collect();
                let pack = InstalledModpack {
                    mod_config_version: "2".to_string(),
                    quadrant_version: quadrant_version(),
                    ..pack.into()
                };
                (Some(pack), unlisted)
            }
            None => {
                let mods = host.launcher().game_folder(&world.instance)?.join("mods");
                (None, jars_in(&mods))
            }
        };
        only_on_host.truncate(MAX_FILES);
        Ok(Self {
            format: FORMAT,
            world_port: world.port,
            minecraft_version: game.minecraft_version,
            loader: game.loader.map(|loader| OfferedLoader {
                kind: loader.kind,
                version: loader.version,
            }),
            modpack,
            only_on_host,
        })
    }

    fn read(json: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Format {
            format: u32,
        }
        let Format { format } = serde_json::from_slice(json).context(ErrorCode::BadResponse)?;
        if format > FORMAT {
            return Err(ErrorCode::QuadrantTooOld.into());
        }
        serde_json::from_slice(json).context(ErrorCode::BadResponse)
    }
}

fn jars_in(folder: &std::path::Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
    let mut jars: Vec<_> = names.filter(|name| name.ends_with(".jar")).collect();
    jars.sort();
    jars
}

fn ports(relay_port: u16) -> Vec<u16> {
    let steps = (1..4u16).map_while(|n| relay_port.checked_add(n * 10_000));
    steps.collect()
}

/// Hands the offer to whoever comes through the tunnel.
pub(super) struct Counter {
    listener: TcpListener,
    /// What a guest says first. It keeps other programs of this computer out.
    password: String,
    offer: Vec<u8>,
}

impl Counter {
    pub(super) async fn open(relay_port: u16, key: &PrivateKey, offer: &Offer) -> Result<Self> {
        let mut last = None;
        for port in ports(relay_port) {
            match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
                Ok(listener) => {
                    return Ok(Self {
                        listener,
                        password: key.public_key().to_string(),
                        offer: serde_json::to_vec(offer)?,
                    });
                }
                Err(error) => last = Some(error),
            }
        }
        Err(anyhow!("no port is free for the modpack: {last:?}"))
    }

    pub(super) fn port(&self) -> Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }

    /// One guest after the other, since the relay limits the bytes anyway.
    pub(super) async fn serve(&self) {
        loop {
            match self.listener.accept().await {
                Ok((guest, _)) => {
                    let served = timeout(TRANSFER, self.hand_to(guest)).await;
                    if let Ok(Err(error)) = served {
                        log::debug!("A guest didn't get the modpack: {error}");
                    }
                }
                Err(error) => {
                    log::warn!("Couldn't take a guest who wants the modpack: {error}");
                    sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    async fn hand_to(&self, mut guest: TcpStream) -> std::io::Result<()> {
        let mut said = [0; KEY_LENGTH];
        timeout(Duration::from_secs(5), guest.read_exact(&mut said)).await??;
        if said == *self.password.as_bytes() {
            guest.write_all(&self.offer).await?;
            guest.shutdown().await?;
        }
        Ok(())
    }
}

/// Gets the offer of the host that `way` leads to.
pub(super) async fn fetch(way: &Way, key: &PrivateKey, patience: Duration) -> Result<Offer> {
    let config = tunnel::to_host(way, key.clone(), &ports(way.relay_port))?;
    let client = tunnel::connect(&config, patience).await?;
    let doors = client.local_addrs();
    let ask = async {
        for door in doors {
            let asked = async {
                let mut host = TcpStream::connect(door).await?;
                host.write_all(way.host_key.as_bytes()).await?;
                let mut answer = Vec::new();
                host.take(MAX_OFFER + 1).read_to_end(&mut answer).await?;
                std::io::Result::Ok(answer)
            };
            match asked.await {
                Ok(answer) if answer.len() as u64 > MAX_OFFER => {
                    return Err(ErrorCode::BadResponse.into());
                }
                Ok(answer) if !answer.is_empty() => return Offer::read(&answer),
                // The host has it behind another one.
                Ok(_) | Err(_) => {}
            }
        }
        Err(ErrorCode::HostUnreachable.into())
    };
    tokio::select! {
        offer = timeout(TRANSFER, ask) => offer.context(ErrorCode::HostUnreachable)?,
        ended = client.run() => Err(match ended {
            Ok(()) => ErrorCode::HostUnreachable.into(),
            Err(error) => error.context(ErrorCode::HostUnreachable),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> Offer {
        Offer {
            format: FORMAT,
            world_port: 5432,
            minecraft_version: "1.21.1".to_string(),
            loader: None,
            modpack: None,
            only_on_host: Vec::new(),
        }
    }

    #[test]
    fn a_later_offer_asks_for_a_later_quadrant() {
        let code = |json: &[u8]| ErrorCode::classify(&Offer::read(json).unwrap_err()).unwrap();
        assert_eq!(code(br#"{"format":2}"#), ErrorCode::QuadrantTooOld);
        assert_eq!(code(br#"{"format":1}"#), ErrorCode::BadResponse);
        assert_eq!(code(b"hello"), ErrorCode::BadResponse);
        let read = Offer::read(&serde_json::to_vec(&offer()).unwrap()).unwrap();
        assert_eq!(read.world_port, 5432);
    }

    #[test]
    fn a_guest_looks_where_the_host_can_be() {
        assert_eq!(ports(20_001), [30_001, 40_001, 50_001]);
        assert!(ports(60_000).is_empty());
    }

    #[tokio::test]
    async fn only_who_knows_the_host_gets_the_offer() {
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let taken = free.local_addr().unwrap().port();
        let key = PrivateKey::generate();
        // Its first place is taken, as the test holds it.
        if taken > u16::MAX - 10_000 {
            return;
        }
        let counter = Counter::open(taken - 10_000, &key, &offer()).await.unwrap();
        let port = counter.port().unwrap();
        assert_ne!(port, taken);
        tokio::spawn(async move { counter.serve().await });
        let ask = async |who: &PrivateKey| {
            let mut host = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .unwrap();
            let name = who.public_key().to_string();
            assert_eq!(name.len(), KEY_LENGTH);
            host.write_all(name.as_bytes()).await.unwrap();
            let mut answer = Vec::new();
            host.read_to_end(&mut answer).await.unwrap();
            answer
        };
        assert!(ask(&PrivateKey::generate()).await.is_empty());
        assert!(Offer::read(&ask(&key).await).is_ok());
    }
}
