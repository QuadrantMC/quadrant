//! The mods, resource packs and shaders of a modpack, a row each: turning them on
//! and off, updating, deleting, and what else there is to do with one.
//!
//! The view shows its modpack as [`LocalPacks`] has it. A press on a switch
//! first asks the host what the mods need of each other, and meanwhile the row
//! already shows where it goes ([`Switching`]).
//!
//! All of the page scrolls: its head, which the page gives with
//! [`ModsTab::set_top`], and the bar are the first parts of the list. While the
//! bar is needed for the rows, it stays at the top of the screen
//! ([`ModsTab::holds_bar`]).
//!
//! Its page watches the modpacks while it is shown.

use std::{cell::Cell, collections::HashMap, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, ScrollEvent,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, list,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    input::{InputEvent, InputState},
    scroll::ScrollableElement as _,
};
use quadrant_core::{
    events::{HostEvent, ModStage},
    models::LocalModpack,
    modpacks::{
        items::{PackItem, RulesChange},
        needs::PackNeeds,
    },
};
use quadrant_host::AbsentIn;

use crate::{
    backend::Backend,
    events::HostEvents,
    i18n::{describe, t},
    installs::{Installs, ModOp},
    loadable::Reload,
    local_packs::LocalPacks,
    mod_catalog::ModCatalog,
    motion::{Coming, PART},
    ops::{Ended, InFlight},
    pages::{
        content_words, is_installing, mod_grid::HintedList, mod_uploads::UnknownModUploads, pack_ui,
    },
    prefs::Prefs,
    session::Session,
    snackbar::{self, SnackbarKind},
};

mod ask;
mod changelog;
mod menu;
mod op;
#[cfg(feature = "screenshot")]
mod preview;
mod rows;
mod text;
mod toolbar;
mod unlisted;
mod updates;
mod versions;

#[cfg(test)]
mod tests;

#[cfg(feature = "screenshot")]
pub use preview::Press;

use op::{Change, PackOp};
use rows::{ModRow, Part};
use unlisted::Unlisted;
use updates::Updates;

/// About one row, for the scrollbar until rows are measured.
const ROW_HINT: Pixels = px(80.);
/// Over the bar while it stays at the top of the screen.
const OVER_BAR: gpui::Rems = rems(1.);

/// What the tab shows.
enum Shown {
    Mods,
    Updates,
    /// The unlisted jars, to upload them to Quadrant.
    Uploads,
}

/// What last came into the list.
#[derive(Clone, Copy, PartialEq)]
enum New {
    Mods,
    Updates,
}

/// The switches that were pressed, until the modpack says the same.
#[derive(Default)]
struct Switching(Vec<Turn>);

struct Turn {
    items: Vec<PackItem>,
    on: bool,
    /// Whether it was done. The modpack is read again then.
    is_done: bool,
}

impl Switching {
    fn goes(&self, item: &PackItem) -> Option<bool> {
        let mut turns = self.0.iter().rev();
        turns
            .find(|turn| turn.items.contains(item))
            .map(|turn| turn.on)
    }

    fn drop_turn(&mut self, items: &[PackItem]) {
        self.0.retain(|turn| turn.items != items);
    }
}

