//! The worlds that the running games of this computer have open to LAN.
//!
//! A game tells everybody on the network the port of its world, but not which
//! game it is. Its log does, so a port belongs to the instance whose log has it.

use std::{
    collections::HashMap,
    net::Ipv4Addr,
    time::{Duration, Instant},
};

use quadrant_core::{
    events::{HostEvent, InstanceChange, PlayTogetherChange},
    launcher::{
        lan::{self, Announcement, Listener},
        logs,
    },
    ports::EventSink as _,
};
use tokio::{net::TcpStream, sync::broadcast::error::RecvError, time::timeout};

use crate::{QuadrantHost, launcher::InstanceState};

/// A game says it every 1.5 seconds.
const QUIET: Duration = Duration::from_secs(5);
/// How often it is looked whether the world of a quiet game is still there.
const LOOK: Duration = Duration::from_secs(3);
/// How many times the logs are looked through for a port. The game writes it
/// there before it first says it.
const TRIES: u8 = 4;
/// For how long a port that is no instance's isn't looked for.
const STRANGER: Duration = Duration::from_secs(60);

/// A world that is open to LAN.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenWorld {
    /// The id of the instance that runs it.
    pub instance: String,
    pub name: String,
    pub(super) port: u16,
}

/// What [`QuadrantHost::follow_worlds`] knows beside the worlds.
#[derive(Default)]
struct Heard {
    /// When a port was last heard of.
    last: HashMap<u16, Instant>,
    /// How often each port that is no instance's was looked for, and when.
    strangers: HashMap<u16, (u8, Instant)>,
}

impl QuadrantHost {
    /// The worlds that friends can be invited into.
    pub fn open_worlds(&self) -> Vec<OpenWorld> {
        self.inner.play_together.worlds.borrow().clone()
    }

    /// Keeps [`Self::open_worlds`] right for as long as the future is polled.
    /// It only listens while playing together is shown and a game runs.
    pub async fn follow_worlds(&self) {
        self.follow_worlds_on(lan::PORT).await;
    }

    pub(super) async fn follow_worlds_on(&self, port: u16) {
        let mut events = self.subscribe_events();
        let mut running = self.running_instances().await;
        let mut listener = None;
        let mut heard = Heard::default();
        let mut look = tokio::time::interval(LOOK);
        loop {
            let listens = self.shows_play_together() && !running.is_empty();
            if !listens {
                listener = None;
                heard = Heard::default();
            } else if listener.is_none() {
                listener = Some(Listener::new(port));
            }
            self.keep_worlds(|world| listens && running.contains(&world.instance));
            let said = async {
                match &mut listener {
                    Some(listener) => listener.next().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                said = said => self.hear(said, &running, &mut heard).await,
                event = events.recv() => match event {
                    Ok(HostEvent::Instance(event)) if changes_what_runs(&event.change) => {
                        running = self.running_instances().await;
                    }
                    Err(RecvError::Lagged(_)) => running = self.running_instances().await,
                    Err(RecvError::Closed) => return,
                    Ok(_) => {}
                },
                _ = look.tick(), if !self.open_worlds().is_empty() => {
                    self.close_quiet_worlds(&mut heard).await;
                }
            }
        }
    }

    async fn running_instances(&self) -> Vec<String> {
        let launcher = self.launcher().clone();
        let list = tokio::task::spawn_blocking(move || launcher.list()).await;
        let list = list.map_err(anyhow::Error::from).flatten();
        let infos = list.map(|list| list.instances).unwrap_or_default();
        let running = infos
            .into_iter()
            .filter(|info| matches!(info.state, InstanceState::Running { .. }));
        running.map(|info| info.instance.id().to_string()).collect()
    }

    async fn hear(&self, said: Announcement, running: &[String], heard: &mut Heard) {
        let now = Instant::now();
        heard.last.insert(said.port, now);
        if self.open_worlds().iter().any(|it| it.port == said.port) {
            return;
        }
        let strange = heard.strangers.entry(said.port).or_insert((0, now));
        if now.duration_since(strange.1) > STRANGER {
            *strange = (0, now);
        }
        if strange.0 == TRIES {
            return;
        }
        strange.0 += 1;
        let Some(instance) = self.whose(said.port, running).await else {
            return;
        };
        heard.strangers.remove(&said.port);
        let name = said.world_name();
        let name = name.or_else(|| Some(self.launcher().get(&instance).ok()?.instance.name));
        let world = OpenWorld {
            instance,
            name: name.unwrap_or_default(),
            port: said.port,
        };
        // It was closed and opened again between two looks.
        self.keep_worlds(|other| other.instance != world.instance);
        let instance = world.instance.clone();
        let worlds = &self.inner.play_together.worlds;
        worlds.send_modify(|worlds| worlds.push(world));
        self.tell(PlayTogetherChange::WorldOpened { instance });
    }

    /// The running instance whose log says that its world is open on `port`.
    async fn whose(&self, port: u16, running: &[String]) -> Option<String> {
        for id in running {
            let launcher = self.launcher().clone();
            let instance = id.clone();
            let says_it = tokio::task::spawn_blocking(move || {
                let own = launcher
                    .game_folder(&instance)
                    .and_then(|folder| logs::find(&folder, logs::LATEST))
                    .and_then(|run| logs::read(&run.path));
                // The game's settings can keep its log from being a file.
                let logs = [own, launcher.log(&instance)];
                logs.into_iter()
                    .flatten()
                    .any(|log| lan::says_it_is_open(&log, port))
            });
            if says_it.await.unwrap_or(false) {
                return Some(id.clone());
            }
        }
        None
    }

    async fn close_quiet_worlds(&self, heard: &mut Heard) {
        for world in self.open_worlds() {
            let last = heard.last.get(&world.port);
            if last.is_some_and(|last| last.elapsed() < QUIET) {
                continue;
            }
            // A game without a network falls silent, and its world stays open.
            let connects = TcpStream::connect((Ipv4Addr::LOCALHOST, world.port));
            if !matches!(timeout(LOOK, connects).await, Ok(Ok(_))) {
                heard.last.remove(&world.port);
                self.keep_worlds(|other| *other != world);
            }
        }
    }

    fn keep_worlds(&self, stays: impl Fn(&OpenWorld) -> bool) {
        let mut closed = Vec::new();
        let worlds = &self.inner.play_together.worlds;
        worlds.send_if_modified(|worlds| {
            closed.extend(worlds.extract_if(.., |world| !stays(world)));
            !closed.is_empty()
        });
        for OpenWorld { instance, .. } in closed {
            self.tell(PlayTogetherChange::WorldClosed { instance });
        }
    }

    fn tell(&self, change: PlayTogetherChange) {
        let events = &self.inner.events;
        events.publish(HostEvent::PlayTogether(change));
    }
}

fn changes_what_runs(change: &InstanceChange) -> bool {
    matches!(
        change,
        InstanceChange::Started(_) | InstanceChange::Ended(_)
    )
}
