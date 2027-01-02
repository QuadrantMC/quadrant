//! Letting friends into a world of this computer.

use std::{
    collections::HashSet,
    convert::Infallible,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::Duration,
};

use anyhow::Context as _;
use futures::future::OptionFuture;
use mjolnir::{
    PrivateKey, PublicKey,
    tunnel::{
        Authorize, ClientConfig, Event, Events, Origin, Pattern, Permits, Question, ServerConfig,
        ServerHandle, TunnelServer,
        iroh::{Endpoint, SecretKey},
    },
};
use quadrant_core::{
    Result,
    account::{
        notice::{Body, PlayNotice},
        play::{Guest, GuestState, NewSession, PlaySession, Visibility},
    },
    error::ErrorCode,
    links::PlayCode,
};
use tokio::{
    sync::{Notify, watch},
    time::{Instant, sleep, timeout},
};

use super::{
    direct::{self, hang_up},
    is_over,
    pack::{Counter, Offer},
    tunnel::{self, local},
    worlds::OpenWorld,
};
use crate::QuadrantHost;

/// How often the server hears that the host is there. Without it for 90 seconds
/// it ends the session.
const ALIVE: Duration = Duration::from_secs(20);
/// How long the relay is tried for before there was a way through it.
const PATIENCE: Duration = Duration::from_secs(20);
/// For how long the last list of guests holds while the server can't be asked,
/// which is as long as the relay trusts its own.
const TRUSTED: Duration = Duration::from_secs(10 * 60);

