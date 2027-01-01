//! Quadrant's own Minecraft instances (feature `launcher`), read once for
//! everything that shows them: the entries of the Play page.
//! There are none while the launcher is hidden.
//!
//! What the host tells of an instance changes its state here at once. Nothing
//! tells of a change to the instances themselves, so whoever makes one through
//! an [`Op`] has them read again.
//!
//! [`entries`] decides which entry of the list of all that can be played an
//! instance is in, [`play`] is what every Play button does, [`Players`] who can
//! play, and [`Group`] a part of the options that is chosen as a whole.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use gpui::{App, AppContext as _, Context, Entity, Global, SharedString};
use quadrant_core::{
    error::ErrorCode,
    events::{GameEnd, InstanceChange, InstanceEvent, RunningGame},
    launcher::places::{self, PackPlaces, Place},
    settings::Values,
};
use quadrant_host::launcher::{InstanceInfo, InstanceInfos, InstanceState, Profiler};

use crate::{
    arrangement::Arrangement,
    backend::Backend,
    game_crash,
    i18n::t_with,
    launcher,
    loadable::{Loadable, Reload},
    local_packs::LocalPacks,
    mod_search,
    ops::InFlight,
    snackbar::{self, SnackbarKind},
    taskbar::{self, Job},
    while_playing,
};

pub mod entries;
mod group;
mod import;
pub mod mismatch;
mod op;
pub mod play;
mod players;
mod searches;
#[cfg(test)]
mod tests;

use entries::{Entry, PackEntry};
pub use group::Group;
pub use import::Import;
pub use op::{Change, Op, Outcome};
pub use players::Players;

pub struct Instances {
    /// What the last read that worked found. An instance that can't be read for
    /// a moment is no reason to forget the others, or a game that runs.
    found: InstanceInfos,
    read: Loadable<()>,
    reading: Reload,
    /// The states heard of since the read in flight began, which it may have
    /// been too early for.
    meanwhile: HashMap<String, InstanceState>,
    /// Kept, since drawing a card asks for them.
    entries: Vec<Entry>,
    places: PackPlaces,
    /// The modpacks whose place changed since the read in flight began, which
    /// it may have been too early for, with how many changes aren't saved yet.
    placed: HashMap<String, usize>,
    /// The programs that can look into a running game.
    profilers: Vec<Profiler>,
    /// How the last game of an instance ended.
    ends: HashMap<String, GameEnd>,
    /// The last change asked for to what a running op still changes.
    waiting: Vec<Op>,
}

struct GlobalInstances(Entity<Instances>);

impl Global for GlobalInstances {}