pub struct ModsTab {
    /// The modpack's name.
    name: String,
    /// None before the modpacks are read, and once this one is gone.
    pack: Option<Arc<LocalModpack>>,
    shown: Shown,
    rows: Vec<ModRow>,
    /// The modpack or what is known of its mods changed since `rows` were made.
    stale: bool,
    /// What the jars say, once they are read.
    needs: Option<Rc<PackNeeds>>,
    reading_needs: Reload,
    /// How many files the modpack asks for that only its player can download.
    missing: usize,
    reading_missing: Reload,
    /// The head of the page that the tab is on.
    top: Option<AnyView>,
    /// The games that use files of the player's own instead of the modpack's
    /// resource packs and shaders.
    absent: Vec<AbsentIn>,
    reading_absent: Reload,
    /// The instance that has the modpack, and whether it is at rest.
    #[cfg(feature = "launcher")]
    player: Option<(String, bool)>,
    /// What can be done with the modpack's copy in Quadrant Sync.
    sync_panel: Option<AnyView>,
    search: Entity<InputState>,
    /// What is ticked, while several are being selected.
    selection: Option<Vec<PackItem>>,
    switching: Switching,
    updates: Updates,
    unlisted: Unlisted,
    uploads: Option<Entity<UnknownModUploads>>,
    ops: Entity<InFlight<PackOp>>,
    installs: Entity<Installs>,
    session: Entity<Session>,
    #[cfg(feature = "launcher")]
    instances: Entity<crate::instances::Instances>,
    /// How far the updates among [`PackOp`]s are, in percent, by project id.
    progress: HashMap<String, u8>,
    list: HintedList,
    parts: Vec<Part>,
    /// How high the bar was drawn last.
    bar_height: Rc<Cell<Pixels>>,
    /// Whether other rows were asked for, which are shown from the first on.
    has_other_rows: bool,
    /// Whether the bar is at the top of the screen and not among the parts.
    bar_is_held: bool,
    coming: Coming<New>,
}

