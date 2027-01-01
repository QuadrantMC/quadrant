//! The Apply page: the list of modpacks, or one modpack's mods. Each part is
//! a file with its own state: the list (`list`) of modpacks (`cards`, with the
//! menus of `menu` and `prism`), the account's cloud packs (`cloud`) and what
//! a pack's Details say of its copy there (`sync_panel`), the dialogs that make
//! and edit a modpack (`form`), the server it is for (`server`), installing one
//! (`install`, `review`), and the changes they all start (`op`). A modpack goes
//! to another version in `moving`, and is compared with another one in `compare`.
//! The Manage tab of its page has all of that in one place (`manage`).
//!
//! While the launcher is shown it is the Play page: the list is of all that can
//! be played (`entry_cards`), each with a button that plays it or puts it where
//! it is played (`main_button`, `places`) and a page of its own (`entry`), and a
//! modpack can come from a file (`import`).

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement as _, SharedString, Styled,
    Subscription, Window,
};
use quadrant_core::{
    account::quadrant_sync::Modpack,
    models::{InstalledModpack, LocalModpack, search_for},
};

#[cfg(feature = "launcher")]
use crate::launcher;
use crate::{
    app,
    backend::Backend,
    dialog::{self, Ask},
    i18n::{self, t, t_with},
    local_packs::{LocalPacks, Watch},
    motion::{Flight, Ramp},
    ops::{Ended, InFlight},
    pages::{
        Page, Target,
        entry_tabs::mods::ModsTab,
        modpack_view::ModpackView,
        pack_ui::{Back, Gone},
    },
    route::Route,
    snackbar::{self, SnackbarKind},
    theme,
};

mod cards;
mod cloud;
pub mod compare;
mod details;
mod duplicate;
#[cfg(feature = "launcher")]
mod entry;
#[cfg(feature = "launcher")]
mod entry_cards;
mod form;
mod groups;
mod install;
mod layers;
mod list;
mod look;
#[cfg(feature = "launcher")]
mod main_button;
pub mod manage;
pub(super) mod menu;
pub mod moving;
mod op;
mod order_menu;
#[cfg(feature = "launcher")]
mod places;
#[cfg(any(feature = "screenshot", feature = "perf"))]
mod preview;
mod prism;
pub mod review;
#[cfg(feature = "launcher")]
mod server;
#[cfg(feature = "launcher")]
mod starts;
pub mod sync_panel;
#[cfg(test)]
pub(super) mod tests;

use cards::OpenMods;
pub(super) use cloud::CloudList;
use cloud::CloudPack;
use details::{Origin, SharedPack};
#[cfg(feature = "launcher")]
use entry::EntryPage;
#[cfg(feature = "launcher")]
pub use entry::Tab;
pub use form::create;
use install::Installer;
use list::{ModpackList, Shown};
pub(super) use op::Op;
use op::Outcome;
pub use op::{is_installing, is_moving};
#[cfg(feature = "launcher")]
pub use places::in_words;
#[cfg(all(feature = "launcher", feature = "screenshot"))]
pub use preview::Dialog as ListDialog;

/// A modpack of the list.
type Pack = Modpack<Arc<LocalModpack>, CloudPack>;

/// What the page shows: the list, or one modpack's mods.
enum View {
    List,
    /// A local pack's Details.
    Details {
        view: Entity<ModpackView>,
        _events: [Subscription; 2],
    },
    /// A Quadrant Share or Quadrant Sync pack, with its download.
    Shared {
        view: Entity<SharedPack>,
        _events: Subscription,
    },
    /// The page of an entry, while the launcher is shown.
    #[cfg(feature = "launcher")]
    Entry {
        view: Entity<EntryPage>,
        _events: [Subscription; 2],
    },
}

impl View {
    fn element(&self, list: &Entity<ModpackList>) -> AnyElement {
        match self {
            View::List => list.clone().into_any_element(),
            View::Details { view, .. } => view.clone().into_any_element(),
            View::Shared { view, .. } => view.clone().into_any_element(),
            #[cfg(feature = "launcher")]
            View::Entry { view, .. } => view.clone().into_any_element(),
        }
    }

    /// What it is about.
    fn name(&self, cx: &App) -> Option<SharedString> {
        match self {
            View::List => None,
            View::Details { view, .. } => Some(view.read(cx).modpack().name.clone().into()),
            View::Shared { view, .. } => Some(view.read(cx).name()),
            #[cfg(feature = "launcher")]
            View::Entry { view, .. } => view.read(cx).name(),
        }
    }

    /// The view of a local pack's mods, if that is what it is about.
    fn mods(&self, cx: &App) -> Option<Entity<ModsTab>> {
        match self {
            View::Details { view, .. } => Some(view.read(cx).mods().clone()),
            #[cfg(feature = "launcher")]
            View::Entry { view, .. } => view.read(cx).mods().cloned(),
            View::List | View::Shared { .. } => None,
        }
    }