impl Instances {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(instances) = cx.try_global::<GlobalInstances>() {
            return instances.0.clone();
        }
        let instances = cx.new(|cx| {
            // A modpack that is renamed or deleted takes its instances along.
            let packs = LocalPacks::global(cx);
            cx.observe(&packs, |this: &mut Self, _, cx| {
                this.arrange(cx);
                this.refresh(cx);
            })
            .detach();
            launcher::observe(cx, |this: &mut Self, cx| this.refresh(cx));
            let ops = InFlight::<Op>::global(cx);
            cx.observe(&ops, |this, _, cx| this.start_waiting(cx))
                .detach();
            let mut this = Self {
                found: InstanceInfos::default(),
                read: Loadable::Idle,
                reading: Reload::default(),
                meanwhile: HashMap::new(),
                entries: Vec::new(),
                places: PackPlaces::new(),
                placed: HashMap::new(),
                profilers: Vec::new(),
                ends: HashMap::new(),
                waiting: Vec::new(),
            };
            this.start_read(cx);
            this
        });
        cx.set_global(GlobalInstances(instances.clone()));
        instances
    }

    /// Something the app did may have changed the instances.
    pub fn changed(cx: &mut App) {
        Self::global(cx).update(cx, |instances, cx| instances.refresh(cx));
    }

    /// Every instance, or why they can't be read now. The other methods go by
    /// the last time they could.
    pub fn list(&self) -> Loadable<&InstanceInfos> {
        match &self.read {
            Loadable::Idle => Loadable::Idle,
            Loadable::Loading => Loadable::Loading,
            Loadable::Ready(()) => Loadable::Ready(&self.found),
            Loadable::Failed(error) => Loadable::Failed(error.clone()),
        }
    }

    /// Whether an instance that isn't in the list is gone.
    pub fn is_ready(&self) -> bool {
        matches!(self.read, Loadable::Ready(()))
    }

    /// Whether the instances are as the last read says. If not, one that seems
    /// to be missing can be there.
    pub fn is_known(&self) -> bool {
        self.is_ready() && !self.reading.runs()
    }

    /// Why a modpack that seems to have no instance may have one all the same,
    /// unless they are only being read.
    pub fn doubt(&self) -> Option<SharedString> {
        match &self.read {
            Loadable::Failed(error) => Some(error.clone()),
            _ => self.unreadable(),
        }
    }

    /// Says which instances can't be read, if any can't. One of them can be what
    /// a modpack is bound to.
    pub fn unreadable(&self) -> Option<SharedString> {
        let names = &self.found.unreadable;
        let text = || t_with("instancesUnreadable", &[("names", &names.join(", "))]);
        (!names.is_empty()).then(text)
    }

    /// Whether they are being read, for the first time or again.
    pub fn is_reading(&self) -> bool {
        self.reading.runs()
    }

    /// None until they are read.
    pub fn all(&self) -> &[InstanceInfo] {
        &self.found.instances
    }

    pub fn get(&self, id: &str) -> Option<&InstanceInfo> {
        self.all().iter().find(|info| info.instance.id() == id)
    }

    /// Every modpack, in the order they were read in, and every instance that
    /// is in none of their entries. There are none until the modpacks were
    /// read.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    fn entry_of(&self, pack: &str) -> Option<(&Entry, &PackEntry)> {
        self.entries.iter().find_map(|entry| match entry {
            Entry::Pack(found) if found.pack == pack => Some((entry, found)),
            _ => None,
        })
    }

    /// The instance that the modpack is played with, once it has one.
    pub fn played_with(&self, pack: &str) -> Option<&InstanceInfo> {
        let (_, entry) = self.entry_of(pack)?;
        self.get(entry.plays.as_ref()?)
    }

    /// The instance whose game has the modpack now, or is installed for it.
    pub fn playing(&self, pack: &str) -> Option<&InstanceInfo> {
        self.all()
            .iter()
            .find(|info| info.modpack.as_deref() == Some(pack) && info.state != InstanceState::Idle)
    }

    /// The entry of the modpack.
    pub fn entry_for(&self, pack: &str) -> Entry {
        let known = self.entry_of(pack).map(|(entry, _)| entry.clone());
        known.unwrap_or_else(|| {
            Entry::Pack(PackEntry {
                pack: pack.to_string(),
                plays: None,
                owns: false,
                shared_with: Vec::new(),
            })
        })
    }

    /// The entry that the instance is in, once it is in the list.
    pub fn entry_with(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| match entry {
            Entry::Own(own) => own == id,
            Entry::Pack(entry) => entry.owns && entry.plays.as_deref() == Some(id),
        })
    }

    /// The modpack whose mods the instance has, unless that is played with
    /// another one. Of several that share an instance it is the one that was
    /// played last, where [`Self::entry_with`] has the owner.
    pub fn plays(&self, id: &str) -> Option<&str> {
        let pack = self.get(id)?.modpack.as_deref()?;
        let plays = self.played_with(pack)?;
        (plays.instance.id() == id).then_some(pack)
    }

    /// The entry that is shown before the others, which can be the one of the
    /// modpack `applied` in the Minecraft folder.
    pub fn on_top(&self, applied: Option<&str>) -> Option<&Entry> {
        let place = entries::on_top(&self.entries, self.all(), &self.places, applied)?;
        self.entries.get(place)
    }

    /// When the entry was last played or applied, and for how many seconds it was
    /// played.
    pub fn play_of(&self, entry: &Entry) -> (Option<DateTime<Utc>>, u64) {
        let played = entries::its_game(entry, self.all());
        let seconds = played.map_or(0, |info| info.instance.seconds_played);
        let last_used = entries::last_used(entry, self.all(), &self.places);
        (last_used, seconds)
    }

    /// Does `then` once the modpack that the instance `id` has stays with the
    /// one it is played with now, as [`Self::settle_modpack`] has it.
    pub fn settle(id: &str, then: impl FnOnce(&mut App) + 'static, cx: &mut App) {
        let info = Self::global(cx);
        let info = info.read(cx).get(id);
        match info.and_then(|info| info.modpack.clone()) {
            Some(pack) => Self::settle_modpack(&pack, then, cx),
            None => then(cx),
        }
    }

    /// Does `then` once the modpack stays with the instance it is played with
    /// now. Without being bound to it, it is only as long as that is the best
    /// one that has it, and `then` may make another the best, whose worlds are
    /// others.
    pub fn settle_modpack(pack: &str, then: impl FnOnce(&mut App) + 'static, cx: &mut App) {
        let plays = Self::global(cx);
        let plays = plays.read(cx).played_with(pack);
        let unbound = plays.filter(|plays| !plays.instance.is_bound_to(pack));
        let Some(plays) = unbound else {
            return then(cx);
        };
        let keep = Op::Bind {
            pack: pack.to_string(),
            to: plays.instance.id().to_string(),
            keep: None,
        };
        let then = |result: &Result<Outcome, SharedString>, cx: &mut App| {
            if result.is_ok() {
                then(cx);
            }
        };
        if !InFlight::start_then(keep, then, cx) {
            fail(ErrorCode::Busy.into(), cx);
        }
    }

    /// When the modpack was last played in Quadrant.
    pub fn last_played(&self, pack: &str) -> Option<DateTime<Utc>> {
        let (_, entry) = self.entry_of(pack)?;
        entries::last_played(entry, self.all(), &self.places)
    }

    /// Remembers which modpacks the games that run are of, since what modpacks
    /// share only knows when it was played.
    fn remember_games(&mut self, cx: &mut Context<Self>) {
        for (pack, at) in entries::started(self.all()) {
            let used = self.places.entry(pack.clone()).or_default();
            if used.played < Some(at) {
                used.played = Some(at);
                self.save_place(
                    &pack,
                    move |values, pack| places::played(values, pack, at),
                    cx,
                );
            }
        }
    }

    /// Where the modpack was last chosen to go, which may be no place now.
    pub fn place(&self, pack: &str) -> Place {
        let used = self.places.get(pack);
        used.map(|used| used.place.clone()).unwrap_or_default()
    }

    /// Has the modpack go to `place` from now on. That isn't chosen while it can
    /// only be played here, so the place from before is there afterwards.
    pub fn choose_place(&mut self, pack: &str, place: Place, cx: &mut Context<Self>) {
        if !launcher::is_shown(cx) || launcher::is_only(cx) {
            return;
        }
        self.places.entry(pack.to_string()).or_default().place = place.clone();
        self.save_place(
            pack,
            move |values, pack| places::choose(values, pack, &place),
            cx,
        );
    }

    /// The modpack was applied or played where it goes.
    pub fn used(&mut self, pack: &str, cx: &mut Context<Self>) {
        if !launcher::is_shown(cx) {
            return;
        }
        let at = Utc::now();
        self.places.entry(pack.to_string()).or_default().at = Some(at);
        self.save_place(pack, move |values, pack| places::used(values, pack, at), cx);
    }

    fn save_place(
        &mut self,
        pack: &str,
        change: impl FnOnce(&mut Values, &str) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let pack = pack.to_string();
        *self.placed.entry(pack.clone()).or_default() += 1;
        cx.notify();
        let task = Backend::global(cx).change_settings(cx, {
            let pack = pack.clone();
            move |values| change(values, &pack)
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = task.await {
                log::warn!("Couldn't save where a modpack goes: {error:#}");
            }
            let _ = this.update(cx, |this, _| {
                if let Some(unsaved) = this.placed.get_mut(&pack) {
                    *unsaved = unsaved.saturating_sub(1);
                }
            });
        })
        .detach();
    }

    /// Finds out anew in which entry each instance is.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let packs = LocalPacks::global(cx);
        let packs = packs.read(cx);
        self.entries = if packs.were_read() && launcher::is_shown(cx) {
            let names = packs.listed().map(|pack| pack.name.as_str());
            entries::entries(names, &self.found.instances)
        } else {
            Vec::new()
        };
        cx.notify();
    }

    /// The programs that can look into a running game, as the settings said when
    /// the instances were last read, which they are as a game starts.
    pub fn profilers(&self) -> &[Profiler] {
        &self.profilers
    }

    /// How the instance's last game ended, if that was seen.
    pub fn last_end(&self, id: &str) -> Option<&GameEnd> {
        self.ends.get(id)
    }

    /// Reads the instances again. A read asked for while one runs follows it,
    /// but while the launcher is hidden, they are forgotten at once.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if !launcher::is_shown(cx) || self.reading.ask() {
            self.start_read(cx);
        }
    }

    fn start_read(&mut self, cx: &mut Context<Self>) {
        self.meanwhile.clear();
        if !launcher::is_shown(cx) {
            self.reading = Reload::default();
            self.found = InstanceInfos::default();
            self.read = Loadable::Idle;
            self.places.clear();
            self.placed.clear();
            self.arrange(cx);
            return;
        }
        self.placed.retain(|_, unsaved| *unsaved > 0);
        Arrangement::changed(cx);
        let task = Backend::global(cx).run(cx, |host| async move {
            let places = host.config_values().map(|values| places::read(&values));
            let places = places.inspect_err(|error| {
                log::warn!("Couldn't read where the modpacks go: {error:#}");
            });
            // What is in the Flatpak can't reach them.
            let profilers = match while_playing::is_flatpak() {
                true => Vec::new(),
                false => host.launcher().profilers().unwrap_or_default(),
            };
            Ok((host.launcher().list(), places.ok(), profilers))
        });
        self.reading.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let (list, places, profilers) = match result {
                    Ok(read) => read,
                    Err(error) => (Err(error), None, Vec::new()),
                };
                this.profilers = profilers;
                if let Some(mut places) = places {
                    for pack in this.placed.keys() {
                        if let Some(used) = this.places.remove(pack) {
                            places.insert(pack.clone(), used);
                        }
                    }
                    this.places = places;
                }
                this.read = Loadable::from_result(list.map(|list| this.found = list));
                for (id, state) in std::mem::take(&mut this.meanwhile) {
                    this.set_state(&id, state);
                }
                this.arrange(cx);
                if this.reading.landed() {
                    this.start_read(cx);
                } else {
                    this.remember_games(cx);
                }
            });
        }));
    }

    fn set_state(&mut self, id: &str, state: InstanceState) -> bool {
        let mut searches = self.found.searches.iter_mut();
        if let Some(search) = searches.find(|search| search.stand_in == id) {
            search.state = state;
            return true;
        }
        let mut known = self.found.instances.iter_mut();
        let known = known.find(|info| info.instance.id() == id);
        known.map(|info| info.state = state).is_some()
    }

    /// What the user knows the instance by: the modpack it is played for, or
    /// its own name. The game of a search goes by what the search is for.
    pub fn name_of(&self, id: &str) -> Option<String> {
        let id = self.search_in(id).map_or(id, |search| &search.of);
        let info = self.get(id)?;
        let name = self.plays(id).unwrap_or(&info.instance.name);
        Some(name.to_string())
    }

    /// Follows what the host told of an instance, and says what the user should
    /// hear of wherever they are.
    pub fn heard(event: &InstanceEvent, cx: &mut App) {
        let id = &event.instance;
        let state = match &event.change {
            InstanceChange::Installing(progress) => {
                taskbar::progress(cx, Job::GameInstall, progress.transfer.progress());
                InstanceState::Installing {
                    progress: Some(*progress),
                }
            }
            InstanceChange::Started(game) => InstanceState::Running { game: game.clone() },
            InstanceChange::NotInstalling | InstanceChange::Ended(_) => InstanceState::Idle,
            InstanceChange::Printed(_) => return,
            InstanceChange::NotBackedUp(failed) => return play::tell_not_backed_up(failed, cx),
        };
        if !matches!(state, InstanceState::Installing { .. }) {
            taskbar::clear(cx, Job::GameInstall);
        }
        if let InstanceChange::Ended(_) = &event.change
            && let Some(search) = Self::global(cx).read(cx).search_in(id)
        {
            // Until the search is read again, its round seems to go on. It is no
            // crash to tell of either.
            return mod_search::round_ended(search.of.clone(), cx);
        }
        let name = Self::global(cx).update(cx, |this, cx| {
            this.meanwhile.insert(id.clone(), state.clone());
            let known = this.set_state(id, state);
            match &event.change {
                // The time played changed too.
                InstanceChange::Ended(end) => {
                    this.ends.insert(id.clone(), end.clone());
                    this.refresh(cx);
                }
                InstanceChange::Started(_) => {
                    this.ends.remove(id);
                    this.refresh(cx);
                }
                // One that was made just now.
                _ if !known => this.refresh(cx),
                _ => {}
            }
            cx.notify();
            this.name_of(id)
        });
        let name = name.unwrap_or_else(|| id.clone());
        match &event.change {
            InstanceChange::Ended(end) if end.is_crash() => {
                game_crash::tell(id.to_string(), name, cx);
            }
            InstanceChange::Started(RunningGame {
                loader: Some(loader),
                ..
            }) if loader.is_fallback => {
                let values = [
                    ("name", name.as_str()),
                    ("loader", &loader.kind.to_string()),
                    ("version", &loader.version),
                ];
                let text = t_with("instanceLoaderFallback", &values);
                snackbar::present(cx, snackbar::warning(text));
            }
            _ => {}
        }
    }

    /// Makes the change `op` asks for, once a running one to the same thing
    /// ends. Of several asked for meanwhile, only the last is made.
    pub fn change(op: Op, cx: &mut App) {
        let this = Self::global(cx);
        this.update(cx, |this, _| {
            this.waiting.retain(|waiting| !op.replaces(waiting));
        });
        if !InFlight::start(op.clone(), cx) {
            this.update(cx, |this, _| this.waiting.push(op));
        }
    }

    /// Whether a change of the instance itself is under way.
    pub fn is_editing(&self, id: &str, cx: &App) -> bool {
        let edits = |op: &Op| matches!(op, Op::Edit { id: edited, .. } if edited == id);
        self.waiting.iter().any(edits) || InFlight::<Op>::is_any(cx, edits)
    }

    fn start_waiting(&mut self, cx: &mut Context<Self>) {
        if self.waiting.is_empty() {
            return;
        }
        // The ops are being updated.
        cx.defer(|cx| {
            let this = Self::global(cx);
            let waiting = this.update(cx, |this, _| std::mem::take(&mut this.waiting));
            for op in waiting {
                Self::change(op, cx);
            }
        });
    }

    /// Shows `infos` as if the host had answered them.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn preview(&mut self, infos: InstanceInfos, cx: &mut Context<Self>) {
        self.reading = Reload::default();
        self.found = infos;
        self.read = Loadable::Ready(());
        self.arrange(cx);
    }

    #[cfg(feature = "screenshot")]
    pub fn preview_profilers(&mut self, profilers: &[Profiler]) {
        self.profilers = profilers.to_vec();
    }
}

/// Tells of a failure that belongs to no op.
pub fn fail(error: anyhow::Error, cx: &mut App) {
    snackbar::show(cx, SnackbarKind::Error, crate::i18n::describe(error));
}
