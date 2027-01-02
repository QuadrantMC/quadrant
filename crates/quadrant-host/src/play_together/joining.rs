//! The way into the world of a friend.

use std::{
    convert::Infallible,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures::future::OptionFuture;
use mjolnir::{
    PrivateKey,
    tunnel::{ClientConfig, iroh::SecretKey},
};
use quadrant_core::{
    Result,
    account::{
        notice::PlayNotice,
        play::{GuestState, Join, JoinBy, Way},
    },
    error::ErrorCode,
    events::RunningGame,
    install::modpack::free_pack_name,
    launcher::{
        instance::{InstanceLoader, LoaderVersion, NewInstance},
        options::InstanceOptions,
    },
    models::{InstalledModpack, ModLoader, QuickPlay},
    on_off::entry_file,
    pack_dir::PackDir,
};
use tokio::{
    sync::{broadcast::error::RecvError, oneshot::error::TryRecvError, watch},
    time::{sleep, timeout},
};

use super::{
    PlayTogether, WayTaken,
    before::{Before, Contents},
    direct::{Direct, Door},
    is_over,
    pack::{Offer, fetch},
    seat::Stopped,
    tunnel,
};
use crate::{
    QuadrantHost,
    launcher::{InstanceState, PackGame, PlayError, PlayOptions, instance_name},
};

/// How often it is asked whether the host let the user in.
const ASK: Duration = Duration::from_secs(5);
/// How often it is asked whether the user still is in.
const LOOK: Duration = Duration::from_secs(20);
/// How long the host is tried for. Their Quadrant can take 20 seconds to hear of
/// a new guest.
const PATIENCE: Duration = Duration::from_secs(45);
/// How often it is looked at which way the game goes.
const LOOK_AT_WAY: Duration = Duration::from_secs(5);

/// The world that the user is on the way to or in.
#[derive(Debug, Clone)]
pub struct Joining {
    /// `None` until the server found it.
    pub world: Option<Join>,
    pub step: JoinStep,
    /// Where another launcher's game finds the world, once
    /// [`QuadrantHost::joined_address`] was asked for it. It works until the user
    /// leaves.
    pub address: Option<String>,
    /// How the game gets to the host, while there is a way open for it.
    pub way: Option<WayTaken>,
}

#[derive(Debug, Clone)]
pub enum JoinStep {
    /// The server looks for the world.
    Finding,
    /// The host has to let the user in.
    Asking,
    /// The host's Quadrant says what the world is played with.
    Connecting,
    /// Everything is known, and nothing is installed or started until
    /// [`QuadrantHost::play_joined_world`].
    Ready(Plan),
    /// The modpack is being installed. Its progress comes as that of any other.
    Installing(Plan),
    /// The instance with this id gets what it needs and starts, or it runs.
    Playing { instance: String },
    /// It didn't work out or is over. Joining again or
    /// [`QuadrantHost::leave_world`] takes it away.
    Ended(ErrorCode),
}

/// What playing along takes.
#[derive(Debug, Clone)]
pub struct Plan {
    pub minecraft_version: String,
    /// With its exact version.
    pub loader: Option<(ModLoader, String)>,
    /// `None` for a game without one.
    pub modpack: Option<PlannedPack>,
    /// The instance from the last time, or `None` for a new one.
    pub instance: Option<String>,
    /// Files of the host's game that can't be had. Without them the world may
    /// not let the user in.
    pub only_on_host: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PlannedPack {
    /// By the name that it has or gets here. It comes from another person, as a
    /// shared one does: name where its files come from before it is installed.
    pub contents: InstalledModpack,
    pub here: PackHere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackHere {
    Missing,
    /// As it was the last time. The host's is newer.
    Older,
    /// The user changed it since. What they changed is lost.
    Changed,
    /// There is nothing to install.
    Same,
}

/// What the user has at the server of the world they are on the way to or in.
pub(super) struct Place {
    by: JoinBy,
    /// Of the guest.
    id: String,
    session: String,
}

impl Place {
    /// Whether joining `by` this leads to the same place.
    fn is_reached(&self, by: &JoinBy) -> bool {
        self.by == *by || matches!(by, JoinBy::Session(id) if *id == self.session)
    }
}

pub(super) struct Guest {
    shown: Joining,
    /// Once the host told what the world is played with.
    live: Option<Arc<Live>>,
}

struct Live {
    join: Join,
    offer: Offer,
    /// To the world through Quadrant's relay.
    relayed: ClientConfig,
    /// Whether the game may not take that.
    only_direct: AtomicBool,
    /// Only if host and guest agreed to it.
    direct: Option<Direct>,
    /// The way into the world. `None` once the user is out.
    door: tokio::sync::Mutex<Option<Door>>,
}

impl Live {
    /// Looks for the direct way from now on, if there may be one.
    fn new(
        join: Join,
        way: &Way,
        key: PrivateKey,
        direct_key: Option<SecretKey>,
        offer: Offer,
    ) -> Result<Self> {
        let relayed = tunnel::to_host(way, key, &[offer.world_port])?;
        let agreed = direct_key.zip(way.direct.as_ref());
        let direct = agreed.and_then(|(key, host)| {
            let direct = Direct::read(key, host, &relayed);
            direct
                .inspect_err(|error| log::warn!("Couldn't read the direct way: {error}"))
                .ok()
        });
        let mut live = Self {
            only_direct: AtomicBool::new(!join.relayed),
            join,
            offer,
            relayed,
            direct,
            door: tokio::sync::Mutex::default(),
        };
        live.needs_a_way()?;
        *live.door.get_mut() = Some(live.new_door());
        Ok(live)
    }

    fn new_door(&self) -> Door {
        let may_relay = !self.only_direct.load(Ordering::SeqCst);
        let relayed = may_relay.then(|| self.relayed.clone());
        Door::new(relayed, self.direct.clone())
    }

    fn needs_a_way(&self) -> Result<()> {
        match self.direct.is_none() && self.only_direct.load(Ordering::SeqCst) {
            true => Err(ErrorCode::PlayNoDirectWay.into()),
            false => Ok(()),
        }
    }

    /// The relay may not carry the game any more, until the next join.
    async fn leave_relay(&self) -> Result<()> {
        self.only_direct.store(true, Ordering::SeqCst);
        if let Some(door) = self.door.lock().await.as_ref() {
            door.leave_relay();
        }
        self.needs_a_way()
    }

    async fn address(&self) -> Result<String> {
        let address = self.door.lock().await.as_ref().map(Door::address);
        address.ok_or(ErrorCode::PlayOver)?.await
    }

    async fn way(&self) -> Option<WayTaken> {
        self.door.lock().await.as_ref()?.way()
    }

    /// Nobody gets into the world by the last address any more.
    async fn change_door(&self) {
        let mut door = self.door.lock().await;
        if let Some(last) = door.take() {
            last.close().await;
            *door = Some(self.new_door());
        }
    }

    async fn shut(&self) {
        if let Some(door) = self.door.lock().await.take() {
            door.close().await;
        }
    }
}

/// Has the user ready to play again when playing didn't come about, also when
/// its future is dropped.
struct BackToReady<'a> {
    host: &'a QuadrantHost,
    turn: u64,
    live: &'a Live,
    plays: bool,
}

impl Drop for BackToReady<'_> {
    fn drop(&mut self) {
        if !self.plays {
            self.host.show_plan(self.turn, self.live);
        }
    }
}

/// For the guest.
impl QuadrantHost {
    /// What there is of joining. `None` while the user is on no way to a world.
    pub fn joining(&self) -> Option<Joining> {
        let seat = &self.inner.play_together.joining;
        seat.look(|guest| guest.shown.clone())
    }

    /// Asks to come into a world, and leaves any other. Needs a Tokio runtime,
    /// and [`Self::joining`] has how it goes on. `agrees` is as in
    /// [`Self::host_world`], and has to come again with each way into the world.
    pub fn join_world(&self, by: JoinBy, agrees: bool) -> Result<()> {
        self.require_play_together()?;
        let state = Guest {
            shown: Joining {
                world: None,
                step: JoinStep::Finding,
                address: None,
                way: None,
            },
            live: None,
        };
        let host = self.clone();
        let direct = self.direct_key(agrees);
        let seat = &self.inner.play_together.joining;
        seat.begin(state, |turn, stopped| async move {
            host.take_turn(turn, by, direct, stopped).await;
        });
        Ok(())
    }

    /// All of one way into a world. A place that the host gave stays the user's
    /// while they can try again, since an invitation works once.
    async fn take_turn(
        &self,
        turn: u64,
        by: JoinBy,
        direct: Option<SecretKey>,
        mut stopped: Stopped,
    ) {
        let PlayTogether { joining, place, .. } = &self.inner.play_together;
        let mut place = place.lock().await;
        let live = OnceLock::new();
        let mut why = None;
        if let Err(TryRecvError::Empty) = stopped.try_recv() {
            if place.as_ref().is_some_and(|place| !place.is_reached(&by)) {
                self.give_up(&mut place).await;
            }
            why = self
                .go_in(turn, by, direct, &mut place, &mut stopped, &live)
                .await;
        }
        let out = async move {
            self.go_out(turn, why, &mut place, stopped).await;
            // Whoever goes on has the place now.
            if joining.look(|_| ()).is_none() {
                self.give_up(&mut place).await;
            }
        };
        // The host hears of it while the server does.
        let shuts = OptionFuture::from(live.get().map(|live| live.shut()));
        tokio::join!(shuts, out);
    }

    /// Asks for a place and stays there. Returns why it is over, unless the user
    /// wanted it.
    async fn go_in(
        &self,
        turn: u64,
        by: JoinBy,
        direct: Option<SecretKey>,
        place: &mut Option<Place>,
        stopped: &mut Stopped,
        live: &OnceLock<Arc<Live>>,
    ) -> Option<anyhow::Error> {
        let mut news = self.inner.notifications.play_news();
        let key = PrivateKey::generate();
        let name = key.public_key().to_string();
        let id = direct.as_ref().map(|key| key.public().to_string());
        // Waited for in any case: only its answer says what to give up.
        let join = match self.account().join_play(&name, id.as_deref(), &by).await {
            Ok(join) => join,
            Err(error) => return Some(error),
        };
        *place = Some(Place {
            by,
            id: join.id.clone(),
            session: join.session_id.clone(),
        });
        self.settle_play(|about| {
            matches!(about, PlayNotice::Invite { session_id, .. } if *session_id == join.session_id)
        });
        tokio::select! {
            biased;
            _ = stopped => None,
            () = self.until_hidden() => Some(ErrorCode::PlayUnavailable.into()),
            ended = self.stay(turn, join, key, direct, &mut news, live) => {
                let Err(error) = ended;
                Some(error)
            }
        }
    }

    /// Tells why it is over, and waits for the user if they may try again.
    async fn go_out(
        &self,
        turn: u64,
        why: Option<anyhow::Error>,
        place: &mut Option<Place>,
        stopped: Stopped,
    ) {
        let Some(error) = why else {
            return;
        };
        self.show_why_out(turn, &error).await;
        match is_out(&error) {
            Some(ErrorCode::PlayOver | ErrorCode::PlayRefused) => *place = None,
            Some(_) => self.give_up(place).await,
            None => {}
        }
        if place.is_some() {
            let _ = stopped.await;
        }
    }

    async fn until_hidden(&self) {
        let mut events = self.subscribe_events();
        while self.shows_play_together() {
            if let Err(RecvError::Closed) = events.recv().await {
                return std::future::pending().await;
            }
        }
    }

    async fn give_up(&self, place: &mut Option<Place>) {
        if let Some(Place { id, .. }) = place.take()
            && let Err(error) = self.account().leave_play_join(&id).await
        {
            log::debug!("The server didn't hear that the user left: {error:#}");
        }
    }

    /// Leaves the world or stops asking, and takes away what is left of a way
    /// that ended. The game goes on without the world.
    pub fn leave_world(&self) {
        self.inner.play_together.joining.stop();
    }

    /// Says no to an invitation, by the `guest_id` of its notification.
    pub async fn decline_world(&self, guest_id: &str) -> Result<()> {
        self.require_play_together()?;
        let declined = self.account().leave_play_join(guest_id).await;
        let is_gone = |error| is_over(error) == Some(ErrorCode::PlayOver);
        if declined.is_ok() || declined.as_ref().is_err_and(is_gone) {
            self.settle_play(
                |about| matches!(about, PlayNotice::Invite { guest_id: id, .. } if id == guest_id),
            );
            return Ok(());
        }
        declined
    }

    /// Installs what [`JoinStep::Ready`] says, and starts the game straight into
    /// the world. `straight_into` of `options` is the world's. When it fails or
    /// its future is dropped it can be tried again, with other options too.
    pub async fn play_joined_world(&self, options: PlayOptions) -> Result<RunningGame, PlayError> {
        self.require_play_together()?;
        let seat = &self.inner.play_together.joining;
        let ready = seat.now(|guest| match &guest.shown.step {
            JoinStep::Ready(_) => guest.live.clone(),
            _ => None,
        });
        let (turn, live) = ready
            .ok_or(ErrorCode::PlayOver)
            .map_err(anyhow::Error::from)?;
        let mut attempt = BackToReady {
            host: self,
            turn,
            live: &live,
            plays: false,
        };

        // As it is now, and not when the user was asked: the instance may run
        // since.
        let plan = self.plan(&live)?;
        let show = |step| self.show_step(turn, step);
        if let Some(pack) = &plan.modpack {
            self.launcher().require_stopped(&pack.contents.name)?;
        }
        if let Some(id) = &plan.instance
            && self.launcher().get(id)?.state != InstanceState::Idle
        {
            return Err(anyhow::Error::from(ErrorCode::InstanceRunning).into());
        }
        show(JoinStep::Installing(plan.clone()));
        if let Some(pack) = &plan.modpack
            && pack.here != PackHere::Same
        {
            self.install_modpack(pack.contents.clone()).await?;
        }
        let instance = self.instance_for(&plan, &live).await?;
        let pack = plan.modpack.as_ref().map(|pack| &pack.contents);
        let contents = match pack {
            Some(pack) => {
                let folder = PackDir::open(&self.get_minecraft_folder()?, &pack.name)?;
                contents_of(&folder).map(|here| Contents {
                    here,
                    offered: pack.contents(),
                })
            }
            None => None,
        };
        let before = Before {
            host: live.join.host.username.clone(),
            pack: live.offer.modpack.as_ref().map(|pack| pack.name.clone()),
            modpack: pack.map(|pack| pack.name.clone()),
            contents,
            instance: instance.clone(),
            minecraft_version: plan.minecraft_version.clone(),
            loader: loader_of(&plan),
        };
        before.keep(&self.inner.config_store)?;

        show(JoinStep::Playing {
            instance: instance.clone(),
        });
        let address = live.address().await?;
        self.show_way(turn, &live).await;
        let options = PlayOptions {
            straight_into: Some(QuickPlay::Server { address }),
            ..options
        };
        let game = self.launcher().play(&instance, options).await?;
        attempt.plays = true;
        // Whoever leaves the world closes the way into it, game or not.
        let live = Arc::downgrade(&live);
        let host = self.clone();
        tokio::spawn(async move {
            host.launcher().over(&instance).await;
            if let Some(live) = live.upgrade() {
                host.after_the_game(turn, &live).await;
            }
        });
        Ok(game)
    }

    /// Where a game that Quadrant doesn't start finds the world. The modpack is
    /// the user's to bring along then.
    pub async fn joined_address(&self) -> Result<String> {
        self.require_play_together()?;
        let seat = &self.inner.play_together.joining;
        let live = seat.now(|guest| guest.live.clone());
        let (turn, live) = live.ok_or(ErrorCode::PlayOver)?;
        let address = live.address().await?;
        seat.change(turn, |guest| guest.shown.address = Some(address.clone()));
        self.show_way(turn, &live).await;
        Ok(address)
    }

    /// From the server's first answer until the user is out. Dropping the future
    /// does nothing at the server.
    async fn stay(
        &self,
        turn: u64,
        mut join: Join,
        key: PrivateKey,
        direct: Option<SecretKey>,
        news: &mut watch::Receiver<()>,
        live: &OnceLock<Arc<Live>>,
    ) -> Result<Infallible> {
        let way = loop {
            let way = join.way().filter(|_| join.state == GuestState::Accepted);
            self.show_world(turn, &join, way.is_some());
            if let Some(way) = way {
                break way;
            }
            join = self.next_word(&join, news, ASK).await?;
        };

        let agreed = direct.is_some();
        may_go_on(&join, agreed)?;

        let offer = tokio::select! {
            offer = fetch(&way, &key, PATIENCE) => offer?,
            left = self.until_out(&mut join, agreed, news, None) => return left,
        };
        let new = Arc::new(Live::new(join.clone(), &way, key, direct, offer)?);
        let live = live.get_or_init(|| new);
        let plan = self.plan(live)?;
        let seat = &self.inner.play_together.joining;
        seat.change(turn, |guest| {
            guest.live = Some(live.clone());
            guest.shown.step = JoinStep::Ready(plan);
        });
        let follows_way = async {
            loop {
                sleep(LOOK_AT_WAY).await;
                self.show_way(turn, live).await;
            }
        };
        tokio::select! {
            left = self.until_out(&mut join, agreed, news, Some(live)) => left,
            never = follows_way => never,
        }
    }

    async fn show_way(&self, turn: u64, live: &Live) {
        let way = live.way().await;
        let seat = &self.inner.play_together.joining;
        if seat.look(|guest| guest.shown.way) != Some(way) {
            seat.change(turn, |guest| guest.shown.way = way);
        }
    }

    fn show_world(&self, turn: u64, join: &Join, is_in: bool) {
        let seat = &self.inner.play_together.joining;
        let is_shown = seat.look(|guest| matches!(guest.shown.step, JoinStep::Asking));
        if is_shown == Some(true) && !is_in {
            return;
        }
        seat.change(turn, |guest| {
            guest.shown.world = Some(join.clone());
            guest.shown.step = match is_in {
                true => JoinStep::Connecting,
                false => JoinStep::Asking,
            };
        });
    }

    /// The relay can stop carrying the game at any time, and is left at once
    /// then. That it may again counts from the next join.
    async fn until_out(
        &self,
        join: &mut Join,
        agreed: bool,
        news: &mut watch::Receiver<()>,
        live: Option<&Live>,
    ) -> Result<Infallible> {
        loop {
            let now = self.next_word(join, news, LOOK).await?;
            if join.relayed && !now.relayed {
                join.relayed = false;
                may_go_on(join, agreed)?;
                if let Some(live) = live {
                    live.leave_relay().await?;
                }
            }
        }
    }

    /// What the server says next. It is asked when it told of something, or
    /// after `at_most`. Fails once the user is out.
    async fn next_word(
        &self,
        join: &Join,
        news: &mut watch::Receiver<()>,
        at_most: Duration,
    ) -> Result<Join> {
        if join.state == GuestState::Refused {
            return Err(ErrorCode::PlayRefused.into());
        }
        loop {
            let _ = timeout(at_most, news.changed()).await;
            match self.account().play_join(&join.id).await {
                Ok(now) if now.state == GuestState::Refused => {
                    return Err(ErrorCode::PlayRefused.into());
                }
                Ok(now) => return Ok(now),
                Err(error) if is_over(&error).is_some() => return Err(error),
                Err(error) => log::warn!("Couldn't ask about the world: {error:#}"),
            }
        }
    }

    fn plan(&self, live: &Live) -> Result<Plan> {
        let config = &self.inner.config_store;
        let mc_folder = self.get_minecraft_folder()?;
        let offer = &live.offer;
        let loader = offer.loader.as_ref();
        // Refuses what no instance can have.
        let kind = loader.map_or(ModLoader::Unknown, |loader| loader.kind);
        PackGame::stated(&offer.minecraft_version, kind)?;

        let pack = offer.modpack.as_ref();
        let host = &live.join.host.username;
        let before = Before::find(config, host, pack.map(|pack| pack.name.as_str()));
        let planned = |pack: &InstalledModpack| -> Result<PlannedPack> {
            let known = before.as_ref().and_then(|before| before.modpack.as_ref());
            let known = known.filter(|name| PackDir::is_listed(&mc_folder, name).unwrap_or(false));
            let Some(name) = known else {
                let name = free_pack_name(&mc_folder, &pack.name)?;
                return Ok(PlannedPack {
                    contents: renamed(pack, name),
                    here: PackHere::Missing,
                });
            };
            let last = before.as_ref().and_then(|before| before.contents.as_ref());
            let here = match contents_of(&PackDir::open(&mc_folder, name)?) {
                None => PackHere::Changed,
                Some(here) if here == pack.contents() => PackHere::Same,
                Some(here) => match last.filter(|last| last.here == here) {
                    Some(last) if last.offered == pack.contents() => PackHere::Same,
                    Some(_) => PackHere::Older,
                    None => PackHere::Changed,
                },
            };
            Ok(PlannedPack {
                contents: renamed(pack, name.clone()),
                here,
            })
        };
        let modpack = pack.map(planned).transpose()?;
        let instance = before.filter(|before| {
            let info = self.launcher().get(&before.instance);
            info.is_ok_and(|info| before.still_has(&info))
        });
        Ok(Plan {
            minecraft_version: offer.minecraft_version.clone(),
            loader: loader.map(|loader| (loader.kind, loader.version.clone())),
            modpack,
            instance: instance.map(|before| before.instance),
            only_on_host: offer.only_on_host.clone(),
        })
    }

    /// The instance to play with, which has the host's game and modpack then.
    async fn instance_for(&self, plan: &Plan, live: &Live) -> Result<String> {
        let launcher = self.launcher();
        let loader = loader_of(plan);
        let pack = plan
            .modpack
            .as_ref()
            .map(|pack| pack.contents.name.as_str());
        if let Some(id) = &plan.instance {
            launcher.edit(id, |instance| {
                instance.minecraft_version = plan.minecraft_version.clone();
                instance.loader = loader;
            })?;
            if let Some(pack) = pack {
                launcher.place_modpack(id, pack, false).await?;
            }
            return Ok(id.clone());
        }
        let new = NewInstance {
            name: instance_name(pack.unwrap_or(&live.join.world_name)),
            minecraft_version: plan.minecraft_version.clone(),
            loader,
            options: InstanceOptions::default(),
        };
        let instance = match pack {
            Some(pack) => launcher.create_with_modpack(new, pack, false).await?,
            None => launcher.create(new)?,
        };
        Ok(instance.id().to_string())
    }

    fn show_step(&self, turn: u64, step: JoinStep) {
        let seat = &self.inner.play_together.joining;
        seat.change(turn, |guest| {
            if !matches!(guest.shown.step, JoinStep::Ended(_)) {
                guest.shown.step = step;
            }
        });
    }

    fn show_plan(&self, turn: u64, live: &Live) {
        self.show_step(
            turn,
            match self.plan(live) {
                Ok(plan) => JoinStep::Ready(plan),
                Err(error) => {
                    log::warn!("Couldn't look at what the world needs: {error:#}");
                    JoinStep::Ended(ErrorCode::classify(&error).unwrap_or(ErrorCode::FileAccess))
                }
            },
        );
    }

    async fn after_the_game(&self, turn: u64, live: &Live) {
        let seat = &self.inner.play_together.joining;
        let has_address = seat.look(|guest| guest.shown.address.is_some());
        if has_address != Some(true) {
            live.change_door().await;
            self.show_way(turn, live).await;
        }
        self.show_plan(turn, live);
    }

    async fn show_why_out(&self, turn: u64, error: &anyhow::Error) {
        log::info!("The way into the world ended: {error:#}");
        let code = ErrorCode::classify(error).unwrap_or(ErrorCode::Server);
        let seat = &self.inner.play_together.joining;
        seat.change(turn, |guest| {
            guest.live = None;
            guest.shown.address = None;
            guest.shown.way = None;
            guest.shown.step = JoinStep::Ended(code);
        });
        self.look_at_features_after(error).await;
    }
}

/// Nobody is connected directly who didn't agree to it.
fn may_go_on(join: &Join, agreed: bool) -> Result<()> {
    match join.relayed || agreed {
        true => Ok(()),
        false => Err(ErrorCode::PlayDirectOnly.into()),
    }
}

/// Whether there is no use in keeping the place after `error`.
fn is_out(error: &anyhow::Error) -> Option<ErrorCode> {
    let refused = ErrorCode::classify(error).filter(|code| *code == ErrorCode::PlayRefused);
    refused.or_else(|| is_over(error))
}

/// The digest of what is in the modpack, unless that can't be read or something
/// is turned off. Installing it anew turns everything on.
fn contents_of(pack: &PackDir) -> Option<String> {
    let manifest = pack.manifest().ok().flatten()?;
    let folder = pack.path();
    let is_off = |entry| entry_file(&folder, entry).is_some_and(|file| !file.is_on);
    (!manifest.mods.iter().any(is_off)).then(|| manifest.contents())
}

fn loader_of(plan: &Plan) -> Option<InstanceLoader> {
    let loader = plan.loader.clone();
    loader.map(|(kind, version)| InstanceLoader {
        kind,
        version: LoaderVersion::Exact { version },
    })
}

fn renamed(pack: &InstalledModpack, name: String) -> InstalledModpack {
    InstalledModpack {
        name,
        ..pack.clone()
    }
}
