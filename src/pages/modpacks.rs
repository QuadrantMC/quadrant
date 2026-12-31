//! The Apply page: the list of modpacks, or one modpack's mods. Each part is
//! a file with its own state: the list (`list`) of modpacks (`cards`, with the
//! menus of `menu` and `prism`), the account's cloud packs (`cloud`) and what
//! a pack's Details say of its copy there (`sync_panel`), the dialogs that make
//! and edit a modpack (`form`), installing one (`install`, `review`), and the
//! changes they all start (`op`).
//!
//! While the launcher is shown it is the Play page: the list is of all that can
//! be played (`entry_cards`), each with a button that plays it or puts it where
//! it is played (`main_button`, `places`), and a modpack can come from a file
//! (`import`).

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement as _, SharedString, Styled,
    Subscription, Window,
};
use quadrant_core::{
    account::quadrant_sync::Modpack,
    models::{InstalledModpack, LocalModpack},
};

#[cfg(feature = "launcher")]
use crate::{
    app,
    instances::{Instances, entries::Entry},
    launcher,
    pages::{Page, instances},
    route::Route,
};
use crate::{
    backend::Backend,
    dialog::{self, Ask},
    i18n::{self, t, t_with},
    local_packs::{LocalPacks, Watch},
    motion::{Flight, Ramp},
    ops::{Ended, InFlight},
    pages::{modpack_view::ModpackView, pack_ui::Back},
    snackbar::{self, SnackbarKind},
    theme,
};

mod cards;
mod cloud;
mod details;
#[cfg(feature = "launcher")]
mod entry_cards;
mod form;
#[cfg(feature = "launcher")]
mod import;
mod install;
mod layers;
mod list;
#[cfg(feature = "launcher")]
mod main_button;
pub(super) mod menu;
mod op;
#[cfg(feature = "launcher")]
mod places;
#[cfg(any(feature = "screenshot", feature = "perf"))]
mod preview;
mod prism;
mod review;
mod sync_panel;
#[cfg(test)]
mod tests;

use cards::OpenMods;
use cloud::CloudPack;
use details::{Origin, SharedPack};
pub use form::create;
use install::Installer;
use list::{ModpackList, Shown};
pub use op::is_installing;
use op::{Op, Outcome};
#[cfg(feature = "launcher")]
pub(super) use places::in_words;

/// A modpack of the list.
type Pack = Modpack<Arc<LocalModpack>, CloudPack>;

/// What the page shows: the list, or one modpack's mods.
enum View {
    List,
    /// A local pack's Details.
    Details {
        view: Entity<ModpackView>,
        _events: Subscription,
    },
    /// A Quadrant Share or Quadrant Sync pack, with its download.
    Shared {
        view: Entity<SharedPack>,
        _events: Subscription,
    },
    /// How an instance is played.
    #[cfg(feature = "launcher")]
    Instance {
        view: Entity<instances::Details>,
        /// The entry it is in.
        entry: Shown,
        _events: Subscription,
    },
}

impl View {
    fn element(&self, list: &Entity<ModpackList>) -> AnyElement {
        match self {
            View::List => list.clone().into_any_element(),
            View::Details { view, .. } => view.clone().into_any_element(),
            View::Shared { view, .. } => view.clone().into_any_element(),
            #[cfg(feature = "launcher")]
            View::Instance { view, .. } => view.clone().into_any_element(),
        }
    }

    /// What it is about.
    fn name(&self, cx: &App) -> Option<SharedString> {
        match self {
            View::List => None,
            View::Details { view, .. } => Some(view.read(cx).modpack().name.clone().into()),
            View::Shared { view, .. } => Some(view.read(cx).name()),
            #[cfg(feature = "launcher")]
            View::Instance { view, .. } => view.read(cx).name(cx),
        }
    }

    /// The entry of the list it was opened from. One a share code names isn't in
    /// there.
    fn card(&self, cx: &App) -> Option<Shown> {
        match self {
            View::List => None,
            View::Details { view, .. } => Some(Shown::Local(view.read(cx).modpack().name.clone())),
            View::Shared { view, .. } => {
                let id = view.read(cx).synced_as()?;
                Some(Shown::Cloud(id.to_string()))
            }
            #[cfg(feature = "launcher")]
            View::Instance { entry, .. } => Some(entry.clone()),
        }
    }
}