/// The world that others are let into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hosting {
    pub world: OpenWorld,
    pub step: HostStep,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostStep {
    /// Nobody can join yet.
    Opening,
    Open(OpenSession),
    /// It is over, by itself or before it began. Hosting again or
    /// [`QuadrantHost::stop_hosting`] takes it away.
    Ended(ErrorCode),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSession {
    /// Whoever has it can ask to join. [`PlayCode::link`] is the link with it.
    pub code: PlayCode,
    pub visibility: Visibility,
    /// Everybody who was invited, asked or is in, and those who were refused.
    pub guests: Vec<Guest>,
    /// How many can be in at once.
    pub max_guests: usize,
    /// Whether the relay leads here at the moment. Without it nobody gets in,
    /// and it is tried again and again.
    pub is_connected: bool,
    /// Whether the relay may carry the game too. Otherwise only who connects
    /// directly can play, and the relay is for finding each other.
    pub relayed: bool,
}

pub(super) struct Host {
    shown: Hosting,
    /// Once the server has the session.
    live: Option<Arc<Live>>,
}

/// What the others have to hear the end of.
#[derive(Default)]
struct Opened {
    /// The session's id at the server.
    id: OnceLock<String>,
    /// For guests who come directly, if the user agreed.
    endpoint: OnceLock<Endpoint>,
}

/// A session and the door to it.
struct Live {
    id: String,
    /// Held for each request and what follows from its answer, so that an older
    /// answer never undoes a newer one.
    order: tokio::sync::Mutex<()>,
    door: Arc<Door>,
    tunnel: ServerHandle,
    /// When the server last said who the guests are.
    heard: Mutex<Instant>,
}

/// Who gets through the tunnel server, and to what.
struct Door {
    /// The modpack's port, for everybody who is in.
    pack: Pattern,
    world: Pattern,
    /// Whether the way to the world may lead through Quadrant's relay.
    relayed: watch::Sender<bool>,
    keys: Mutex<HashSet<PublicKey>>,
    /// The guests the user took out, whatever the server says of them still.
    out: Mutex<HashSet<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Authorize for Door {
    async fn permits(&self, question: Question) -> Result<Option<Permits>> {
        let is_in = lock(&self.keys).contains(&question.key);
        // Only `direct` hands connections over by a name. The relay's tunnel
        // comes from an address of this computer.
        let is_direct = matches!(question.from, Origin::Named(_));
        Ok(is_in.then(|| {
            let mut permits = Permits::default();
            permits.open = vec![self.pack.clone()];
            if is_direct || *self.relayed.borrow() {
                permits.open.push(self.world.clone());
            }
            permits
        }))
    }
}

impl Door {
    /// Once nobody can come directly any more, a world that the relay may not
    /// carry has nobody left to play with.
    async fn needs_a_direct_way(&self) -> anyhow::Error {
        let mut relayed = self.relayed.subscribe();
        let _ = relayed.wait_for(|relayed| !relayed).await;
        ErrorCode::PlayNoDirectWay.into()
    }
}

impl Live {
    /// Lets exactly the accepted ones of `guests` in, and ends the connections
    /// of the others.
    fn admit(&self, guests: &[Guest]) {
        let out = lock(&self.door.out);
        let is_in =
            |guest: &&Guest| guest.state == GuestState::Accepted && !out.contains(&guest.id);
        let keys = guests.iter().filter(is_in).filter_map(|guest| {
            let key = guest.guest_key.as_deref()?;
            tunnel::public_key(key).ok()
        });
        let now: HashSet<_> = keys.collect();
        let before = std::mem::replace(&mut *lock(&self.door.keys), now.clone());
        for gone in before.difference(&now) {
            self.tunnel.end(gone);
        }
    }

    /// Who is in through the relay loses the world at once when `relayed` ends,
    /// and keeps the modpack.
    fn relay(&self, relayed: bool) {
        let door = &self.door.relayed;
        if door.send_if_modified(|now| std::mem::replace(now, relayed) != relayed) {
            self.tunnel.recheck_all();
        }
    }

    /// Has the guest out from now on, whatever is asked of the server meanwhile.
    fn shut_out(&self, guest: &str, guests: &[Guest]) {
        lock(&self.door.out).insert(guest.to_string());
        let guest = guests.iter().find(|it| it.id == guest);
        let key = guest.and_then(|guest| tunnel::public_key(guest.guest_key.as_deref()?).ok());
        if let Some(key) = key {
            lock(&self.door.keys).remove(&key);
            self.tunnel.end(&key);
        }
    }
}

/// For the host.
impl QuadrantHost {
    /// What there is of hosting. `None` while nobody is let in.
    pub fn hosting(&self) -> Option<Hosting> {
        let seat = &self.inner.play_together.hosting;
        seat.look(|host| host.shown.clone())
    }

    /// Lets friends into the world that `instance` has open, and nobody into
    /// another one any more. Needs a Tokio runtime, and [`Self::hosting`] has
    /// how it goes on. It ends with the world, and before that with
    /// [`Self::stop_hosting`]. `agrees` is for who agreed to direct connections
    /// for this world alone, whatever the setting says. Without either it ends
    /// with [`ErrorCode::PlayDirectOnly`] where the relay may not carry the game.
    pub fn host_world(&self, instance: &str, visibility: Visibility, agrees: bool) -> Result<()> {
        self.require_play_together()?;
        let worlds = self.open_worlds();
        let world = worlds.into_iter().find(|world| world.instance == instance);
        let world = world.ok_or(ErrorCode::WorldNotOpen)?;
        let state = Host {
            shown: Hosting {
                world: world.clone(),
                step: HostStep::Opening,
            },
            live: None,
        };
        let host = self.clone();
        let direct = self.direct_key(agrees);
        let seat = &self.inner.play_together.hosting;
        seat.begin(state, |turn, stopped| async move {
            let opened = Opened::default();
            let why = tokio::select! {
                biased;
                _ = stopped => None,
                ended = host.keep_open(turn, world, visibility, direct, &opened) => {
                    let Err(error) = ended;
                    Some(error)
                }
            };
            let goodbye = OptionFuture::from(opened.endpoint.into_inner().map(hang_up));
            tokio::join!(
                host.close_session(turn, opened.id.into_inner(), why),
                goodbye
            );
        });
        Ok(())
    }

    /// Shuts the world for guests, and takes away what is left of a session that
    /// ended.
    pub fn stop_hosting(&self) {
        self.inner.play_together.hosting.stop();
    }

    /// Invites the friend of this friendship, who is let in without asking.
    pub async fn invite_to_world(&self, friend_id: &str) -> Result<()> {
        self.with_session(async |live| {
            let account = self.account();
            let guest = account.invite_to_play(&live.id, friend_id).await;
            let guest = guest.map_err(as_host)?;
            Ok(vec![guest])
        })
        .await
    }

    /// Lets somebody who asks in, or doesn't. Somebody who was refused and is
    /// let in after all has to join again.
    pub async fn answer_guest(&self, guest_id: &str, accept: bool) -> Result<()> {
        self.with_session(async |live| {
            let account = self.account();
            let guest = account.answer_play_guest(&live.id, guest_id, accept);
            let guest = guest.await.map_err(as_host)?;
            if accept {
                lock(&live.door.out).remove(guest_id);
            }
            self.settle_guest(guest_id);
            Ok(vec![guest])
        })
        .await
    }

    /// Takes a guest out, who can't come back to this session. They are out at
    /// once, also if the server can't be reached.
    pub async fn remove_guest(&self, guest_id: &str) -> Result<()> {
        let (_, live) = self.live_session()?;
        live.shut_out(guest_id, &self.guests());
        self.with_session(async |live| {
            let account = self.account();
            let removed = account.remove_play_guest(&live.id, guest_id).await;
            removed.map_err(as_host)?;
            self.settle_guest(guest_id);
            let gone = self.guests().into_iter().filter(|it| it.id == guest_id);
            let refused = gone.map(|guest| Guest {
                state: GuestState::Refused,
                ..guest
            });
            Ok(refused.collect())
        })
        .await
    }

    pub async fn set_world_visibility(&self, visibility: Visibility) -> Result<()> {
        let (turn, live) = self.live_session()?;
        let _order = live.order.lock().await;
        let account = self.account();
        let session = account.set_play_visibility(&live.id, visibility).await;
        let session = session.map_err(as_host)?;
        self.take_in(turn, &live, session);
        Ok(())
    }

    /// A new code and link. The last ones lead nowhere from then on.
    pub async fn new_world_code(&self) -> Result<PlayCode> {
        let (turn, live) = self.live_session()?;
        let _order = live.order.lock().await;
        let code = self.account().new_play_code(&live.id).await;
        let code = code.map_err(as_host)?;
        self.change_session(turn, |session| session.code = code.clone());
        Ok(code)
    }

    fn live_session(&self) -> Result<(u64, Arc<Live>)> {
        self.require_play_together()?;
        let seat = &self.inner.play_together.hosting;
        let live = seat.now(|host| match host.shown.step {
            HostStep::Open(_) => host.live.clone(),
            _ => None,
        });
        Ok(live.ok_or(ErrorCode::NotHosting)?)
    }

    fn guests(&self) -> Vec<Guest> {
        match self.hosting().map(|hosting| hosting.step) {
            Some(HostStep::Open(session)) => session.guests,
            _ => Vec::new(),
        }
    }

    /// Does something about guests, and takes over how they are after it.
    async fn with_session(&self, act: impl AsyncFnOnce(&Live) -> Result<Vec<Guest>>) -> Result<()> {
        let (turn, live) = self.live_session()?;
        let _order = live.order.lock().await;
        let mut guests = self.guests();
        for changed in act(&live).await? {
            match guests.iter_mut().find(|guest| guest.id == changed.id) {
                Some(guest) => *guest = changed,
                None => guests.push(changed),
            }
        }
        live.admit(&guests);
        self.change_session(turn, |session| session.guests = guests);
        Ok(())
    }

    fn change_session(&self, turn: u64, change: impl FnOnce(&mut OpenSession)) {
        let seat = &self.inner.play_together.hosting;
        seat.change(turn, |host| {
            if let HostStep::Open(session) = &mut host.shown.step {
                change(session);
            }
        });
    }

    fn take_in(&self, turn: u64, live: &Live, session: PlaySession) {
        *lock(&live.heard) = Instant::now();
        live.relay(session.relayed);
        live.admit(&session.guests);
        let same = match self.hosting().map(|hosting| hosting.step) {
            Some(HostStep::Open(shown)) => {
                shown.guests == session.guests
                    && shown.visibility == session.visibility
                    && shown.relayed == session.relayed
            }
            _ => true,
        };
        if !same {
            self.change_session(turn, |shown| {
                shown.guests = session.guests;
                shown.visibility = session.visibility;
                shown.relayed = session.relayed;
            });
        }
    }

    /// The whole session, until something ends it. Dropping the future lets
    /// nobody in any more.
    async fn keep_open(
        &self,
        turn: u64,
        world: OpenWorld,
        visibility: Visibility,
        direct: Option<SecretKey>,
        opened: &Opened,
    ) -> Result<Infallible> {
        let mut worlds = self.inner.play_together.worlds.subscribe();
        let closed = async {
            let _ = worlds.wait_for(|worlds| !worlds.contains(&world)).await;
            match self.shows_play_together() {
                true => ErrorCode::WorldNotOpen,
                false => ErrorCode::PlayUnavailable,
            }
        };
        tokio::select! {
            code = closed => Err(code.into()),
            ended = self.serve(turn, &world, visibility, direct, opened) => ended,
        }
    }

    async fn serve(
        &self,
        turn: u64,
        world: &OpenWorld,
        visibility: Visibility,
        direct: Option<SecretKey>,
        opened: &Opened,
    ) -> Result<Infallible> {
        let offer = Offer::of(self, world).await?;
        let key = PrivateKey::generate();
        let new = NewSession {
            host_key: key.public_key().to_string(),
            world_name: world.name.clone(),
            minecraft_version: offer.minecraft_version.clone(),
            loader: match &offer.loader {
                Some(loader) => loader.kind.to_string(),
                None => "Vanilla".to_string(),
            },
            pack_name: offer.modpack.as_ref().map(|pack| pack.name.clone()),
            mod_count: offer.modpack.as_ref().map_or(0, |pack| pack.mods.len()),
            visibility,
            endpoint_id: direct.as_ref().map(|key| key.public().to_string()),
        };
        let (session, code) = self.account().open_play_session(&new).await?;
        let _ = opened.id.set(session.id.clone());

        let counter = Counter::open(session.relay_port, &key, &offer).await?;
        let door = Arc::new(Door {
            pack: local(counter.port()?).parse()?,
            world: local(world.port).parse()?,
            relayed: watch::Sender::new(session.relayed),
            keys: Mutex::default(),
            out: Mutex::default(),
        });
        // It keeps no answers, as it would for a key and not for the way it came.
        let config = ServerConfig::new(key.clone(), door.clone());
        let server = TunnelServer::bind(local(0).parse()?, config).await?;
        let port = server.local_addr().context(ErrorCode::NotHosting)?.port();
        let relay = tunnel::to_relay(&session.relay, session.relay_port, key, port)?;
        let live = Arc::new(Live {
            id: session.id.clone(),
            order: tokio::sync::Mutex::default(),
            door: door.clone(),
            tunnel: server.handle(),
            heard: Mutex::new(Instant::now()),
        });
        live.admit(&session.guests);
        let directly = OptionFuture::from(direct.zip(session.direct).map(|(key, at)| {
            let server = server.handle();
            async move { direct::serve(key, &at, server, &opened.endpoint).await }
        }));
        let open = || {
            let seat = &self.inner.play_together.hosting;
            seat.change(turn, |host| {
                host.live = Some(live.clone());
                host.shown.step = HostStep::Open(OpenSession {
                    code,
                    visibility: session.visibility,
                    guests: session.guests,
                    max_guests: session.max_guests,
                    is_connected: true,
                    relayed: session.relayed,
                });
            });
        };
        tokio::select! {
            ended = server.run() => Err(match ended {
                Ok(()) => ErrorCode::NotHosting.into(),
                Err(error) => error.into(),
            }),
            () = counter.serve() => unreachable!(),
            // Otherwise guests can still come through the relay.
            error = async { directly.await; door.needs_a_direct_way().await } => Err(error),
            error = self.keep_connected(turn, relay, open) => Err(error),
            error = self.keep_alive(turn, &live) => Err(error),
        }
    }

    /// Has the relay lead here. Returns only if it never did; `open` is called
    /// once it does.
    async fn keep_connected(
        &self,
        turn: u64,
        mut config: ClientConfig,
        open: impl FnOnce(),
    ) -> anyhow::Error {
        let lost = Arc::new(Notify::new());
        config.events = Events::new({
            let lost = lost.clone();
            move |event| {
                if matches!(event, Event::ListenerEnded { .. }) {
                    lost.notify_one();
                }
            }
        });
        let mut client = match tunnel::connect(&config, PATIENCE).await {
            Ok(client) => client,
            Err(error) => return error,
        };
        open();
        loop {
            tokio::select! {
                _ = client.run() => {}
                () = lost.notified() => {}
            }
            log::info!("The relay doesn't lead here any more");
            self.change_session(turn, |session| session.is_connected = false);
            let begun = Instant::now();
            client = loop {
                let wait =
                    (begun.elapsed() / 2).clamp(Duration::from_secs(1), tunnel::LONGEST_WAIT);
                sleep(wait).await;
                if let Ok(client) = tunnel::connect(&config, Duration::ZERO).await {
                    break client;
                }
            };
            self.change_session(turn, |session| session.is_connected = true);
        }
    }

    /// Says that the host is there, and hears who the guests are. Returns when
    /// the session is over. A server that says nothing for [`TRUSTED`] may have
    /// thrown a guest out, so nobody is let in until it does.
    async fn keep_alive(&self, turn: u64, live: &Live) -> anyhow::Error {
        let mut news = self.inner.notifications.play_news();
        loop {
            // Not being told is no reason to do nothing.
            let _ = timeout(ALIVE, news.changed()).await;
            let _order = live.order.lock().await;
            match self.account().play_session_alive(&live.id).await {
                Ok(session) => self.take_in(turn, live, session),
                Err(error) if is_over(&error).is_some() => return error,
                Err(error) => {
                    log::warn!("Couldn't say that the world is still open: {error:#}");
                    if lock(&live.heard).elapsed() > TRUSTED {
                        live.admit(&[]);
                    }
                }
            }
        }
    }

    /// Ends the session at the server too, and shows `why` unless the user
    /// wanted it.
    async fn close_session(&self, turn: u64, id: Option<String>, why: Option<anyhow::Error>) {
        if let Some(error) = &why {
            log::info!("The world isn't shared any more: {error:#}");
            let code = match ErrorCode::classify(error) {
                Some(ErrorCode::PlayOver) => ErrorCode::NotHosting,
                code => code.unwrap_or(ErrorCode::Server),
            };
            let seat = &self.inner.play_together.hosting;
            seat.change(turn, |host| {
                host.live = None;
                host.shown.step = HostStep::Ended(code);
            });
            self.look_at_features_after(error).await;
        }
        let Some(id) = id else {
            return;
        };
        let is_known = why.as_ref().and_then(is_over) == Some(ErrorCode::PlayOver);
        if !is_known && let Err(error) = self.account().end_play_session(&id).await {
            log::debug!("The server didn't hear that the world is closed: {error:#}");
        }
        self.settle_play(|about| match about {
            PlayNotice::Request { session_id, .. } | PlayNotice::Joined { session_id, .. } => {
                *session_id == id
            }
            PlayNotice::Invite { .. } | PlayNotice::Answer { .. } => false,
        });
    }

    /// As if the server had said nothing for that long.
    #[cfg(all(test, unix))]
    pub(super) fn hears_nothing_for(&self, time: Duration) {
        let (_, live) = self.live_session().unwrap();
        *lock(&live.heard) -= time;
    }

    fn settle_guest(&self, id: &str) {
        self.settle_play(|about| match about {
            PlayNotice::Request { guest_id, .. } | PlayNotice::Joined { guest_id, .. } => {
                guest_id == id
            }
            PlayNotice::Invite { .. } | PlayNotice::Answer { .. } => false,
        });
    }

    pub(super) fn settle_play(&self, is_over: impl Fn(&PlayNotice) -> bool) {
        self.inner
            .notifications
            .settle(|notice| match &notice.body {
                Body::Play { about, .. } => is_over(about),
                _ => false,
            });
    }
}

/// The server tells host and guest alike that a session is over.
fn as_host(error: anyhow::Error) -> anyhow::Error {
    match ErrorCode::classify(&error) {
        Some(ErrorCode::PlayOver) => error.context(ErrorCode::NotHosting),
        _ => error,
    }
}
