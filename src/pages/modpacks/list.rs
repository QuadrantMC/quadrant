//! The list of modpacks: its toolbar with the search box, what a Quadrant
//! Share code typed there brings up, the applied modpack in a large card, then
//! a row per modpack, those of this computer first and in the groups they were put
//! in.
//!
//! While the launcher is shown it is the list of all that can be played: what
//! was used last is in the large card, and a Minecraft without a modpack has a
//! row too.

use std::collections::HashMap;
#[cfg(feature = "launcher")]
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, list, prelude::FluentBuilder as _,
    px, rems,
};
use gpui_component::{
    GlobalState, Icon, h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use quadrant_core::{
    account::quadrant_sync::{Modpack, pair_modpacks},
    entries::{EntryKey, groups::Groups, order::Listed as By},
    links::parse_share_code,
    models::LocalModpack,
};
#[cfg(feature = "launcher")]
use quadrant_host::launcher::InstanceInfo;

#[cfg(feature = "launcher")]
use super::entry_cards::{Head, own_item};
use super::{
    Pack,
    cards::{Cards, OpenMods, card_item},
    cloud::CloudList,
    form, groups,
    install::Installer,
    menu,
    op::Op,
    order_menu, pill,
    sync_panel::SyncPanel,
};
use crate::{
    arrangement::Arrangement,
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    launcher,
    loadable::Loadable,
    local_packs::LocalPacks,
    minecraft_versions::MinecraftVersions,
    motion::{CARD, CardId, Coming, PART},
    ops::InFlight,
    pages::{entry_icon, mod_grid::HintedList, modpack_view::Elsewhere},
    prefs::Prefs,
    theme::{self, Tone},
    widgets::{self, Joins},
};
#[cfg(feature = "launcher")]
use crate::{
    instances::{Instances, entries::Entry, mismatch::facts},
    sign_in::SignInCard,
};

/// About one modpack's row, for the scrollbar until the rows are measured.
const ROW_HINT: Pixels = px(84.);

pub struct ModpackList {
    pub(super) search: Entity<InputState>,
    local: Entity<LocalPacks>,
    pub(super) cloud: Entity<CloudList>,
    pub(super) cards: Cards,
    installer: Entity<Installer>,
    #[cfg(feature = "launcher")]
    sign_in: Entity<SignInCard>,
    /// The Quadrant Sync panel of the Details opened last.
    pub(super) sync_panel: Option<Entity<SyncPanel>>,
    /// The local packs, the cloud packs or the search changed since `packs`
    /// and `rows` were made: pairing the packs is too slow for every frame.
    stale: bool,
    /// The instances changed since `own` and `rows` were made, which an install
    /// does many times a second.
    #[cfg(feature = "launcher")]
    stale_own: bool,
    packs: Vec<Pack>,
    /// The instances without a modpack, while the launcher is shown.
    #[cfg(feature = "launcher")]
    own: Vec<InstanceInfo>,
    /// All of these in the list's order, whether the search finds them or not.
    listed: Vec<Listed>,
    /// How many things were recently deleted, once they were counted.
    deleted: Option<usize>,
    /// Whether the local modpacks were read when `packs` was made last; `None`
    /// before the first time.
    was_read: Option<bool>,
    /// The card on top while nothing is searched.
    top: Option<SharedString>,
    coming: Coming<New>,
    /// What the list's items are, as of the last frame.
    rows: Vec<Row>,
    /// Virtualized: only the cards on screen are drawn.
    list: HintedList,
    /// A menu was open when the mouse was pressed last, so that press closes it
    /// and does nothing to the row under it.
    closes_a_menu: bool,
}

/// One item of the list.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    Toolbar,
    /// The search reads as a Quadrant Share code.
    Banner(String),
    /// Asks for a Quadrant ID.
    #[cfg(feature = "launcher")]
    SignIn,
    /// Why the Quadrant Sync packs may be missing or out of date.
    SyncFailed(SharedString),
    /// The modpacks or the instances couldn't be read again, or some of these.
    #[cfg(feature = "launcher")]
    Missing(Missing, SharedString),
    /// The list's only item while it loads, failed or is empty.
    Status,
    /// The modpack at this place in the large card: the applied one, or what
    /// was used last while the launcher is shown.
    OnTop(usize),
    /// What the rows after it are, as the locales call it.
    Heading(&'static str),
    /// The group of this name, or what is in none.
    Group {
        name: Option<SharedString>,
        count: usize,
        folded: bool,
    },
    /// The row of what is at this place in `listed`. A row keeps its place
    /// in the list, and so the list its scroll position, when another modpack
    /// takes the place.
    Pack(usize),
}

/// What isn't in the list, or not as it is now, because it couldn't be read.
#[cfg(feature = "launcher")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Missing {
    Packs,
    Instances,
    /// Only the instances whose names are said.
    SomeInstances,
}

#[cfg(feature = "launcher")]
impl Missing {
    fn name(self) -> &'static str {
        match self {
            Self::Packs => "packs-failed",
            Self::Instances => "instances-failed",
            Self::SomeInstances => "instances-unreadable",
        }
    }
}