impl ModsTab {
    /// The mods of the modpack `name`, for as long as it has that name.
    pub fn new(name: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).clean_on_escape());
        cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.has_other_rows = true;
                cx.notify();
            }
        })
        .detach();
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            this.name_search(window, cx);
        })
        .detach();
        let packs = LocalPacks::global(cx);
        cx.observe_in(&packs, window, |this, _, window, cx| {
            this.take_pack(window, cx);
        })
        .detach();
        let catalog = ModCatalog::global(cx);
        cx.observe(&catalog, |this, _, cx| {
            this.stale = true;
            cx.notify();
        })
        .detach();
        let ops = InFlight::<PackOp>::follow(cx);
        cx.subscribe(&ops, Self::pack_op_ended).detach();
        let mod_ops = InFlight::<ModOp>::follow(cx);
        cx.subscribe(&mod_ops, |this, _, ended: &Ended<ModOp>, cx| {
            if ended.op.modpack() == Some(&this.name) && ended.result.is_ok() {
                this.unlisted.settle(&ended.op);
                this.count_missing(cx);
            }
        })
        .detach();
        let installs = Installs::global(cx);
        cx.observe(&installs, |_, _, cx| cx.notify()).detach();
        let session = Session::global(cx);
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        #[cfg(feature = "launcher")]
        let instances = crate::instances::Instances::global(cx);
        #[cfg(feature = "launcher")]
        cx.observe(&instances, |this, _, cx| {
            this.follow_player(cx);
            cx.notify();
        })
        .detach();
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            let HostEvent::ModProgress(progress) = event else {
                return;
            };
            if progress.modpack.as_ref() == Some(&this.name) && progress.stage == ModStage::Download
            {
                let percent = progress.progress.percent();
                let before = this.progress.insert(progress.mod_id.clone(), percent);
                if before != Some(percent) && this.ops.read(cx).any(|op| op.modpack == this.name) {
                    cx.notify();
                }
            }
        })
        .detach();
        let mut coming = Coming::default();
        coming.come(New::Mods, PART);
        let mut tab = Self {
            pack: None,
            shown: Shown::Mods,
            rows: Vec::new(),
            stale: true,
            needs: None,
            reading_needs: Reload::default(),
            missing: 0,
            reading_missing: Reload::default(),
            top: None,
            absent: Vec::new(),
            reading_absent: Reload::default(),
            #[cfg(feature = "launcher")]
            player: None,
            sync_panel: None,
            search,
            selection: None,
            switching: Switching::default(),
            updates: Updates::new(cx),
            unlisted: Unlisted::default(),
            uploads: None,
            ops,
            installs,
            session,
            #[cfg(feature = "launcher")]
            instances,
            progress: HashMap::new(),
            list: HintedList::new(ROW_HINT),
            parts: Vec::new(),
            bar_height: Rc::default(),
            has_other_rows: false,
            bar_is_held: false,
            coming,
            name,
        };
        tab.name_search(window, cx);
        tab.take_pack(window, cx);
        tab.read_update_settings(cx);
        tab
    }

    pub fn modpack(&self) -> &str {
        &self.name
    }

    /// Takes the modpack as it is now.
    fn take_pack(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let packs = LocalPacks::global(cx);
        let pack = packs.read(cx).named(&self.name).cloned();
        let same = match (&pack, &self.pack) {
            (Some(new), Some(old)) => Arc::ptr_eq(new, old),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.switching.0.retain(|turn| !turn.is_done);
        let had_packs = self.has_packs();
        self.pack = pack;
        if self.has_packs() != had_packs {
            self.name_search(window, cx);
        }
        self.stale = true;
        if let Some(pack) = &self.pack {
            if let Some(selection) = &mut self.selection {
                selection.retain(|item| rows::has(pack, item));
            }
            if pack.mods.is_empty() && pack.unlisted.is_empty() {
                self.selection = None;
            }
            self.updates.keep_due(pack);
            self.unlisted.keep_there(pack);
            let entries = pack.mods.iter();
            let projects: Vec<_> = entries
                .map(quadrant_core::providers::Project::from)
                .collect();
            ModCatalog::global(cx).update(cx, |catalog, cx| catalog.want(&projects, cx));
        }
        if matches!(self.shown, Shown::Updates) && self.updates.is_through() {
            self.show(Shown::Mods, cx);
        }
        self.read_needs(cx);
        self.count_missing(cx);
        #[cfg(feature = "launcher")]
        self.follow_player(cx);
        self.read_absent(cx);
        cx.notify();
    }

    /// Whether it has resource packs or shaders, so that it isn't only about
    /// mods.
    fn has_packs(&self) -> bool {
        self.pack.as_deref().is_some_and(content_words::holds_packs)
    }

    /// Whether all of `items` are mods.
    fn only_mods(&self, items: &[PackItem]) -> bool {
        let mut rows = items.iter().filter_map(|item| self.row(item));
        rows.all(|row| row.kind.is_none())
    }

    fn search_name(&self) -> SharedString {
        t(if self.has_packs() {
            "findInModpack"
        } else {
            "findMod"
        })
    }

    fn name_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.search_name();
        self.search.update(cx, |search, cx| {
            search.set_placeholder(name, window, cx);
        });
    }

    fn while_playing(&self) -> &'static str {
        if self.has_packs() {
            "filesWhilePlaying"
        } else {
            "modsWhilePlaying"
        }
    }

    /// Reads what its games don't have again once another game has the modpack, or
    /// its game has ended.
    #[cfg(feature = "launcher")]
    fn follow_player(&mut self, cx: &mut Context<Self>) {
        let instances = self.instances.read(cx);
        let player = instances.played_with(&self.name).map(|info| {
            let is_idle = info.state == quadrant_host::launcher::InstanceState::Idle;
            (info.instance.id().to_string(), is_idle)
        });
        if player != self.player {
            self.player = player;
            self.read_absent(cx);
        }
    }

    fn read_absent(&mut self, cx: &mut Context<Self>) {
        if !self.has_packs() {
            self.absent.clear();
            return;
        }
        if !self.reading_absent.ask() {
            return;
        }
        let name = self.name.clone();
        let task =
            Backend::global(cx).run(cx, |host| async move { host.absent_content(&name).await });
        self.reading_absent.start(cx.spawn(async move |this, cx| {
            let absent = task.await;
            let _ = this.update(cx, |this, cx| {
                match absent {
                    Ok(absent) => {
                        if this.absent != absent {
                            this.absent = absent;
                            cx.notify();
                        }
                    }
                    Err(error) => {
                        log::warn!("Couldn't compare a modpack with its games: {error:#}")
                    }
                }
                if this.reading_absent.landed() {
                    this.read_absent(cx);
                }
            });
        }));
    }

    /// Reads what the jars say, for their versions.
    fn read_needs(&mut self, cx: &mut Context<Self>) {
        if self.pack.is_none() || !self.reading_needs.ask() {
            return;
        }
        let name = self.name.clone();
        let task = Backend::global(cx).run(cx, |host| async move { host.mod_needs(&name).await });
        self.reading_needs.start(cx.spawn(async move |this, cx| {
            let read = task.await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok(needs) => {
                        this.needs = Some(Rc::new(needs));
                        this.stale = true;
                        cx.notify();
                    }
                    Err(error) => log::warn!("Couldn't read the jars of a modpack: {error:#}"),
                }
                if this.reading_needs.landed() {
                    this.read_needs(cx);
                }
            });
        }));
    }

    fn count_missing(&mut self, cx: &mut Context<Self>) {
        if self.pack.is_none() || !self.reading_missing.ask() {
            return;
        }
        let name = self.name.clone();
        let task =
            Backend::global(cx).run(cx, |host| async move { host.count_missing_files(&name) });
        self.reading_missing.start(cx.spawn(async move |this, cx| {
            let count = task.await;
            let _ = this.update(cx, |this, cx| {
                match count {
                    Ok(count) if count != this.missing => {
                        this.missing = count;
                        cx.notify();
                    }
                    Ok(_) => {}
                    Err(error) => log::warn!("Couldn't count the missing files: {error:#}"),
                }
                if this.reading_missing.landed() {
                    this.count_missing(cx);
                }
            });
        }));
    }

    fn pack_op_ended(
        &mut self,
        _: Entity<InFlight<PackOp>>,
        ended: &Ended<PackOp>,
        cx: &mut Context<Self>,
    ) {
        if ended.op.modpack != self.name {
            return;
        }
        match (&ended.op.change, &ended.result) {
            (Change::Switch(_), Ok(_)) => {
                for turn in &mut self.switching.0 {
                    turn.is_done |= turn.items == ended.op.items;
                }
            }
            (Change::Switch(_), Err(_)) => self.switching.drop_turn(&ended.op.items),
            (Change::Update(_), result) => {
                self.progress.clear();
                if result.is_ok() {
                    self.updates.installed();
                }
            }
            // What is offered depends on them.
            (Change::Rules(_), Ok(_)) if self.updates.were_checked() => {
                self.check(Some(ended.op.items.clone()), cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Has `top` scroll away over the mods.
    pub fn set_top(&mut self, top: AnyView, cx: &mut Context<Self>) {
        if self.top.as_ref() != Some(&top) {
            self.top = Some(top);
            cx.notify();
        }
    }

    /// The list, for the page to have its head where the tab before had it.
    #[cfg(feature = "launcher")]
    pub fn list(&mut self) -> &mut HintedList {
        &mut self.list
    }

    /// Has all but the head come in, as another tab was shown until now.
    #[cfg(feature = "launcher")]
    pub fn come_in(&mut self) {
        self.coming.come(self.newest(), PART);
    }

    /// Shows what can be done with the modpack's copy in Quadrant Sync, above
    /// the mods.
    pub fn show_sync_panel(&mut self, panel: Option<AnyView>, cx: &mut Context<Self>) {
        if self.sync_panel != panel {
            self.sync_panel = panel;
            cx.notify();
        }
    }

    /// Whether it shows something that is more than the list of mods, with a
    /// way back of its own.
    pub fn is_inside(&self) -> bool {
        !matches!(self.shown, Shown::Mods)
    }

    /// Leaves the updates, the uploads or the selection. Answers whether there
    /// was something to leave.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if self.is_inside() {
            self.show(Shown::Mods, cx);
            return true;
        }
        let selecting = self.selection.take().is_some();
        if selecting {
            cx.notify();
        }
        selecting
    }

    /// Once the tab is hidden: an open upload panel stops after the file it is
    /// at.
    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        if matches!(self.shown, Shown::Uploads) {
            self.show(Shown::Mods, cx);
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_inside() && !self.rows.is_empty() {
            self.selection = None;
            self.search
                .update(cx, |search, cx| search.focus(window, cx));
            cx.notify();
        }
    }

    fn show(&mut self, shown: Shown, cx: &mut Context<Self>) {
        if let (Shown::Uploads, Some(panel)) = (&self.shown, &self.uploads) {
            panel.update(cx, |panel, cx| panel.close(cx));
        }
        self.selection = None;
        self.shown = shown;
        self.has_other_rows = true;
        self.coming.come(self.newest(), PART);
        cx.notify();
    }

    /// What is in the list now.
    fn newest(&self) -> New {
        match self.shown {
            Shown::Mods => New::Mods,
            Shown::Updates | Shown::Uploads => New::Updates,
        }
    }

    pub fn open_uploads(&mut self, cx: &mut Context<Self>) {
        match &self.uploads {
            Some(panel) => panel.update(cx, |panel, cx| panel.reopen(cx)),
            None => {
                let name = self.name.clone();
                self.uploads = Some(cx.new(|cx| UnknownModUploads::new(name, cx)));
            }
        }
        self.show(Shown::Uploads, cx);
    }

    /// Whether an instance runs with the modpack now, which has its files open.
    fn is_played(&self, _cx: &App) -> bool {
        #[cfg(feature = "launcher")]
        return self.instances.read(_cx).playing(&self.name).is_some();
        #[cfg(not(feature = "launcher"))]
        false
    }

    /// Whether the files of the modpack can't be changed now.
    fn is_frozen(&self, cx: &App) -> bool {
        self.is_played(cx) || is_installing(&self.name, cx)
    }

    /// Whether something changes `item` now.
    fn is_busy(&self, item: &PackItem, cx: &App) -> bool {
        self.ops.read(cx).any(|op| op.changes(&self.name, item))
            || self.download(item, cx).is_some()
    }

    /// How far the download of a file for `item` is, in percent.
    fn download(&self, item: &PackItem, cx: &App) -> Option<u8> {
        let PackItem::Mod { id, .. } = item else {
            return None;
        };
        let updates = self
            .ops
            .read(cx)
            .any(|op| matches!(op.change, Change::Update(_)) && op.changes(&self.name, item));
        if updates {
            return Some(self.progress.get(id).copied().unwrap_or_default());
        }
        let installs = self.installs.read(cx);
        let progress = installs.download(id, Some(&self.name), cx)?;
        Some(progress.download.clamp(0, 100) as u8)
    }

    /// Whether the files must stay as they are, which it then says: a dialog can
    /// be open since before the game was started.
    fn refuses(&self, cx: &mut App) -> bool {
        let played = self.is_played(cx);
        if played {
            snackbar::show(cx, SnackbarKind::Warning, t(self.while_playing()));
        }
        played
    }

    fn start(&self, items: Vec<PackItem>, change: Change, cx: &mut App) -> bool {
        if !matches!(change, Change::Rules(_)) && self.refuses(cx) {
            return false;
        }
        let op = PackOp {
            modpack: self.name.clone(),
            only_mods: self.only_mods(&items),
            items,
            change,
        };
        InFlight::start(op, cx)
    }

    fn set_rules(&self, items: Vec<PackItem>, rules: RulesChange, cx: &mut App) {
        self.start(items, Change::Rules(rules), cx);
    }

    /// Whether `item` is on, or goes there.
    fn is_on(&self, row: &ModRow) -> bool {
        self.switching.goes(&row.item).unwrap_or(!row.state.is_off)
    }

    /// Turns `items` on or off. Asks first if that breaks others, or if they
    /// need others that are off.
    fn switch(
        &mut self,
        items: Vec<PackItem>,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switching.0.push(Turn {
            items: items.clone(),
            on,
            is_done: false,
        });
        self.with_needs(window, cx, move |this, needs, window, cx| {
            let Some(needs) = needs else {
                return this.switch_now(items, Vec::new(), on, cx);
            };
            if on {
                let lacking = needs.lacking(&items);
                ask::turn_on(this, items, lacking, window, cx);
            } else {
                let needing = needs.needing(&items);
                ask::turn_off(this, items, needing, window, cx);
            }
        });
        cx.notify();
    }

    /// Runs `then` with what the mods need of each other as they are now, or
    /// without it if the jars can't be read.
    fn with_needs(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<PackNeeds>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let name = self.name.clone();
        let task = Backend::global(cx).run(cx, |host| async move { host.mod_needs(&name).await });
        cx.spawn_in(window, async move |this, cx| {
            let needs = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(error) = &needs {
                    log::warn!("Couldn't read what the mods need: {error:#}");
                }
                then(this, needs.ok(), window, cx);
            });
        })
        .detach();
    }

    /// Turns `items` and `others`, which have to do with them, on or off.
    fn switch_now(
        &mut self,
        items: Vec<PackItem>,
        others: Vec<PackItem>,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        self.switching.drop_turn(&items);
        let items: Vec<_> = items.into_iter().chain(others).collect();
        if self.start(items.clone(), Change::Switch(on), cx) {
            self.switching.0.push(Turn {
                items,
                on,
                is_done: false,
            });
        }
        cx.notify();
    }

    /// The switches of `items` go back, as they aren't turned after all.
    fn keep(&mut self, items: &[PackItem], cx: &mut Context<Self>) {
        self.switching.drop_turn(items);
        cx.notify();
    }

    fn delete(&mut self, items: Vec<PackItem>, window: &mut Window, cx: &mut Context<Self>) {
        self.with_needs(window, cx, move |this, needs, window, cx| {
            let needing = needs.map_or_else(Vec::new, |needs| needs.needing(&items));
            ask::delete(this, items, needing, window, cx);
        });
    }

    fn delete_now(&mut self, items: Vec<PackItem>, cx: &mut Context<Self>) {
        self.selection = None;
        self.start(items, Change::Delete, cx);
        cx.notify();
    }

    /// The row of `item`.
    fn row(&self, item: &PackItem) -> Option<&ModRow> {
        self.rows.iter().find(|row| row.item == *item)
    }

    /// What `items` are called.
    fn names(&self, items: &[PackItem]) -> Vec<SharedString> {
        items
            .iter()
            .filter_map(|item| Some(self.row(item)?.name.clone()))
            .collect()
    }

    /// Opens the dialog for the files that only the player can download.
    fn get_missing(&self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.clone();
        let task =
            Backend::global(cx).run(cx, |host| async move { host.missing_files(&name).await });
        cx.spawn_in(window, async move |this, cx| {
            let files = task.await;
            let _ = this.update_in(cx, |this, window, cx| match files {
                Ok(files) => {
                    let name = this.name.clone();
                    crate::pages::mod_install::missing::open(name, files, window, cx);
                }
                Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
            });
        })
        .detach();
    }

    /// Whether the account may upload the jars nobody listed.
    fn offers_uploads(&self, cx: &App) -> bool {
        let account = self.session.read(cx).signed_in();
        account.is_some_and(|account| account.can_upload_mods)
    }

    /// Whether the modpack's list of mods can be changed at all.
    fn is_changeable(&self) -> bool {
        self.pack
            .as_ref()
            .is_some_and(|pack| pack_ui::changeable(pack))
    }
}