pub struct ModpacksPage {
    list: Entity<ModpackList>,
    installer: Entity<Installer>,
    view: View,
    /// The view the last change left, until the one there now is in its place.
    leaving: Option<View>,
    /// How far a pack's mods are over the list, or over another pack's.
    over: Ramp,
    /// A pack's mods on their way out of its card in the list, or back into it.
    /// Those without one, as a link's, come up over the list instead.
    flight: Option<Flight>,
    /// Held while the page is shown.
    watch: Option<Watch>,
    /// The syncs the cloud refused for being older, waiting for the page to be
    /// drawn, which asks about each.
    sync_conflicts: Vec<Arc<LocalModpack>>,
}

impl ModpacksPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ops = InFlight::follow(cx);
        cx.subscribe_in(&ops, window, Self::op_ended).detach();
        let installer = cx.new(Installer::new);
        let list = cx.new(|cx| ModpackList::new(installer.clone(), window, cx));
        cx.subscribe_in(
            &list,
            window,
            |this, _, open: &OpenMods, window, cx| match open {
                OpenMods::Local(modpack) => this.open_details(modpack.clone(), window, cx),
                OpenMods::Cloud(modpack, link) => {
                    let origin = Origin::Cloud(link.clone());
                    this.open_shared((**modpack).clone(), origin, window, cx);
                }
                #[cfg(feature = "launcher")]
                OpenMods::Instance(id) => this.open_instance(id.clone(), window, cx),
            },
        )
        .detach();
        cx.observe(&list, |this, _, cx| this.follow_details(cx))
            .detach();
        #[cfg(feature = "launcher")]
        {
            launcher::observe_in(window, cx, Self::follow_launcher);
            let instances = Instances::global(cx);
            cx.observe(&instances, |this, instances, cx| {
                this.follow_instance(&instances, cx)
            })
            .detach();
        }
        let prism = list.read(cx).cards.prism.clone();
        cx.observe(&prism, |this, _, cx| this.follow_details(cx))
            .detach();
        Self {
            list,
            installer,
            view: View::List,
            leaving: None,
            over: Ramp::default(),
            flight: None,
            watch: Some(LocalPacks::watch(cx)),
            sync_conflicts: Vec::new(),
        }
    }

    /// Reads what no store keeps current again as the page is shown again.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.watch = Some(LocalPacks::watch(cx));
        self.list.update(cx, |list, cx| list.revalidate(cx));
    }

    /// Once the page is hidden the folders needn't be watched for it, and an
    /// open pack's upload panel closes.
    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        self.watch = None;
        self.leaving = None;
        self.installer
            .update(cx, |installer, _| installer.drop_questions());
        if let View::Details { view, .. } = &self.view {
            view.update(cx, |view, cx| view.close_uploads(cx));
        }
    }

    /// Does what only the page can once an op ended, which has said so itself.
    fn op_ended(
        &mut self,
        _: &Entity<InFlight<Op>>,
        ended: &Ended<Op>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (&ended.op, &ended.result) {
            (_, Ok(Outcome::Shared { modpack, code })) => {
                let origin = Origin::Share(code.clone());
                self.open_shared((**modpack).clone(), origin, window, cx);
            }
            (Op::Sync { modpack, .. }, Ok(Outcome::OlderThanCloud)) => {
                self.sync_conflicts
                    .retain(|waiting| waiting.name != modpack.name);
                self.sync_conflicts.push(modpack.clone());
                cx.notify();
            }
            (Op::DeleteSynced(id), Ok(_)) => {
                if let View::Shared { view, .. } = &self.view
                    && view.read(cx).synced_as() == Some(id)
                {
                    self.show(View::List, cx);
                }
            }
            _ => {}
        }
    }

    /// Looks a share code up and shows its pack, as a Quadrant Share link
    /// does.
    pub fn import_share(&mut self, code: String, cx: &mut Context<Self>) {
        InFlight::start(Op::ResolveShare(code), cx);
    }

    /// Shows the mods of the local modpack `name`, as a link to it does. The
    /// host is asked, since the app may have just started.
    pub fn open_named(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let modpack =
            Backend::global(cx).run(cx, |host| async move { host.get_modpack(&name).await });
        cx.spawn_in(window, async move |this, cx| {
            let modpack = modpack.await;
            let _ = this.update_in(cx, |this, window, cx| match modpack {
                Ok(modpack) => this.open_details(Arc::new(modpack), window, cx),
                Err(error) => snackbar::show(cx, SnackbarKind::Error, i18n::describe(error)),
            });
        })
        .detach();
    }

    fn show(&mut self, view: View, cx: &mut Context<Self>) {
        self.installer
            .update(cx, |installer, _| installer.drop_questions());
        let left = std::mem::replace(&mut self.view, view);
        if let View::Details { view, .. } = &left {
            view.update(cx, |view, cx| view.close_uploads(cx));
        }
        if std::mem::discriminant(&left) != std::mem::discriminant(&self.view) {
            if !matches!(left, View::List) && !matches!(self.view, View::List) {
                self.over = Ramp::default();
            }
            let from_list = matches!(left, View::List);
            let pack = if from_list { &self.view } else { &left };
            let grows = from_list || matches!(self.view, View::List);
            let shown = pack.card(cx).filter(|_| grows);
            let card = self.list.update(cx, |list, cx| {
                let card = shown.and_then(|shown| list.card_of(&shown, cx));
                if !from_list {
                    list.cards.uncover();
                }
                card
            });
            // One turned back midway keeps the way it is on.
            if card.as_ref() != self.flight.as_ref().map(Flight::card) {
                self.flight = card.map(Flight::out_of);
            }
            self.leaving = Some(left);
        }
        cx.notify();
    }

    /// What the title bar names while a pack's mods are open: the pack.
    pub fn title(&self, cx: &App) -> Option<SharedString> {
        self.view.name(cx)
    }

    /// Goes back from a pack's mods to the list; false when already there.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if matches!(self.view, View::List) {
            return false;
        }
        self.show(View::List, cx);
        true
    }

    /// Focuses the active view's search box (mod search in Details/Shared, or
    /// modpack search on the list).
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.view {
            View::List => self
                .list
                .update(cx, |list, cx| list.focus_search(window, cx)),
            View::Details { view, .. } => {
                view.update(cx, |view, cx| view.focus_search(window, cx));
            }
            View::Shared { view, .. } => {
                view.update(cx, |view, cx| view.focus_search(window, cx));
            }
            #[cfg(feature = "launcher")]
            View::Instance { .. } => {}
        }
    }

    /// Has open Details say where else their pack is now.
    fn follow_details(&mut self, cx: &mut Context<Self>) {
        if let View::Details { view, .. } = &self.view {
            let name = view.read(cx).modpack().name.clone();
            let elsewhere = self.list.update(cx, |list, cx| list.elsewhere(&name, cx));
            view.update(cx, |view, cx| view.show_elsewhere(elsewhere, cx));
        }
    }

    pub fn open_details(
        &mut self,
        modpack: Arc<LocalModpack>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let elsewhere = self
            .list
            .update(cx, |list, cx| list.elsewhere(&modpack.name, cx));
        let view = cx.new(|cx| ModpackView::new(modpack, Some(elsewhere), window, cx));
        let events = cx.subscribe(&view, |this, _, _: &Back, cx| this.show(View::List, cx));
        self.show(
            View::Details {
                view,
                _events: events,
            },
            cx,
        );
    }

    fn open_shared(
        &mut self,
        modpack: InstalledModpack,
        origin: Origin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sync_panel = match &origin {
            Origin::Cloud(link) => Some(
                self.list
                    .update(cx, |list, cx| list.sync_panel(&link.modpack_id, None, cx)),
            ),
            Origin::Share(_) => None,
        };
        let installer = self.installer.clone();
        let view = cx.new(|cx| SharedPack::new(modpack, origin, sync_panel, installer, window, cx));
        let events = cx.subscribe(&view, |this, _, _: &Back, cx| this.show(View::List, cx));
        self.show(
            View::Shared {
                view,
                _events: events,
            },
            cx,
        );
    }

    /// Shows how the instance with this id is played.
    #[cfg(feature = "launcher")]
    pub fn open_instance(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let instances = Instances::global(cx);
        let entries = instances.read(cx).entries().iter();
        let owner = entries.filter_map(|entry| match entry {
            Entry::Pack(entry) if entry.owns && entry.plays.as_ref() == Some(&id) => {
                Some(Shown::Local(entry.pack.clone()))
            }
            _ => None,
        });
        let entry = owner.last().unwrap_or_else(|| Shown::Own(id.clone()));
        let view = cx.new(|cx| instances::Details::new(id, window, cx));
        let events = cx.subscribe(&view, |this, _, _: &instances::Back, cx| {
            this.show(View::List, cx)
        });
        self.show(
            View::Instance {
                view,
                entry,
                _events: events,
            },
            cx,
        );
    }

    /// Shows a tab of the open instance.
    #[cfg(all(feature = "launcher", any(test, feature = "screenshot")))]
    pub fn preview_tab(&mut self, tab: instances::Tab, cx: &mut Context<Self>) {
        if let View::Instance { view, .. } = &self.view {
            view.update(cx, |view, cx| view.show_tab(tab, cx));
        }
    }

    /// Closes the page of an instance that is gone. One that was made just now
    /// may not be known yet.
    #[cfg(feature = "launcher")]
    fn follow_instance(&mut self, instances: &Entity<Instances>, cx: &mut Context<Self>) {
        if let View::Instance { view, .. } = &self.view {
            let (instances, view) = (instances.read(cx), view.read(cx));
            let is_gone = instances.is_ready() && instances.get(view.id()).is_none();
            if is_gone && view.was_seen() {
                self.drop_view(cx);
            }
        }
    }

    /// Without the launcher no instance has a page. The rest stays as it is.
    #[cfg(feature = "launcher")]
    fn follow_launcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list
            .update(cx, |list, cx| list.follow_launcher(window, cx));
        if matches!(self.view, View::Instance { .. }) && !launcher::is_shown(cx) {
            self.drop_view(cx);
        }
        if matches!(self.leaving, Some(View::Instance { .. })) {
            self.leaving = None;
            self.flight = None;
        }
        cx.notify();
    }

    /// Is at the list at once, since there is nothing left that could go back
    /// into it.
    #[cfg(feature = "launcher")]
    fn drop_view(&mut self, cx: &mut Context<Self>) {
        self.view = View::List;
        self.leaving = None;
        self.flight = None;
        self.over = Ramp::default();
        cx.notify();
    }

    /// Asks whether to sync anyway when the cloud copy is newer than this one.
    pub fn confirm_sync_anyway(
        &mut self,
        modpack: Arc<LocalModpack>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = t_with("cloudSyncNewerQuestionText", &[("name", &modpack.name)]);
        Ask::new(t("cloudSyncNewerQuestion"), t("syncAnyway")).open(
            dialog::text(text),
            move |_, cx| {
                let op = Op::Sync {
                    modpack,
                    overwrite: true,
                };
                InFlight::start(op, cx);
            },
            window,
            cx,
        );
    }
}

/// Has the window's page do something, such as open what a dialog made.
#[cfg(feature = "launcher")]
pub(super) fn in_page(
    window: &mut Window,
    cx: &mut App,
    act: impl FnOnce(&mut ModpacksPage, &mut Window, &mut Context<ModpacksPage>) + 'static,
) {
    // The app may be what is updated now.
    window.defer(cx, move |window, cx| {
        let Some(app) = app::in_window(window, cx) else {
            return;
        };
        app.update(cx, |app, cx| {
            if let Page::Modpacks(page) = app.page(Route::Modpacks, window, cx) {
                page.update(cx, |page, cx| act(page, window, cx));
            }
        });
    });
}

/// The look of a text field or select: an `h-10` slate-700 pill.
fn pill<E: Styled>(control: E) -> E {
    theme::field(control.h_10().rounded(theme::radius_pill()))
}