impl Row {
    /// Whether it is on the panel around the modpacks.
    fn on_panel(&self) -> bool {
        match self {
            Self::SyncFailed(_)
            | Self::OnTop(_)
            | Self::Heading(_)
            | Self::Group { .. }
            | Self::Pack(_) => true,
            #[cfg(feature = "launcher")]
            Self::Missing(..) => true,
            #[cfg(feature = "launcher")]
            Self::SignIn => false,
            Self::Toolbar | Self::Banner(_) | Self::Status => false,
        }
    }
}

/// Where the list has what is at one place of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listed {
    /// In `packs`.
    Pack(usize),
    /// In `own`.
    #[cfg(feature = "launcher")]
    Own(usize),
}

/// What just came into the list.
enum New {
    /// The modpacks, in place of the spinner or an error.
    All,
    /// The cards of these entries, which were just made, applied or used.
    Cards(Vec<SharedString>),
}

/// The entry whose page is shown over the list, or whose menu is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    /// The one on this computer with this name.
    Local(String),
    /// The one in Quadrant Sync with this id.
    Cloud(String),
    /// The instance with this id, which has no modpack.
    #[cfg(feature = "launcher")]
    Own(String),
}

impl EventEmitter<OpenMods> for ModpackList {}

impl ModpackList {
    pub fn new(installer: Entity<Installer>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder(cx)));
        cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.relist(cx);
            }
        })
        .detach();
        // The search field's placeholder follows a language change.
        cx.observe_global_in::<Prefs>(window, |this, window, cx| this.name_search(window, cx))
            .detach();
        InFlight::<Op>::follow(cx);
        // Its rows show how far their downloads are.
        cx.observe(&installer, |_, _, cx| cx.notify()).detach();
        let local = LocalPacks::global(cx);
        cx.observe(&local, |this, _, cx| this.relist(cx)).detach();
        let arrangement = Arrangement::global(cx);
        cx.observe(&arrangement, |this, _, cx| this.relist(cx))
            .detach();
        entry_icon::follow(cx);
        let cloud = cx.new(CloudList::new);
        cx.observe(&cloud, |this, _, cx| this.relist(cx)).detach();
        #[cfg(feature = "launcher")]
        {
            let instances = Instances::global(cx);
            cx.observe(&instances, |this, _, cx| {
                this.stale_own = true;
                cx.notify();
            })
            .detach();
        }
        MinecraftVersions::refresh(cx);
        Self {
            search,
            local,
            cards: Cards::new(cloud.clone(), installer.clone(), cx),
            installer,
            #[cfg(feature = "launcher")]
            sign_in: cx.new(SignInCard::new),
            sync_panel: None,
            cloud,
            stale: true,
            #[cfg(feature = "launcher")]
            stale_own: false,
            packs: Vec::new(),
            #[cfg(feature = "launcher")]
            own: Vec::new(),
            listed: Vec::new(),
            deleted: None,
            was_read: None,
            top: None,
            coming: Coming::default(),
            rows: Vec::new(),
            list: HintedList::new(ROW_HINT),
            closes_a_menu: false,
        }
    }

    pub(super) fn closes_a_menu(&self) -> bool {
        self.closes_a_menu
    }

    fn name_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| {
            search.set_placeholder(placeholder(cx), window, cx)
        })
    }

    /// Has another list from the next frame on: the launcher is shown now, or
    /// hidden. The search and the scroll position stay.
    #[cfg(feature = "launcher")]
    pub fn follow_launcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.name_search(window, cx);
        self.cards
            .prism
            .update(cx, |prism, cx| prism.set_open(None, cx));
        self.relist(cx);
    }

    /// Has the next frame make the rows again.
    pub(super) fn relist(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        cx.notify();
    }

    /// Reads the modpacks and their Prism Launcher instances again.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.cards.prism.update(cx, |prism, cx| prism.refresh(cx));
        MinecraftVersions::refresh(cx);
        LocalPacks::changed(cx);
        #[cfg(feature = "launcher")]
        Instances::changed(cx);
    }

    /// Lists the Prism Launcher instances and the cloud packs again as the
    /// page is shown again.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.cards.prism.update(cx, |prism, cx| prism.refresh(cx));
        MinecraftVersions::refresh(cx);
        self.cloud.update(cx, |cloud, cx| cloud.revalidate(cx));
        // `quadrantmc` changes them too.
        #[cfg(feature = "launcher")]
        Instances::changed(cx);
    }

    /// How many things were recently deleted, as of the last count.
    pub fn deleted(&self) -> Option<usize> {
        self.deleted
    }

    pub fn count_deleted(&mut self, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move { host.recently_deleted().await });
        cx.spawn(async move |this, cx| {
            // The list itself says why it can't be read.
            let Ok(items) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.deleted.replace(items.len()) != Some(items.len()) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Searches for `text`.
    pub(super) fn find(&mut self, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.set_value(text, window, cx));
        self.relist(cx);
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    /// Every modpack, a local one with its cloud copy, or none until the
    /// local ones are read. While the launcher is shown they stay when they
    /// can't be read again, since a game may run that only they can end.
    fn read_packs(&self, cx: &App) -> Vec<Pack> {
        let is_shown = launcher::is_shown(cx);
        let local = self.local.read(cx);
        if !is_shown && !matches!(local.packs(), Loadable::Ready(_)) {
            return Vec::new();
        }
        let locals: Vec<_> = local.listed().cloned().collect();
        pair_modpacks(locals, self.cloud.read(cx).packs().iter().cloned())
    }

    /// Everything in the order that was chosen: what is only in Quadrant Sync
    /// comes last, and while the launcher is hidden the applied modpack first.
    fn arrange(&self, cx: &mut Context<Self>) -> Vec<Listed> {
        let is_shown = launcher::is_shown(cx);
        let order = order_menu::current(cx);
        #[cfg(feature = "launcher")]
        let instances = Instances::global(cx).read(cx);
        #[cfg(feature = "launcher")]
        let play_of = |entry: &Entry| instances.play_of(entry);
        let packs = self.packs.iter().enumerate().map(|(place, pack)| {
            let by = match pack {
                Modpack::Local(pack) | Modpack::Both(pack, _) => {
                    #[cfg(feature = "launcher")]
                    let (played, seconds_played) = play_of(&instances.entry_for(&pack.name));
                    #[cfg(not(feature = "launcher"))]
                    let (played, seconds_played) = (None, 0);
                    By {
                        name: &pack.name,
                        minecraft: &pack.version,
                        played,
                        seconds_played,
                        synced: pack.last_synced,
                    }
                }
                Modpack::Cloud(pack) => By {
                    name: &pack.record.name,
                    minecraft: &pack.record.minecraft_version,
                    played: None,
                    seconds_played: 0,
                    synced: pack.record.synced_at().timestamp(),
                },
            };
            let local = local(pack);
            let is_first = !is_shown && local.is_some_and(|pack| pack.is_applied);
            (local.is_none(), !is_first, by, Listed::Pack(place))
        });
        #[cfg(feature = "launcher")]
        let packs = packs.chain(self.own.iter().enumerate().map(|(place, info)| {
            let instance = &info.instance;
            let by = By {
                name: &instance.name,
                minecraft: &instance.minecraft_version,
                played: instance.last_played,
                seconds_played: instance.seconds_played,
                synced: 0,
            };
            (false, true, by, Listed::Own(place))
        }));
        let mut all: Vec<_> = packs.collect();
        all.sort_by(|a, b| {
            let first = (a.0, a.1).cmp(&(b.0, b.1));
            first.then_with(|| order.compare(&a.2, &b.2))
        });
        all.into_iter().map(|(.., listed)| listed).collect()
    }

    /// The card on top while nothing is searched.
    fn read_top(&self, cx: &mut App) -> Option<SharedString> {
        let applied = self.packs.iter();
        let mut applied = applied.filter(|pack| local(pack).is_some_and(|pack| pack.is_applied));
        let applied = applied.next();
        #[cfg(feature = "launcher")]
        if launcher::is_shown(cx) {
            let applied = applied.and_then(local).map(|pack| pack.name.as_str());
            let instances = Instances::global(cx);
            return match instances.read(cx).on_top(applied)? {
                Entry::Pack(entry) => {
                    let mut packs = self.packs.iter();
                    let pack = packs
                        .find(|pack| local(pack).is_some_and(|pack| pack.name == entry.pack))?;
                    Some(card_item(pack))
                }
                Entry::Own(id) => Some(own_item(id)),
            };
        }
        #[cfg(not(feature = "launcher"))]
        let _ = cx;
        applied.map(card_item)
    }

    /// The cards of everything on this computer.
    fn items(&self) -> Vec<SharedString> {
        let packs = self.packs.iter().filter(|pack| local(pack).is_some());
        let items = packs.map(card_item);
        #[cfg(feature = "launcher")]
        let items = items.chain(self.own.iter().map(|info| own_item(info.instance.id())));
        items.collect()
    }

    /// The card of `shown`, as the last frame that drew the list had it.
    /// `None` for one that wasn't on screen or is gone.
    pub fn card_of(&mut self, shown: &Shown, cx: &mut Context<Self>) -> Option<CardId> {
        self.prepare(cx);
        #[cfg(feature = "launcher")]
        if let Shown::Own(id) = shown {
            return self.cards.seen(own_item(id), cx);
        }
        let pack = self.packs.iter().find(|pack| match (pack, shown) {
            (Modpack::Local(local) | Modpack::Both(local, _), Shown::Local(name)) => {
                local.name == *name
            }
            (Modpack::Cloud(cloud) | Modpack::Both(_, cloud), Shown::Cloud(id)) => {
                cloud.record.modpack_id == *id
            }
            _ => false,
        })?;
        self.cards.seen(card_item(pack), cx)
    }

    /// The head of the page of `modpack`, which the list may not have yet.
    #[cfg(feature = "launcher")]
    pub fn pack_head(&mut self, modpack: &Arc<LocalModpack>, cx: &mut Context<Self>) -> Head {
        self.prepare(cx);
        let cloud = self.packs.iter().find_map(|pack| match pack {
            Modpack::Both(local, cloud) if local.name == modpack.name => Some(cloud),
            _ => None,
        });
        self.cards.pack_head(modpack, cloud, cx)
    }

    /// Where the local modpack `name` is besides this computer.
    pub fn elsewhere(&mut self, name: &str, cx: &mut Context<Self>) -> Elsewhere {
        self.prepare(cx);
        let synced = self.packs.iter().find_map(|pack| match pack {
            Modpack::Both(local, cloud) if local.name == name => Some(cloud.record.clone()),
            _ => None,
        });
        Elsewhere {
            synced_at: synced.as_ref().map(|record| record.synced_at()),
            sync_panel: synced
                .map(|record| self.sync_panel(&record.modpack_id, Some(name), cx).into()),
            prism: self.cards.prism.read(cx).applied_line(name),
            cloud: Some(self.cloud.clone()),
        }
    }

    /// The Quadrant Sync panel of the pack with `modpack_id`, which is
    /// installed here as `local_name` if it is.
    pub fn sync_panel(
        &mut self,
        modpack_id: &str,
        local_name: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Entity<SyncPanel> {
        let known = self.sync_panel.take();
        let known = known.filter(|panel| panel.read(cx).is_of(modpack_id, local_name));
        let panel = known.unwrap_or_else(|| {
            let (cloud, installer) = (self.cloud.clone(), self.installer.clone());
            let (id, name) = (modpack_id.to_string(), local_name.map(str::to_string));
            cx.new(|cx| SyncPanel::new(cloud, installer, id, name, cx))
        });
        self.sync_panel.insert(panel).clone()
    }

    /// The toolbar, the share banner, what couldn't be read, then what is on top,
    /// the groups and what is only in Quadrant Sync, or all that the search finds.
    fn read_rows(&self, cx: &mut App) -> Vec<Row> {
        let is_shown = launcher::is_shown(cx);
        let query = self.search.read(cx).value();
        let searches = !query.trim().is_empty();
        let mut rows = vec![Row::Toolbar];
        rows.extend(parse_share_code(&query).map(Row::Banner));
        #[cfg(feature = "launcher")]
        if launcher::needs_sign_in(cx) && !searches {
            rows.push(Row::SignIn);
        }
        rows.extend(self.cloud.read(cx).failed().cloned().map(Row::SyncFailed));
        #[cfg(feature = "launcher")]
        if is_shown {
            self.add_missing(&mut rows, cx);
        }
        let before = rows.len();

        let finds = |place: &usize| self.finds(*place, &query);
        let places = 0..self.listed.len();
        let mut on_top = places.clone();
        let on_top = on_top.find(|place| Some(&self.item(*place)) == self.top.as_ref());
        // Among all that can be played it is only what the user comes back to.
        let on_top = on_top.filter(|place| !searches || (!is_shown && finds(place)));
        rows.extend(on_top.map(Row::OnTop));
        let found = places.filter(|place| Some(*place) != on_top && finds(place));
        let (here, cloud): (Vec<_>, Vec<_>) = found.partition(|place| self.key(*place).is_some());

        let groups = Arrangement::global(cx).read(cx).groups().clone();
        if searches && is_shown && !here.is_empty() {
            rows.push(Row::Heading("foundEntries"));
        }
        if searches || !groups.shown || groups.is_empty() {
            rows.extend(here.into_iter().map(Row::Pack));
        } else {
            add_groups(&mut rows, here, &groups, |place| self.key(place));
        }
        if !cloud.is_empty() {
            rows.push(Row::Heading("onlyInSync"));
            rows.extend(cloud.into_iter().map(Row::Pack));
        }
        if rows.len() == before && self.says_why_empty(searches, cx) {
            rows.push(Row::Status);
        }
        rows
    }

    /// Whether an empty list says so. Without an instance that is known of, a
    /// failure says enough.
    fn says_why_empty(&self, searches: bool, cx: &mut App) -> bool {
        #[cfg(feature = "launcher")]
        if launcher::is_shown(cx) {
            let instances = Instances::global(cx);
            let failed = matches!(instances.read(cx).list(), Loadable::Failed(_));
            return searches || !failed || !self.local.read(cx).were_read();
        }
        let _ = (searches, cx);
        true
    }

    fn finds(&self, place: usize, query: &str) -> bool {
        match self.listed[place] {
            Listed::Pack(place) => self.packs[place].matches(query),
            #[cfg(feature = "launcher")]
            Listed::Own(place) => finds_instance(query, &self.own[place]),
        }
    }

    /// What the entry at `place` is known by, if it is on this computer.
    fn key(&self, place: usize) -> Option<EntryKey> {
        match self.listed[place] {
            Listed::Pack(place) => Some(EntryKey::pack(&local(&self.packs[place])?.name)),
            #[cfg(feature = "launcher")]
            Listed::Own(place) => Some(EntryKey::own(self.own[place].instance.id())),
        }
    }

    /// Says that the modpacks or the instances couldn't be read again.
    #[cfg(feature = "launcher")]
    fn add_missing(&self, rows: &mut Vec<Row>, cx: &mut App) {
        let instances = Instances::global(cx);
        let packs = self.local.read(cx);
        let instances = instances.read(cx);
        let mut missing = |what, text| rows.push(Row::Missing(what, text));
        if let (Loadable::Failed(error), true) = (packs.packs(), packs.were_read()) {
            missing(Missing::Packs, error.clone());
        }
        match instances.list() {
            Loadable::Failed(error) => missing(Missing::Instances, error),
            Loadable::Ready(_) => {
                if let Some(text) = instances.unreadable() {
                    missing(Missing::SomeInstances, text);
                }
            }
            _ => {}
        }
    }

    /// Says what is missing, and has it read again on a press.
    #[cfg(feature = "launcher")]
    fn render_missing(&self, missing: Missing, text: SharedString, cx: &mut Context<Self>) -> Div {
        let retry = (missing != Missing::SomeInstances).then(|| {
            widgets::try_again("retry", cx).on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
        });
        widgets::note_with(widgets::note_of_names(text), retry)
            .debug_selector(move || missing.name().into())
    }

    /// Points the list at this frame's items, keeping the scroll position,
    /// and hints them again when gpui dropped their heights.
    fn prepare(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "launcher")]
        let own_changed = std::mem::take(&mut self.stale_own);
        #[cfg(not(feature = "launcher"))]
        let own_changed = false;
        if !own_changed && !self.stale && !self.list.stale() {
            return;
        }
        let rows = if self.stale || own_changed {
            let (before, top) = (self.items(), self.top.take());
            // Otherwise all of it would move once it is known.
            let is_arranged = Arrangement::global(cx).read(cx).were_read();
            if std::mem::take(&mut self.stale) {
                self.packs = match is_arranged {
                    true => self.read_packs(cx),
                    false => Vec::new(),
                };
            }
            #[cfg(feature = "launcher")]
            {
                self.own = match is_arranged {
                    true => own_entries(cx),
                    false => Vec::new(),
                };
            }
            self.listed = self.arrange(cx);
            self.top = self.read_top(cx);
            let read = is_arranged && matches!(self.local.read(cx).packs(), Loadable::Ready(_));
            match self.was_read.replace(read) {
                Some(true) if read => {
                    let mut new = self.items();
                    new.retain(|item| {
                        let comes_on_top = Some(item) == self.top.as_ref() && self.top != top;
                        comes_on_top || !before.contains(item)
                    });
                    if !new.is_empty() {
                        self.coming.come(New::Cards(new), CARD);
                    }
                }
                Some(false) if read => self.coming.come(New::All, PART),
                _ => {}
            }
            self.read_rows(cx)
        } else {
            self.rows.clone()
        };
        self.list.show(&mut self.rows, rows);
    }

    fn render_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        match self.rows.get(ix) {
            None => div().into_any_element(),
            // A list measures an item without its margins.
            Some(Row::Toolbar) => div().child(self.render_toolbar(cx)).into_any_element(),
            Some(Row::Banner(code)) => div()
                .child(render_share_banner(code.clone(), cx))
                .into_any_element(),
            Some(Row::SyncFailed(error)) => {
                let retry =
                    widgets::try_again("retry-sync", cx).on_click(cx.listener(|this, _, _, cx| {
                        this.cloud.update(cx, |cloud, cx| cloud.load(cx));
                    }));
                let note = widgets::note_with(widgets::note(error.clone()), Some(retry))
                    .debug_selector(|| "sync-failed".into());
                self.on_strip(ix, note)
            }
            #[cfg(feature = "launcher")]
            Some(Row::SignIn) => {
                let under = matches!(self.rows.get(ix + 1), Some(row) if row.on_panel());
                div()
                    .child(
                        div()
                            .mx_6()
                            .when(!under, |this| this.pb_4())
                            .child(self.sign_in.clone()),
                    )
                    .into_any_element()
            }
            Some(Row::Status) => self.in_panel(ix, div().child(self.render_status(cx))),
            #[cfg(feature = "launcher")]
            Some(Row::Missing(missing, text)) => {
                let (missing, text) = (*missing, text.clone());
                let note = self.render_missing(missing, text, cx);
                self.on_strip(ix, note)
            }
            Some(&Row::OnTop(place)) => {
                let card = self.card(place, true, cx);
                self.in_panel(ix, div().pt_5().child(card))
            }
            Some(&Row::Heading(name)) => {
                let heading = div()
                    .pt_5()
                    .px_6()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::palette().text_muted)
                    .child(widgets::heading(t(name)));
                self.in_panel(ix, heading)
            }
            Some(Row::Group {
                name,
                count,
                folded,
            }) => {
                let heading = groups::heading(name.clone(), *count, *folded, cx);
                self.in_panel(ix, div().pt_3().child(heading))
            }
            Some(&Row::Pack(place)) => {
                let row = self.card(place, false, cx);
                self.in_panel(ix, div().pt_2().child(row))
            }
        }
    }

    /// The card of the entry at `place`: a row, or the large one.
    fn card(&self, place: usize, large: bool, cx: &mut Context<Self>) -> AnyElement {
        match self.listed[place] {
            Listed::Pack(at) if large => self.cards.on_top(place, &self.packs[at], cx),
            Listed::Pack(at) => self.cards.row(place, &self.packs[at], cx),
            #[cfg(feature = "launcher")]
            Listed::Own(at) => self.cards.own(place, &self.own[at], large, cx),
        }
    }

    /// What the card at `place` is known by.
    fn item(&self, place: usize) -> SharedString {
        match self.listed[place] {
            Listed::Pack(at) => card_item(&self.packs[at]),
            #[cfg(feature = "launcher")]
            Listed::Own(at) => own_item(self.own[at].instance.id()),
        }
    }

    /// The item at `ix` across the top of the panel around the modpacks.
    fn on_strip(&self, ix: usize, note: Div) -> AnyElement {
        let first = !self.rows[ix - 1].on_panel();
        let joins = match first {
            true => Joins::Top(theme::radius_card().into()),
            false => Joins::Neither,
        };
        let strip = widgets::strip([note], joins).map(|strip| {
            strip.px_6().when(!first, |this| {
                this.border_t_1().border_color(theme::palette().rule)
            })
        });
        self.in_panel(ix, div().children(strip))
    }

    /// The item at `ix` on the panel around the modpacks, of which it is a
    /// slice.
    fn in_panel(&self, ix: usize, content: Div) -> AnyElement {
        let content = self
            .coming
            .place(content, |new| match (new, &self.rows[ix]) {
                (New::All, _) => true,
                (New::Cards(items), Row::OnTop(place) | Row::Pack(place)) => {
                    items.contains(&self.item(*place))
                }
                _ => false,
            });
        let first = !self.rows[ix - 1].on_panel();
        let last = ix + 1 == self.rows.len();
        div()
            .when(first, |this| this.pt_4())
            .when(last, |this| this.pb_4())
            .child(
                div()
                    .mx_6()
                    .bg(theme::palette().surface)
                    .when(first, |this| this.rounded_t(theme::radius_card()))
                    .when(last, |this| {
                        let pad = self.rows[ix].on_panel();
                        this.rounded_b(theme::radius_card())
                            .when(pad, |this| this.pb_5())
                    })
                    .child(content),
            )
            .into_any_element()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let list = cx.entity();
        // The applied modpack's card has this as a button.
        let clears = self.local.read(cx).applied().is_none() && !launcher::is_only(cx);
        let more = menu::button("list-menu", Tone::Control, None, false, cx)
            .debug_selector(|| "list-menu".into())
            .with_menu(move |menu, _, _| {
                let list = list.clone();
                menu.item(menu::entry(
                    "menu-open-folder",
                    "openModpacksFolder",
                    MdIcon::Folder,
                    |_, cx| open_folder(cx),
                ))
                .item(menu::entry(
                    "menu-reload",
                    "reload",
                    MdIcon::Refresh,
                    move |_, cx| {
                        list.update(cx, |this, cx| {
                            this.refresh(cx);
                            this.cloud.update(cx, |cloud, cx| cloud.load(cx));
                        })
                    },
                ))
                .when(clears, |menu| {
                    let clear = |_: &mut _, cx: &mut App| {
                        InFlight::start(Op::Clear, cx);
                    };
                    menu.item(menu::entry(
                        "menu-clear",
                        "stopUsingAny",
                        MdIcon::Close,
                        clear,
                    ))
                })
            });
        h_flex()
            .flex_wrap()
            .mx_8()
            .my_4()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .flex_basis(rems(10.))
                    .min_w_0()
                    .debug_selector(|| "search".into())
                    .child(self.search_field(cx)),
            )
            .child(order_menu::button(cx))
            .child(create_button("create", cx))
            .child(more)
    }

    fn search_field(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let clear = (!self.search.read(cx).value().is_empty()).then(|| {
            widgets::clear_search("clear-list-search")
                .debug_selector(|| "clear-list-search".into())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.search.update(cx, |search, cx| {
                        search.set_value("", window, cx);
                        search.focus(window, cx);
                    });
                    this.relist(cx);
                }))
        });
        pill(Input::new(&self.search).appearance(false))
            .pl_4()
            .map(|this| match clear {
                Some(clear) => this.pr_2().suffix(clear),
                None => this.pr_4(),
            })
    }

    /// The list's one item while it loads, failed or found nothing.
    fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.was_read == Some(false) && !Arrangement::global(cx).read(cx).were_read() {
            return status(widgets::circular_progress("progress").into_any_element());
        }
        #[cfg(feature = "launcher")]
        if launcher::is_shown(cx) && self.local.read(cx).were_read() {
            return self.render_nothing(cx);
        }
        let content = match self.local.read(cx).packs() {
            Loadable::Idle | Loadable::Loading => {
                widgets::circular_progress("progress").into_any_element()
            }
            Loadable::Failed(error) => {
                let retry = widgets::try_again("retry", cx);
                let retry = retry.on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
                let failed = widgets::failed_state(error).child(retry.mt_4());
                return failed.into_any_element();
            }
            Loadable::Ready(_) if self.packs.is_empty() => div()
                .debug_selector(|| "no-modpacks".into())
                .child(t("noModpacks"))
                .into_any_element(),
            Loadable::Ready(_) => {
                let query = self.search.read(cx).value();
                div()
                    .debug_selector(|| "no-match".into())
                    .child(t_with("noMatchingModpacks", &[("query", query.trim())]))
                    .into_any_element()
            }
        };
        status(content)
    }

    /// Why there is nothing to play in the list.
    #[cfg(feature = "launcher")]
    fn render_nothing(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.packs.is_empty() || !self.own.is_empty() {
            let query = self.search.read(cx).value();
            let none = div()
                .debug_selector(|| "no-match".into())
                .child(t_with("noMatchingEntries", &[("query", query.trim())]));
            return status(none.into_any_element());
        }
        let instances = Instances::global(cx);
        if !instances.read(cx).is_ready() {
            return status(widgets::circular_progress("progress").into_any_element());
        }
        let nothing = widgets::empty_state(
            MdIcon::SportsEsports,
            t("nothingToPlay"),
            t("nothingToPlayHint"),
        )
        .child(div().mt_5().child(create_button("create-first", cx)));
        div()
            .debug_selector(|| "no-entries".into())
            .p_8()
            .child(nothing)
            .into_any_element()
    }
}

