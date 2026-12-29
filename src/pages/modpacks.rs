//! The Apply page: the list of modpacks, or one modpack's mods. Each part is
//! a file with its own state: the list (`list`) of modpacks (`cards`, with the
//! menus of `menu` and `prism`), the account's cloud packs (`cloud`) and what
//! a pack's Details say of its copy there (`sync_panel`), the dialogs that make
//! and edit a modpack (`form`), installing one (`install`, `review`), and the
//! changes they all start (`op`).

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, SharedString, Styled, Subscription, Window,
    div, prelude::FluentBuilder as _,
};
use quadrant_core::{
    account::quadrant_sync::Modpack,
    models::{InstalledModpack, LocalModpack},
};

use crate::{
    backend::Backend,
    dialog::{self, Ask},
    i18n::{self, t, t_with},
    local_packs::{LocalPacks, Watch},
    motion::{FADE, GROW, Grown, PART, Ramp},
    ops::{Ended, InFlight},
    pages::{mod_cards::PackView as _, modpack_view::ModpackView, pack_ui::Back},
    snackbar::{self, SnackbarKind},
    theme,
};

mod cards;
mod cloud;
mod details;
mod form;
mod install;
mod list;
pub(super) mod menu;
mod op;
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
}

impl View {
    fn element(&self, list: &Entity<ModpackList>) -> AnyElement {
        match self {
            View::List => list.clone().into_any_element(),
            View::Details { view, .. } => view.clone().into_any_element(),
            View::Shared { view, .. } => view.clone().into_any_element(),
        }
    }

    /// The pack whose mods it shows.
    fn pack(&self, cx: &App) -> Option<SharedString> {
        match self {
            View::List => None,
            View::Details { view, .. } => Some(view.read(cx).modpack().name.clone().into()),
            View::Shared { view, .. } => Some(view.read(cx).name()),
        }
    }

    /// The pack in the list it was opened from. One a share code names isn't in
    /// there.
    fn card(&self, cx: &App) -> Option<Shown> {
        match self {
            View::List => None,
            View::Details { view, .. } => Some(Shown::Local(view.read(cx).modpack().name.clone())),
            View::Shared { view, .. } => {
                let id = view.read(cx).synced_as()?;
                Some(Shown::Cloud(id.to_string()))
            }
        }
    }

    /// Whether the bar with the pack's name, which grows out of its card, is on
    /// screen.
    fn shows_header(&self, cx: &App) -> bool {
        match self {
            View::List => false,
            View::Details { view, .. } => view.read(cx).mod_cards().shows_header(),
            View::Shared { view, .. } => view.read(cx).mod_cards().shows_header(),
        }
    }

    fn grow(&self, grown: Grown, cx: &mut App) {
        match self {
            View::List => {}
            View::Details { view, .. } => view.update(cx, |view, _| view.grow(grown)),
            View::Shared { view, .. } => view.update(cx, |view, _| view.grow(grown)),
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
    /// The card in the list that a pack's mods grow out of or shrink back into.
    /// Those without one, as a link's, come up over the list instead.
    card: Option<Bounds<Pixels>>,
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
            },
        )
        .detach();
        cx.observe(&list, |this, _, cx| this.follow_details(cx))
            .detach();
        let prism = list.read(cx).cards.prism.clone();
        cx.observe(&prism, |this, _, cx| this.follow_details(cx))
            .detach();
        Self {
            list,
            installer,
            view: View::List,
            leaving: None,
            over: Ramp::default(),
            card: None,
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
            let grows = from_list || matches!(self.view, View::List) && left.shows_header(cx);
            let shown = pack.card(cx).filter(|_| grows);
            self.card = self.list.update(cx, |list, cx| {
                let card = shown.and_then(|shown| list.card_of(&shown, cx));
                if !from_list {
                    list.cards.uncover();
                }
                card
            });
            self.leaving = Some(left);
        }
        cx.notify();
    }

    /// What the title bar names while a pack's mods are open: the pack.
    pub fn title(&self, cx: &App) -> Option<SharedString> {
        self.view.pack(cx)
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

/// The look of a text field or select: an `h-10` slate-700 pill.
fn pill<E: Styled>(control: E) -> E {
    theme::field(control.h_10().rounded(theme::radius_pill()))
}

impl Render for ModpacksPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for modpack in self.sync_conflicts.drain(..) {
            let page = cx.entity();
            window.defer(cx, move |window, cx| {
                page.update(cx, |page, cx| page.confirm_sync_anyway(modpack, window, cx))
            });
        }
        // A pack's mods grow out of its card over the list and shrink back into
        // it, and turn back wherever they are.
        let to_list = matches!(self.view, View::List);
        let play = if self.card.is_some() { GROW } else { PART };
        let share = self.over.toward(!to_list, play, window, cx);
        if !self.over.moving() {
            self.leaving = None;
        }
        let pack = match &self.leaving {
            Some(leaving) if to_list => leaving,
            _ => &self.view,
        };
        // By now the card may be elsewhere in the list, or off screen.
        if self.card.is_some() && self.leaving.is_some() && self.list.read(cx).cards.were_drawn() {
            let shown = pack.card(cx);
            self.card = self.list.update(cx, |list, cx| {
                shown.and_then(|shown| list.card_of(&shown, cx))
            });
        }
        let grown = match self.card.filter(|_| self.leaving.is_some()) {
            Some(card) => Grown::out_of(card, share),
            None => Grown::THERE,
        };
        pack.grow(grown, cx);
        let current = self.view.element(&self.list);
        let Some(leaving) = &self.leaving else {
            return current;
        };
        let leaving = leaving.element(&self.list);
        let (under, over) = match to_list {
            true => (current, leaving),
            false => (leaving, current),
        };
        let layer = || div().absolute().inset_0();
        // Hides what is under. Without a color that could, that fades instead.
        let cover = theme::page_cover();
        let covers = layer()
            .occlude()
            .when_some(cover, |this, cover| this.bg(cover));
        let place = match self.card {
            Some(_) => GROW.at(1.),
            None => PART.at(share),
        };
        div()
            .size_full()
            .relative()
            .child(
                layer()
                    .when(cover.is_none(), |this| this.opacity(1. - share.min(1.)))
                    .child(under),
            )
            .child(FADE.at(share).reachable(!to_list).apply(covers))
            .child(place.reachable(!to_list).apply(layer().child(over)))
            .into_any_element()
    }
}
