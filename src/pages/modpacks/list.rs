//! The list of modpacks: its toolbar with the search box, what a Quadrant
//! Share code typed there brings up, the applied modpack in a large card, then
//! a row per modpack, those of this computer first.
//!
//! While the launcher is shown it is the list of all that can be played: what
//! was used last is in the large card, and a Minecraft without a modpack has a
//! row too.

use std::sync::Arc;

use gpui::{
    Anchor, AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    Styled as _, Window, div, list, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    GlobalState, Icon, h_flex,
    input::{Input, InputEvent, InputState},
    menu::DropdownMenu as _,
    scroll::ScrollableElement as _,
    v_flex,
};
use quadrant_core::{
    account::quadrant_sync::{Modpack, pair_modpacks},
    links::parse_share_code,
    models::LocalModpack,
    modpacks::listing_order,
};
#[cfg(feature = "launcher")]
use quadrant_host::launcher::InstanceInfo;

#[cfg(feature = "launcher")]
use super::entry_cards::{Head, own_item};
use super::{
    Pack,
    cards::{Cards, OpenMods, card_item},
    cloud::CloudList,
    form,
    install::Installer,
    menu,
    op::Op,
    pill,
    sync_panel::SyncPanel,
};
#[cfg(feature = "launcher")]
use crate::instances::{Instances, entries::Entry, mismatch::facts};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    launcher,
    loadable::Loadable,
    local_packs::LocalPacks,
    minecraft_versions::MinecraftVersions,
    motion::{CARD, CardId, Coming, PART},
    ops::InFlight,
    pages::{mod_grid::HintedList, modpack_view::Elsewhere},
    prefs::Prefs,
    theme::{self, Tone},
    widgets::{self, Joins},
};

/// About one modpack's row, for the scrollbar until the rows are measured.
const ROW_HINT: Pixels = px(84.);