impl Render for ModpackList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare(cx);
        self.cards.next_frame();
        self.coming.frame(window, cx);
        div()
            .size_full()
            .relative()
            // Before the open menu hears of the press and closes.
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                this.closes_a_menu = GlobalState::is_in_deferred_context(cx);
            }))
            .child(
                list(
                    self.list.state.clone(),
                    cx.processor(|this, ix, _, cx| this.render_row(ix, cx)),
                )
                .size_full(),
            )
            .child(self.list.probe(cx.entity_id()))
            .vertical_scrollbar(&self.list.state)
    }
}

/// The list's one item, which isn't an entry.
fn status(content: AnyElement) -> AnyElement {
    h_flex()
        .debug_selector(|| "list-status".into())
        .p_8()
        .justify_center()
        .text_color(theme::palette().text_muted)
        .child(content)
        .into_any_element()
}

/// What the empty search box says.
fn placeholder(cx: &App) -> SharedString {
    t(match launcher::is_shown(cx) {
        true => "searchPlayPlaceholder",
        false => "searchModpacksPlaceholder",
    })
}

/// The button that makes a modpack, or another entry while the launcher is
/// shown.
fn create_button(id: &'static str, cx: &mut App) -> AnyElement {
    let is_shown = launcher::is_shown(cx);
    let label = if is_shown { "newEntry" } else { "newModpack" };
    let button = widgets::pill_button(id, Tone::Positive, t(label), None, cx)
        .debug_selector(move || id.into())
        .icon(Icon::new(MdIcon::Add).size_4());
    #[cfg(feature = "launcher")]
    if is_shown {
        return menu::new_entry(button).into_any_element();
    }
    button
        .on_click(|_, window, cx| form::create(window, cx))
        .into_any_element()
}