impl ModsTab {
    fn bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let bar = match self.shown {
            Shown::Mods => self.toolbar(cx),
            Shown::Updates => self.updates_bar(cx),
            Shown::Uploads => self.uploads_bar(cx),
        };
        let (height, view) = (self.bar_height.clone(), cx.entity_id());
        let measure = canvas(
            move |bounds, window, _| {
                // The rows under it have to know.
                if height.replace(bounds.size.height) != bounds.size.height {
                    window.on_next_frame(move |_, cx| cx.notify(view));
                }
            },
            |_, _, _, _| {},
        );
        let bar = div()
            .relative()
            .w_full()
            .child(bar)
            .child(measure.absolute().size_full());
        self.coming.place(bar, |_| true).into_any_element()
    }

    /// Whether the bar stays at the top of the screen as the rows go under it:
    /// while it says what is done with them, or which are shown.
    fn holds_bar(&self, window: &Window, cx: &App) -> bool {
        let search = self.search.read(cx);
        match self.shown {
            Shown::Mods => {
                self.selection.is_some()
                    || !search.value().is_empty()
                    || search.focus_handle(cx).is_focused(window)
            }
            Shown::Updates => true,
            Shown::Uploads => false,
        }
    }

    /// Whether the place of the bar in the list has reached the top of the
    /// screen.
    fn is_past_bar(&self, window: &Window) -> bool {
        let Some(place) = self.parts.iter().position(|part| *part == Part::Bar) else {
            return false;
        };
        if place == 0 {
            return false;
        }
        let state = &self.list.state;
        match state.bounds_for_item(place) {
            Some(bar) => {
                let over = OVER_BAR.to_pixels(window.rem_size());
                bar.top() - state.viewport_bounds().top() < over
            }
            None => state.logical_scroll_top().item_ix >= place,
        }
    }

    /// The parts of the list, under a bar that stays if it `holds` it.
    fn render_parts(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = list(
            self.list.state.clone(),
            cx.processor(|this, ix, _, cx| this.render_part(ix, cx)),
        );
        // What the bar is over isn't drawn, as the page behind it shows through.
        let hidden = match self.bar_is_held {
            true => self.bar_height.get() + OVER_BAR.to_pixels(window.rem_size()),
            false => px(0.),
        };
        let below = |top: Pixels| div().absolute().left_0().right_0().bottom_0().top(top);
        div()
            .size_full()
            .relative()
            .child(
                below(hidden)
                    .overflow_hidden()
                    .child(below(-hidden).child(rows.size_full())),
            )
            .children(self.bar_is_held.then(|| {
                let bar = div().absolute().top_0().left_0().right_0();
                let rows = self.list.state.clone();
                bar.pt(OVER_BAR).child(self.bar(cx)).on_scroll(cx.listener(
                    move |_, event: &ScrollEvent, window, cx| {
                        rows.scroll_by(-event.delta.pixel_delta(window.line_height()).y);
                        cx.notify();
                    },
                ))
            }))
            .child(self.list.probe(cx.entity_id()))
            .vertical_scrollbar(&self.list.state)
            .into_any_element()
    }
}