    /// It isn't seen any more.
    fn hidden(&self, cx: &mut App) {
        match self {
            View::List | View::Shared { .. } => {}
            View::Details { view, .. } => view.update(cx, |view, cx| view.hidden(cx)),
            #[cfg(feature = "launcher")]
            View::Entry { view, .. } => view.update(cx, |view, cx| view.hidden(cx)),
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
            View::Entry { view, .. } => Some(view.read(cx).shown()),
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
    /// A press on the list opened what is shown, and the next one is a new press.
    /// The rest of a double click isn't for what came under the mouse.
    opened_by_press: bool,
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
        cx.subscribe_in(&list, window, |this, _, open: &OpenMods, window, cx| {
            this.opened_by_press = true;
            match open {
                OpenMods::Local(modpack) => this.open_details(modpack.clone(), window, cx),
                OpenMods::Cloud(modpack, link) => {
                    let origin = Origin::Cloud(link.clone());
                    this.open_shared((**modpack).clone(), origin, window, cx);
                }
                #[cfg(feature = "launcher")]
                OpenMods::Entry(shown, tab) => this.open_entry(shown.clone(), *tab, window, cx),
            }
        })
        .detach();
        cx.observe(&list, |this, _, cx| this.follow_details(cx))
            .detach();
        #[cfg(feature = "launcher")]
        launcher::observe_in(window, cx, Self::follow_launcher);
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
            opened_by_press: false,
            watch: Some(LocalPacks::watch(cx)),
            sync_conflicts: Vec::new(),
        }
    }

    /// Reads what no store keeps current again as the page is shown again.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.watch = Some(LocalPacks::watch(cx));
        self.list.update(cx, |list, cx| list.revalidate(cx));
        #[cfg(feature = "launcher")]
        if let View::Entry { view, .. } = &self.view {
            view.update(cx, |view, cx| view.revalidate(cx));
        }
    }

    /// Once the page is hidden the folders needn't be watched for it, and an
    /// open pack's upload panel closes.
    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        self.watch = None;
        self.leaving = None;
        self.installer
            .update(cx, |installer, _| installer.drop_questions());
        self.view.hidden(cx);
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
        left.hidden(cx);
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

    /// What files that are dropped on the page are for: what is open, if it is
    /// on this computer.
    pub fn target(&self, cx: &mut App) -> Option<Target> {
        let name = match self.view.card(cx)? {
            Shown::Local(name) => name,
            #[cfg(feature = "launcher")]
            Shown::Own(id) => return Some(Target::of_instance(&id, cx)),
            Shown::Cloud(_) => return None,
        };
        let packs = LocalPacks::global(cx);
        let is_here = packs.read(cx).named(&name).is_some();
        is_here.then(|| Target::of_modpack(&name, cx))
    }

    /// Goes back from a pack's mods to the list; false when already there.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if matches!(self.view, View::List) {
            return false;
        }
        let was_inside = match &self.view {
            #[cfg(feature = "launcher")]
            View::Entry { view, .. } => view.update(cx, |view, cx| view.back(cx)),
            View::Details { view, .. } => view.update(cx, |view, cx| view.back(cx)),
            View::List | View::Shared { .. } => false,
        };
        if !was_inside {
            self.show(View::List, cx);
        }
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
            View::Entry { view, .. } => {
                view.update(cx, |view, cx| view.focus_search(window, cx));
            }
        }
    }

    /// Has a pack's open mods say where else it is now.
    fn follow_details(&mut self, cx: &mut Context<Self>) {
        let Some(mods) = self.view.mods(cx) else {
            return;
        };
        let name = mods.read(cx).modpack().to_string();
        let elsewhere = self.list.update(cx, |list, cx| list.elsewhere(&name, cx));
        match &self.view {
            View::Details { view, .. } => {
                view.update(cx, |view, cx| view.show_elsewhere(elsewhere, cx));
            }
            _ => mods.update(cx, |mods, cx| {
                mods.show_sync_panel(elsewhere.sync_panel, cx);
            }),
        }
    }

    /// Shows the mods of `modpack`, on its page while the launcher is shown.
    pub fn open_details(
        &mut self,
        modpack: Arc<LocalModpack>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(feature = "launcher")]
        if launcher::is_shown(cx) {
            return self.open_pack(modpack, Tab::Mods, window, cx);
        }
        let elsewhere = self
            .list
            .update(cx, |list, cx| list.elsewhere(&modpack.name, cx));
        let view = cx.new(|cx| ModpackView::new(modpack, Some(elsewhere), window, cx));
        self.show(Self::details_view(view, cx), cx);
    }

    fn details_view(view: Entity<ModpackView>, cx: &mut Context<Self>) -> View {
        let events = [
            cx.subscribe(&view, |this, _, _: &Back, cx| this.show(View::List, cx)),
            cx.subscribe(&view, |this, _, _: &Gone, cx| this.drop_view(cx)),
        ];
        View::Details {
            view,
            _events: events,
        }
    }

    /// Is at the list at once, since there is nothing left that could go back
    /// into it.
    fn drop_view(&mut self, cx: &mut Context<Self>) {
        self.view.hidden(cx);
        self.view = View::List;
        self.leaving = None;
        self.flight = None;
        self.over = Ramp::default();
        cx.notify();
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

/// Shows the modpacks that have `tag`, wherever the press on it was.
pub(super) fn find_tag(tag: &str, window: &mut Window, cx: &mut App) {
    let found = SharedString::from(search_for(tag));
    app::go_to(Route::Modpacks, window, cx);
    in_page(window, cx, move |page, window, cx| {
        page.show(View::List, cx);
        page.list
            .update(cx, |list, cx| list.find(found, window, cx));
    });
}

/// Has the window's page do something, such as open what a dialog made.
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