pub struct ModpackList {
    pub(super) search: Entity<InputState>,
    local: Entity<LocalPacks>,
    pub(super) cloud: Entity<CloudList>,
    pub(super) cards: Cards,
    installer: Entity<Installer>,
    /// The Quadrant Sync panel of the Details opened last.
    pub(super) sync_panel: Option<Entity<SyncPanel>>,
    /// The local packs, the cloud packs or the search changed since `packs`
    /// and `rows` were made: pairing the packs is too slow for every frame.
    stale: bool,
    /// The instances changed since `own` and `rows` were made, which an install
    /// does many times a second.
    #[cfg(feature = "launcher")]
    stale_own: bool,
    /// Every modpack in the list's order, whether the search finds it or not.
    packs: Vec<Pack>,
    /// The instances without a modpack, by name, while the launcher is shown.
    /// Their places in the list are counted on from those of `packs`.
    #[cfg(feature = "launcher")]
    own: Vec<InstanceInfo>,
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
    /// The row of the modpack at this place in `packs`. A row keeps its place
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
            Self::SyncFailed(_) | Self::OnTop(_) | Self::Heading(_) | Self::Pack(_) => true,
            #[cfg(feature = "launcher")]
            Self::Missing(..) => true,
            Self::Toolbar | Self::Banner(_) | Self::Status => false,
        }
    }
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
            sync_panel: None,
            cloud,
            stale: true,
            #[cfg(feature = "launcher")]
            stale_own: false,
            packs: Vec::new(),
            #[cfg(feature = "launcher")]
            own: Vec::new(),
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
        let mut locals: Vec<Arc<LocalModpack>> = local.listed().cloned().collect();
        locals.sort_by(|a, b| match is_shown {
            // Where one is applied is only one way to play it then.
            true => b.last_synced.cmp(&a.last_synced).then_with(|| {
                let name = |pack: &LocalModpack| pack.name.to_lowercase();
                name(a).cmp(&name(b))
            }),
            false => listing_order(a, b),
        });
        pair_modpacks(locals, self.cloud.read(cx).packs().iter().cloned())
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

    /// The toolbar, the share banner, a failed Sync listing, then the packs
    /// the search finds, or the one status item in their place.
    fn read_rows(&self, cx: &mut App) -> Vec<Row> {
        let query = self.search.read(cx).value();
        let mut rows = vec![Row::Toolbar];
        rows.extend(parse_share_code(&query).map(Row::Banner));
        rows.extend(self.cloud.read(cx).failed().cloned().map(Row::SyncFailed));
        #[cfg(feature = "launcher")]
        if launcher::is_shown(cx) {
            self.add_entries(&mut rows, &query, cx);
            return rows;
        }
        let before = rows.len();
        let mut heading = None;
        for (place, pack) in self.packs.iter().enumerate() {
            if !pack.matches(&query) {
                continue;
            }
            let under = match pack {
                Modpack::Local(local) | Modpack::Both(local, _) if local.is_applied => {
                    rows.push(Row::OnTop(place));
                    continue;
                }
                Modpack::Local(_) | Modpack::Both(..) => "yourModpacks",
                Modpack::Cloud(_) => "onlyInSync",
            };
            if heading.replace(under) != Some(under) {
                rows.push(Row::Heading(under));
            }
            rows.push(Row::Pack(place));
        }
        if rows.len() == before {
            rows.push(Row::Status);
        }
        rows
    }

    /// What there is to play: what is on top, then the modpacks and what has
    /// none, or all that the search finds.
    #[cfg(feature = "launcher")]
    fn add_entries(&self, rows: &mut Vec<Row>, query: &str, cx: &mut App) {
        let instances = Instances::global(cx);
        let instances = instances.read(cx);
        let packs = self.local.read(cx);
        let mut missing = |what, text| rows.push(Row::Missing(what, text));
        if let (Loadable::Failed(error), true) = (packs.packs(), packs.were_read()) {
            missing(Missing::Packs, error.clone());
        }
        match instances.list() {
            Loadable::Failed(error) => missing(Missing::Instances, error),
            Loadable::Ready(list) if !list.unreadable.is_empty() => {
                let names = list.unreadable.join(", ");
                let text = t_with("instancesUnreadable", &[("names", &names)]);
                missing(Missing::SomeInstances, text);
            }
            _ => {}
        }
        let before = rows.len();
        let searches = !query.trim().is_empty();
        let on_top = self.top.as_ref().filter(|_| !searches);
        let places = 0..self.packs.len() + self.own.len();
        let on_top = places
            .clone()
            .find(|place| Some(&self.item(*place)) == on_top);
        rows.extend(on_top.map(Row::OnTop));

        let finds = |place: &usize| match self.packs.get(*place) {
            Some(pack) => pack.matches(query),
            None => finds_instance(query, &self.own[*place - self.packs.len()]),
        };
        let is_cloud = |place: &usize| {
            let pack = self.packs.get(*place);
            pack.is_some_and(|pack| local(pack).is_none())
        };
        let found = places.filter(|place| Some(*place) != on_top && finds(place));
        let (cloud, here): (Vec<_>, Vec<_>) = found.partition(is_cloud);
        let heading = match (searches, on_top) {
            (true, _) => Some("foundEntries"),
            (false, Some(_)) => Some("everythingElse"),
            (false, None) => None,
        };
        if !here.is_empty() {
            rows.extend(heading.map(Row::Heading));
            rows.extend(here.into_iter().map(Row::Pack));
        }
        if !cloud.is_empty() {
            rows.push(Row::Heading("onlyInSync"));
            rows.extend(cloud.into_iter().map(Row::Pack));
        }
        // Without an instance that is known of, a failure says enough.
        let failed = matches!(instances.list(), Loadable::Failed(_));
        if rows.len() == before && (searches || !failed || !packs.were_read()) {
            rows.push(Row::Status);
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
    fn prepare(&mut self, cx: &mut App) {
        #[cfg(feature = "launcher")]
        let own_changed = std::mem::take(&mut self.stale_own);
        #[cfg(not(feature = "launcher"))]
        let own_changed = false;
        if !own_changed && !self.stale && !self.list.stale() {
            return;
        }
        let rows = if self.stale || own_changed {
            let (before, top) = (self.items(), self.top.take());
            if std::mem::take(&mut self.stale) {
                self.packs = self.read_packs(cx);
            }
            #[cfg(feature = "launcher")]
            {
                self.own = own_entries(cx);
            }
            self.top = self.read_top(cx);
            let read = matches!(self.local.read(cx).packs(), Loadable::Ready(_));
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
            Some(&Row::Pack(place)) => {
                let row = self.card(place, false, cx);
                self.in_panel(ix, div().pt_2().child(row))
            }
        }
    }

    /// The card of the entry at `place`: a row, or the large one.
    fn card(&self, place: usize, large: bool, cx: &mut Context<Self>) -> AnyElement {
        match self.packs.get(place) {
            Some(pack) if large => self.cards.on_top(place, pack, cx),
            Some(pack) => self.cards.row(place, pack, cx),
            #[cfg(feature = "launcher")]
            None => self
                .cards
                .own(place, &self.own[place - self.packs.len()], large, cx),
            #[cfg(not(feature = "launcher"))]
            None => div().into_any_element(),
        }
    }

    /// What the card at `place` is known by.
    fn item(&self, place: usize) -> SharedString {
        match self.packs.get(place) {
            Some(pack) => card_item(pack),
            #[cfg(feature = "launcher")]
            None => own_item(self.own[place - self.packs.len()].instance.id()),
            #[cfg(not(feature = "launcher"))]
            None => SharedString::default(),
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
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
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
                    .flex_basis(rems(12.))
                    .min_w_0()
                    .child(pill(Input::new(&self.search).appearance(false)).px_4()),
            )
            .child(create_button("create", cx))
            .child(more)
    }

    /// The list's one item while it loads, failed or found nothing.
    fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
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

/// The instances without a modpack, by name.
#[cfg(feature = "launcher")]
fn own_entries(cx: &mut App) -> Vec<InstanceInfo> {
    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    let own = instances.entries().iter().filter_map(|entry| match entry {
        Entry::Own(id) => instances.get(id).cloned(),
        Entry::Pack(_) => None,
    });
    let mut own: Vec<_> = own.collect();
    own.sort_by_cached_key(|info| info.instance.name.to_lowercase());
    own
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
        }
    }

    #[gpui::test]
    fn the_modpacks_come_in_once_read_and_then_only_a_new_one(cx: &mut gpui::TestAppContext) {
        use crate::test_app::{at_rest, comes_in, frame};
        const MS: std::time::Duration = std::time::Duration::from_millis(1);
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |window, cx| {
            let installer = cx.new(Installer::new);
            ModpackList::new(installer, window, cx)
        });
        let found = |packs: Vec<LocalModpack>, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                LocalPacks::global(cx).update(cx, |local, cx| local.found(Ok(packs), cx));
            });
            cx.run_until_parked();
        };
        let top = |name: &'static str, cx: &mut gpui::VisualTestContext| {
            cx.debug_bounds(name).expect(name).top()
        };
        let (alpha, beta, gamma) = (
            pack("Alpha", false),
            pack("Beta", false),
            pack("Gamma", false),
        );
        assert!(cx.debug_bounds("list-status").is_some());
        found(vec![alpha.clone(), gamma.clone()], &mut cx);
        assert!((comes_in("pack-0", &mut cx) + 8.).abs() < 1.);

        // Another version of one, then one that was made just now.
        let mut newer = gamma.clone();
        newer.version = "1.21.4".into();
        found(vec![alpha.clone(), newer.clone()], &mut cx);
        assert!(!frame(&mut cx, MS));
        let first = top("pack-0", &mut cx);
        found(vec![alpha.clone(), beta, newer.clone()], &mut cx);
        frame(&mut cx, MS);
        let last = top("pack-2", &mut cx);
        assert_eq!(top("pack-0", &mut cx), first);
        assert!((comes_in("pack-1", &mut cx) + 24.).abs() < 1.);
        assert_eq!(top("pack-2", &mut cx), last);

        // The applied one, as its large card.
        found(vec![alpha, pack("Beta", true), newer], &mut cx);
        let row = top("pack-1", &mut cx);
        assert!((comes_in("applied-pack", &mut cx) + 24.).abs() < 1.);
        assert_eq!(top("pack-1", &mut cx), row);

        cx.update(|_, cx| cx.set_reduce_motion(true));
        found(vec![pack("Delta", true)], &mut cx);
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
            let packs = Ok(packs.collect());
            cx.update(|_, cx| {
                LocalPacks::global(cx).update(cx, |local, cx| local.found(packs, cx));
            });
            cx.run_until_parked();
            list.update(&mut cx, |list, _| {
                let first = match &list.packs[0] {
                    Pack::Local(pack) => pack.name.clone(),
                    Pack::Cloud(_) | Pack::Both(..) => unreachable!(),
                };
                (first, list.list.state.clone())
            })
        };

        let (first, state) = show(0);
        assert_eq!(first, "Pack 00");
        let place = ListOffset {
            item_ix: 8,
            offset_in_item: px(30.),
        };
        state.scroll_to(place);
        let (first, state) = show(12);
        assert_eq!(first, "Pack 12", "the applied one comes first");
        let after = state.logical_scroll_top();
        assert_eq!(after.item_ix, place.item_ix);
        assert_eq!(after.offset_in_item, place.offset_in_item);
    }
}
