//! Quadrant's own Minecraft instances (feature `launcher`), read once for
//! everything that shows them: the Instances page and the modpacks' cards.
//! There are none while the launcher is hidden.
//!
//! What the host tells of an instance changes its state here at once. Nothing
//! tells of a change to the instances themselves, so whoever makes one through
//! an [`Op`] has them read again.
//!
//! [`play`] is what every Play button does, [`Group`] a part of the options
//! that is chosen as a whole.

use std::collections::HashMap;

use gpui::{App, AppContext as _, Context, Entity, Global};
use quadrant_core::events::{GameEnd, InstanceChange, InstanceEvent, RunningGame};
use quadrant_host::launcher::{InstanceInfo, InstanceInfos, InstanceState};

use crate::{
    backend::Backend,
    i18n::t_with,
    launcher,
    loadable::{Loadable, Reload},
    local_packs::LocalPacks,
    ops::InFlight,
    snackbar::{self, SnackbarKind},
    taskbar::{self, Job},
};

mod group;
mod import;
pub mod mismatch;
mod op;
pub mod play;

pub use group::Group;
pub use import::Import;
pub use op::{Change, Op, Outcome};

pub struct Instances {
    list: Loadable<InstanceInfos>,
    reading: Reload,
    /// The states heard of since the read in flight began, which it may have
    /// been too early for.
    meanwhile: HashMap<String, InstanceState>,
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
            cx.observe(&packs, |this: &mut Self, _, cx| this.refresh(cx))
                .detach();
            launcher::observe(cx, |this: &mut Self, cx| this.refresh(cx));
            let ops = InFlight::<Op>::global(cx);
            cx.observe(&ops, |this, _, cx| this.start_waiting(cx))
                .detach();
            let mut this = Self {
                list: Loadable::Idle,
                reading: Reload::default(),
                meanwhile: HashMap::new(),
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

    pub fn list(&self) -> &Loadable<InstanceInfos> {
        &self.list
    }

    /// Whether an instance that isn't in the list is gone.
    pub fn is_ready(&self) -> bool {
        matches!(self.list, Loadable::Ready(_))
    }

    /// None until they are read.
    pub fn all(&self) -> &[InstanceInfo] {
        match &self.list {
            Loadable::Ready(list) => &list.instances,
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => &[],
        }
    }

    pub fn get(&self, id: &str) -> Option<&InstanceInfo> {
        self.all().iter().find(|info| info.instance.id() == id)
    }

    /// The instance that the modpack is always played with.
    pub fn bound_to(&self, pack: &str) -> Option<&InstanceInfo> {
        let mut all = self.all().iter();
        all.find(|info| info.instance.is_bound_to(pack))
    }

    /// The instance that plays the modpack now, or is installed to.
    pub fn playing(&self, pack: &str) -> Option<&InstanceInfo> {
        let mut all = self.all().iter();
        all.find(|info| info.modpack.as_deref() == Some(pack) && info.state != InstanceState::Idle)
    }

    /// The instance that has the modpack and was played last, those with the
    /// game it is made for first.
    pub fn of_modpack(&self, pack: &str) -> Option<&InstanceInfo> {
        let with_it = self.all().iter();
        with_it
            .filter(|info| info.modpack.as_deref() == Some(pack))
            .max_by_key(|info| info.suits_its_modpack())
    }

    /// How the instance's last game ended, if that was seen.
    pub fn last_end(&self, id: &str) -> Option<&GameEnd> {
        self.ends.get(id)
    }

    /// Reads the instances again. A read asked for while one runs follows it.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.reading.ask() {
            self.start_read(cx);
        }
    }

    fn start_read(&mut self, cx: &mut Context<Self>) {
        self.meanwhile.clear();
        if !launcher::is_shown(cx) {
            self.list = Loadable::Idle;
            cx.notify();
            return;
        }
        let task = Backend::global(cx).run(cx, |host| async move { host.launcher().list() });
        self.reading.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.list = Loadable::from_result(result);
                for (id, state) in std::mem::take(&mut this.meanwhile) {
                    this.set_state(&id, state);
                }
                cx.notify();
                if this.reading.landed() {
                    this.start_read(cx);
                }
            });
        }));
    }

    fn set_state(&mut self, id: &str, state: InstanceState) -> bool {
        let Loadable::Ready(list) = &mut self.list else {
            return false;
        };
        let known = list.instances.iter_mut();
        let known = known.into_iter().find(|info| info.instance.id() == id);
        known.map(|info| info.state = state).is_some()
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
        };
        if !matches!(state, InstanceState::Installing { .. }) {
            taskbar::clear(cx, Job::GameInstall);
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
            this.get(id).map(|info| info.instance.name.clone())
        });
        let name = name.unwrap_or_else(|| id.clone());
        match &event.change {
            InstanceChange::Ended(end) if end.is_crash() => {
                let text = t_with("instanceCrashed", &[("name", &name)]);
                snackbar::present(cx, snackbar::warning(text));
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
    #[cfg(feature = "screenshot")]
    pub fn preview(&mut self, infos: InstanceInfos, cx: &mut Context<Self>) {
        self.reading = Reload::default();
        self.list = Loadable::Ready(infos);
        cx.notify();
    }
}

/// Tells of a failure that belongs to no op.
pub fn fail(error: anyhow::Error, cx: &mut App) {
    snackbar::show(cx, SnackbarKind::Error, crate::i18n::describe(error));
}
