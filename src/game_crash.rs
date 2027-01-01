//! Why the games of instances crashed, and what helps (feature `launcher`).
//!
//! [`Crashes`] has the host read each crash once, for everything that shows it:
//! a [`CrashNote`] on the Log tab and on the instance in a list, and the message
//! that [`tell`] puts up over whatever page is open. What a button of a note
//! does is a [`Fix`].

mod fix;
mod note;
mod offers;
mod op;
#[cfg(test)]
mod tests;
mod words;

use std::{collections::HashMap, sync::Arc, time::Duration};

use futures::{
    FutureExt as _,
    future::{Either, Shared, select},
};
use gpui::{App, AppContext as _, Context, Entity, Global, Task, Window};
use quadrant_core::{
    events::{HostEvent, InstanceChange, InstanceEvent},
    launcher::crash::Explanation,
};
use quadrant_host::launcher::LAST_RUN;

use self::{fix::Fix, offers::Progress};
pub use self::{
    fix::ModRepair,
    note::{CrashNote, Place},
    op::told_one as how_repaired,
};
use crate::{
    app,
    backend::Backend,
    events::HostEvents,
    i18n::t_with,
    instances::Instances,
    log_window,
    ops::InFlight,
    pages::EntryTab,
    snackbar::{self, Action},
};

/// How long the message of a crash waits for the reason.
const PATIENCE: Duration = Duration::from_secs(4);

/// A run of an instance that crashed, or the report of a crash.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct CrashId {
    pub instance: String,
    pub run: String,
}

impl CrashId {
    /// The last game that Quadrant started.
    pub fn last(instance: &str) -> Self {
        Self {
            instance: instance.to_string(),
            run: LAST_RUN.to_string(),
        }
    }
}

/// What is known of a crash.
#[derive(Debug, Default)]
pub struct Found {
    pub explanation: Explanation,
    /// All that would help. [`Progress`] picks what is offered.
    pub fixes: Vec<Fix>,
}

struct Crash {
    /// Tells a crash of the last game from one of the game before it.
    asked: usize,
    looking: Shared<Task<Arc<Found>>>,
    found: Option<Arc<Found>>,
}

pub struct Crashes {
    crashes: HashMap<CrashId, Crash>,
    asked: usize,
    progress: Progress,
    /// The files that repairs took out of a modpack, by the ids their providers
    /// have for them. Its game crashed with them, so none is taken again.
    tried: HashMap<String, Vec<String>>,
}

struct GlobalCrashes(Entity<Crashes>);

impl Global for GlobalCrashes {}