/// The groups with those of the entries at `places` that are in them, then the
/// rest.
fn add_groups(
    rows: &mut Vec<Row>,
    places: Vec<usize>,
    groups: &Groups,
    key: impl Fn(usize) -> Option<EntryKey>,
) {
    let mut of_group: HashMap<Option<&str>, Vec<usize>> = HashMap::new();
    for place in places {
        let group = key(place).and_then(|key| groups.of(&key));
        of_group.entry(group).or_default().push(place);
    }
    if !of_group.keys().any(Option::is_some) {
        // Nothing else to tell them from.
        let places = of_group.into_values().flatten();
        rows.extend(places.map(Row::Pack));
        return;
    }
    for group in groups.names().map(Some).chain([None]) {
        let Some(places) = of_group.remove(&group) else {
            continue;
        };
        let folded = groups.is_folded(group);
        rows.push(Row::Group {
            name: group.map(|name| name.to_string().into()),
            count: places.len(),
            folded,
        });
        if !folded {
            rows.extend(places.into_iter().map(Row::Pack));
        }
    }
}

/// The instances without a modpack.
#[cfg(feature = "launcher")]
pub(super) fn own_entries(cx: &mut App) -> Vec<InstanceInfo> {
    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    let own = instances.entries().iter().filter_map(|entry| match entry {
        Entry::Own(id) => instances.get(id).cloned(),
        Entry::Pack(_) => None,
    });
    own.collect()
}