impl Render for ModsTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.coming.frame(window, cx);
        if std::mem::take(&mut self.stale) {
            self.rows = rows::rows(self.pack.as_deref(), self.needs.as_deref(), cx);
        }
        let body = match (&self.shown, &self.uploads) {
            (Shown::Uploads, Some(panel)) => {
                let panel = div().pl_6().pr_8().pb_4().child(panel.clone());
                div()
                    .id("uploads")
                    .size_full()
                    .overflow_y_scroll()
                    .children(self.top.clone())
                    .child(self.bar(cx))
                    .child(self.coming.place(panel, |_| true))
                    .into_any_element()
            }
            _ => {
                let rows = match self.shown {
                    Shown::Updates => self.update_parts(),
                    _ => self.mod_parts(cx),
                };
                let top = self.top.as_ref().map(|_| Part::Top);
                let parts = top.into_iter().chain([Part::Bar]).chain(rows).collect();
                let was_past_bar = self.is_past_bar(window);
                self.list.show(&mut self.parts, parts);
                if std::mem::take(&mut self.has_other_rows) && was_past_bar {
                    self.list
                        .leave_of_first(OVER_BAR.to_pixels(window.rem_size()));
                }
                self.bar_is_held = self.holds_bar(window, cx) && self.is_past_bar(window);
                self.render_parts(window, cx)
            }
        };
        div()
            .size_full()
            .key_context("ModsTab")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.back(cx) {
                    cx.stop_propagation();
                }
            }))
            .child(body)
            .when(cfg!(test), |this| this.debug_selector(|| "mods-tab".into()))
    }
}