impl Crashes {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(crashes) = cx.try_global::<GlobalCrashes>() {
            return crashes.0.clone();
        }
        let crashes = cx.new(|cx| {
            cx.subscribe(&HostEvents::global(cx), Self::heard).detach();
            Self {
                crashes: HashMap::new(),
                asked: 0,
                progress: Progress::default(),
                tried: HashMap::new(),
            }
        });
        cx.set_global(GlobalCrashes(crashes.clone()));
        crashes
    }

    fn heard(&mut self, _: Entity<HostEvents>, event: &HostEvent, cx: &mut Context<Self>) {
        if let HostEvent::Instance(InstanceEvent { instance, change }) = event
            && matches!(change, InstanceChange::Started(_))
        {
            // Another game is the last one now.
            self.crashes.remove(&CrashId::last(instance));
            // Its mods may have been switched elsewhere since.
            let instances = Instances::global(cx);
            let info = instances.read(cx).get(instance);
            if let Some(pack) = info.and_then(|info| info.modpack.clone()) {
                self.progress.forget(&pack);
            }
            cx.notify();
        }
    }

    /// None while it is looked for.
    pub fn found(&self, id: &CrashId) -> Option<&Arc<Found>> {
        self.crashes.get(id)?.found.as_ref()
    }

    /// Has the crash read, unless it was.
    pub fn look(&mut self, id: &CrashId, cx: &mut Context<Self>) -> Shared<Task<Arc<Found>>> {
        if let Some(crash) = self.crashes.get(id) {
            return crash.looking.clone();
        }
        self.asked += 1;
        let asked = self.asked;
        let reading = Backend::global(cx).run(cx, {
            let id = id.clone();
            |host| async move { fix::find(host, id).await }
        });
        let looking = cx.spawn({
            let id = id.clone();
            async move |this, cx| {
                let found = reading.await.unwrap_or_else(|error| {
                    log::warn!("The crash {id:?} can't be read: {error:#}");
                    Found::default()
                });
                let found = Arc::new(found);
                let _ = this.update(cx, |this, cx| {
                    let crash = this.crashes.get_mut(&id);
                    if let Some(crash) = crash.filter(|crash| crash.asked == asked) {
                        crash.found = Some(found.clone());
                        cx.notify();
                    }
                });
                found
            }
        });
        let looking = looking.shared();
        let crash = Crash {
            asked,
            looking: looking.clone(),
            found: None,
        };
        self.crashes.insert(id.clone(), crash);
        looking
    }

    /// The files that `repairs`, which are of one modpack, are not to take.
    fn tried(&self, repairs: &[ModRepair]) -> Vec<String> {
        let pack = repairs.first().map(|repair| &repair.pack);
        let tried = pack.and_then(|pack| self.tried.get(pack));
        tried.cloned().unwrap_or_default()
    }
}

/// Whether the mods of the modpack `pack` are changed after a crash.
pub fn is_repairing(pack: &str, cx: &App) -> bool {
    InFlight::<op::Op>::is_any(cx, |op| op.pack() == pack)
}

/// Has no version fit the mods that the crash `id` is about.
#[cfg(feature = "screenshot")]
pub fn preview_lack(id: &CrashId, cx: &mut App) {
    use quadrant_core::launcher::repair::Lack;
    Crashes::global(cx).update(cx, |crashes, cx| {
        let Some(found) = crashes.found(id).cloned() else {
            return;
        };
        for repair in found.fixes.iter().filter_map(Fix::repair) {
            let outcome = offers::Outcome::Lacks(Lack::NoneForGame);
            crashes.progress.repairs.insert(repair.key(), outcome);
        }
        cx.notify();
    });
}

/// Tells the user that the last game of the instance `id`, called `name`,
/// crashed, with the reason if that is known soon.
pub fn tell(id: String, name: String, cx: &mut App) {
    let crash = CrashId::last(&id);
    let looking = Crashes::global(cx).update(cx, |crashes, cx| crashes.look(&crash, cx));
    cx.spawn(async move |cx| {
        let patience = cx.background_executor().timer(PATIENCE);
        let why = match select(looking, patience).await {
            Either::Left((found, _)) => words::headline(&found.explanation),
            Either::Right(_) => None,
        };
        cx.update(|cx| {
            let text = match why {
                Some(why) => t_with("instanceCrashedWhy", &[("name", &name), ("why", &why)]),
                None => t_with("instanceCrashed", &[("name", &name)]),
            };
            let crashed = snackbar::warning(text);
            if log_window::is_used(&id, cx) {
                // It says so itself, above the lines that this would cover.
                return snackbar::remember(cx, crashed);
            }
            let open = Action::new("openTheLog", move |window, cx| open_log(&id, window, cx));
            snackbar::put_up(cx, crashed, vec![open]);
        });
    })
    .detach();
}

/// Shows the log of the instance's last game: in the window it has of its own,
/// or else on its page.
fn open_log(id: &str, window: &mut Window, cx: &mut App) {
    if log_window::is_open(id, cx) {
        log_window::open_run(id.to_string(), LAST_RUN.to_string(), cx);
    } else {
        app::go_to_instance(id.to_string(), EntryTab::Log, window, cx);
    }
}