/// Whether the search finds the instance, as it does a modpack: by its name,
/// its version or its loader.
#[cfg(feature = "launcher")]
fn finds_instance(query: &str, info: &InstanceInfo) -> bool {
    let query = query.trim().to_lowercase();
    let game = facts(&info.instance);
    let mut fields = [info.instance.name.as_str(), &game].into_iter();
    fields.any(|field| field.to_lowercase().contains(&query))
}

/// The modpack of `pack` on this computer.
fn local(pack: &Pack) -> Option<&LocalModpack> {
    match pack {
        Modpack::Local(local) | Modpack::Both(local, _) => Some(local),
        Modpack::Cloud(_) => None,
    }
}

fn open_folder(cx: &mut App) {
    let task = Backend::global(cx).run(cx, |host| async move {
        let folder = host.get_modpacks_folder()?;
        std::fs::create_dir_all(&folder)?;
        Ok(folder)
    });
    cx.spawn(async move |cx| {
        if let Ok(folder) = task.await {
            cx.update(|cx| cx.open_with_system(&folder));
        }
    })
    .detach();
}

/// The banner a Quadrant Share code in the search box brings up.
fn render_share_banner(code: String, cx: &mut App) -> impl IntoElement + use<> {
    let resolving = InFlight::global(cx)
        .read(cx)
        .any(|op| matches!(op, Op::ResolveShare(_)));
    let (tone, label) = match resolving {
        true => (Tone::Control, t("loadingMore")),
        false => (Tone::Positive, t("download")),
    };
    let detected = t_with("shareCodeDetected", &[("code", &code)]);
    let button = widgets::pill_button("share-download", tone, label, None, cx)
        .w_full()
        .mt_4()
        .on_click(move |_, _, cx| {
            InFlight::start(Op::ResolveShare(code.clone()), cx);
        });
    v_flex()
        .debug_selector(|| "share-banner".into())
        .mx_8()
        .mb_2()
        .p_4()
        .items_center()
        .rounded(theme::radius_card())
        .bg(theme::palette().surface)
        .font_weight(FontWeight::BOLD)
        .child(detected)
        .child(button)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::ListOffset;
    use quadrant_core::models::ModLoader;

    fn pack(name: &str, is_applied: bool) -> LocalModpack {
        LocalModpack {
            name: name.into(),
            version: "1.21.1".into(),
            mod_loader: ModLoader::Fabric,
            mods: Vec::new(),
            unknown_mods: false,
            unlisted: Vec::new(),
            is_applied,
            last_synced: 0,
            modpack_id: None,
            manifest_error: None,
            mod_states: Vec::new(),
            server: None,
            notes: Default::default(),
        }
    }

    #[gpui::test]
    fn the_modpacks_come_in_once_read_and_then_only_a_new_one(cx: &mut gpui::TestAppContext) {
        use crate::test_app::{at_rest, comes_in, frame, show_local};
        const MS: std::time::Duration = std::time::Duration::from_millis(1);
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |window, cx| {
            let installer = cx.new(Installer::new);
            ModpackList::new(installer, window, cx)
        });
        let top = |name: &'static str, cx: &mut gpui::VisualTestContext| {
            cx.debug_bounds(name).expect(name).top()
        };
        let (alpha, beta, gamma) = (
            pack("Alpha", false),
            pack("Beta", false),
            pack("Gamma", false),
        );
        assert!(cx.debug_bounds("list-status").is_some());
        show_local(vec![alpha.clone(), gamma.clone()], &mut cx);
        assert!((comes_in("pack-0", &mut cx) + 8.).abs() < 1.);

        // Another version of one, then one that was made just now.
        let mut newer = gamma.clone();
        newer.version = "1.21.4".into();
        show_local(vec![alpha.clone(), newer.clone()], &mut cx);
        assert!(!frame(&mut cx, MS));
        let first = top("pack-0", &mut cx);
        show_local(vec![alpha.clone(), beta, newer.clone()], &mut cx);
        frame(&mut cx, MS);
        let last = top("pack-2", &mut cx);
        assert_eq!(top("pack-0", &mut cx), first);
        assert!((comes_in("pack-1", &mut cx) + 24.).abs() < 1.);
        assert_eq!(top("pack-2", &mut cx), last);

        // The applied one, as its large card.
        show_local(vec![alpha, pack("Beta", true), newer], &mut cx);
        let row = top("pack-1", &mut cx);
        assert!((comes_in("applied-pack", &mut cx) + 24.).abs() < 1.);
        assert_eq!(top("pack-1", &mut cx), row);

        cx.update(|_, cx| cx.set_reduce_motion(true));
        show_local(vec![pack("Delta", true)], &mut cx);
        let place = top("applied-pack", &mut cx);
        at_rest(&mut cx);
        assert_eq!(top("applied-pack", &mut cx), place);
    }

    #[gpui::test]
    fn another_order_of_the_modpacks_leaves_the_scroll_position(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (list, mut cx) = crate::test_app::open(dir.path(), cx, |window, cx| {
            let installer = cx.new(Installer::new);
            ModpackList::new(installer, window, cx)
        });
        let mut show = |applied: usize| {
            let packs = (0..20).map(|number| pack(&format!("Pack {number:02}"), number == applied));
            crate::test_app::show_local(packs.collect(), &mut cx);
            list.update(&mut cx, |list, _| (list.item(0), list.list.state.clone()))
        };

        let (first, state) = show(0);
        assert_eq!(first, "pack:Pack 00");
        let place = ListOffset {
            item_ix: 8,
            offset_in_item: px(30.),
        };
        state.scroll_to(place);
        let (first, state) = show(12);
        assert_eq!(first, "pack:Pack 12", "the applied one comes first");
        let after = state.logical_scroll_top();
        assert_eq!(after.item_ix, place.item_ix);
        assert_eq!(after.offset_in_item, place.offset_in_item);
    }
}
