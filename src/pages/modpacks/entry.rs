//! The page of an entry while the launcher is shown: what it is and does, the
//! buttons that its row has, and on tabs what can be done with a modpack, its
//! mods, the worlds, how the game starts and what it prints. What each tab has is a view of its own, which
//! `scroll.rs` puts on the page.

use std::sync::Arc;

use gpui::{
    AnyView, App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::models::LocalModpack;
use quadrant_host::launcher::InstanceInfo;

use self::scroll::{Scroll, Top};
use super::{
    ModpacksPage, View,
    entry_cards::Head,
    list::{ModpackList, Shown},
    manage::{self, Manage},
    op::Op,
};
use crate::{
    i18n::{t, t_with},
    instances::{self, Instances, entries::Entry, mismatch},
    launcher,
    loadable::Loadable,
    local_packs::LocalPacks,
    motion::{self, Coming, Leaving, Ride},
    ops::{Ended, InFlight},
    pages::{
        entry_tabs::{LogTab, Screenshots, Worlds, mods::ModsTab},
        instances::{GamePage, Searched, Whose},
        modpack_view::ModpackView,
        pack_ui::{Back, Gone, back_button, header_bar, header_notes, unreadable_notice},
        search::controls::tab_row,
    },
    play_together::{Together, host},
    social,
    theme::Tone,
    widgets::{self, Button},
};

mod scroll;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Manage,
    Mods,
    Worlds,
    Screenshots,
    GameSettings,
    Log,
}

impl Tab {
    const ALL: [Self; 6] = [
        Self::Manage,
        Self::Mods,
        Self::Worlds,
        Self::Screenshots,
        Self::GameSettings,
        Self::Log,
    ];

    /// What the tests call it, and what the locales do.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::Manage => ("tabManage", "manage"),
            Self::Mods => ("tabMods", "mods"),
            Self::Worlds => ("tabWorlds", "worlds"),
            Self::Screenshots => ("tabScreenshots", "tabScreenshots"),
            Self::GameSettings => ("tabGameSettings", "gameSettings"),
            Self::Log => ("tabLog", "tabLog"),
        }
    }
}

enum Of {
    /// The modpack as it was read last, and its mods.
    Pack(Arc<LocalModpack>, Entity<ModsTab>),
    /// The instance with this id, as it was read last. One that was made just
    /// now may not have been read yet.
    Own(String, Option<Box<InstanceInfo>>),
}

pub struct EntryPage {
    of: Of,
    /// Whether the list had the entry, which is gone if it hasn't any more.
    seen: bool,
    /// The name that the modpack has now, until the list has it too.
    renamed: Option<String>,
    tab: Tab,
    /// The tile of the open tab.
    ride: Ride,
    /// The tab that was open before, until it has made way for this one.
    leaving: Leaving<Tab>,
    /// The open tab, where nothing of its own brings in what it shows. The first
    /// one comes with the page.
    coming: Coming<()>,
    /// The header and the tabs, as each [`Tab`] has them.
    tops: [AnyView; 6],
    /// The tabs' own, by [`Tab`]. Each tab draws them in a view of its own, which
    /// would forget who had the focus.
    tab_focus: [FocusHandle; 6],
    scroll: Scroll,
    list: Entity<ModpackList>,
    /// The instance that the following are about.
    plays: Option<String>,
    manage: Option<Entity<Manage>>,
    whose: Option<Entity<Whose>>,
    worlds: Option<Entity<Worlds>>,
    screenshots: Option<Entity<Screenshots>>,
    settings: Option<Entity<GamePage>>,
    log: Option<Entity<LogTab>>,
}

impl EventEmitter<Back> for EntryPage {}
impl EventEmitter<Gone> for EntryPage {}

/// The mods of `modpack`, as a tab of its page.
fn with_mods(
    modpack: Arc<LocalModpack>,
    list: &Entity<ModpackList>,
    window: &mut Window,
    cx: &mut App,
) -> Of {
    let elsewhere = list.update(cx, |list, cx| list.elsewhere(&modpack.name, cx));
    let mods = cx.new(|cx| {
        let mut mods = ModsTab::new(modpack.name.clone(), window, cx);
        mods.show_sync_panel(elsewhere.sync_panel, cx);
        mods
    });
    Of::Pack(modpack, mods)
}

impl EntryPage {
    fn new(
        of: Of,
        tab: Tab,
        list: Entity<ModpackList>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let instances = Instances::global(cx);
        cx.observe_in(&instances, window, |this, _, window, cx| {
            this.follow(window, cx)
        })
        .detach();
        let packs = LocalPacks::global(cx);
        cx.observe_in(&packs, window, |this, _, window, cx| {
            this.follow(window, cx)
        })
        .detach();
        let ops = InFlight::<Op>::follow(cx);
        cx.subscribe_in(&ops, window, Self::op_ended).detach();
        InFlight::<instances::Op>::follow(cx);
        let together = Together::global(cx);
        cx.observe(&together, |_, _, cx| cx.notify()).detach();
        // Its header is what the list has on a card.
        cx.observe(&list, |_, _, cx| cx.notify()).detach();
        let prism = list.read(cx).cards.prism.clone();
        cx.observe(&prism, |_, _, cx| cx.notify()).detach();
        let page = cx.entity().downgrade();
        let tops = Tab::ALL.map(|of| {
            let page = page.clone();
            cx.new(|_| Top { page, of }).into()
        });
        let mut this = Self {
            of,
            seen: false,
            renamed: None,
            tab,
            ride: Ride::default(),
            leaving: Leaving::default(),
            coming: Coming::default(),
            tops,
            tab_focus: std::array::from_fn(|_| cx.focus_handle()),
            scroll: Scroll::default(),
            list,
            plays: None,
            manage: None,
            whose: None,
            worlds: None,
            screenshots: None,
            settings: None,
            log: None,
        };
        this.follow(window, cx);
        this
    }

    pub fn shown(&self) -> Shown {
        match &self.of {
            Of::Pack(modpack, _) => Shown::Local(modpack.name.clone()),
            Of::Own(id, _) => Shown::Own(id.clone()),
        }
    }

    pub fn name(&self) -> Option<SharedString> {
        match &self.of {
            Of::Pack(modpack, _) => Some(modpack.name.clone().into()),
            Of::Own(_, info) => Some(info.as_ref()?.instance.name.clone().into()),
        }
    }

    /// The view of the modpack's mods, unless the entry has no modpack.
    pub fn mods(&self) -> Option<&Entity<ModsTab>> {
        match &self.of {
            Of::Pack(_, mods) => Some(mods),
            Of::Own(..) => None,
        }
    }

    /// What is open isn't seen any more.
    pub fn hidden(&self, cx: &mut Context<Self>) {
        match (self.tab, self.mods(), &self.manage) {
            (Tab::Mods, Some(mods), _) => mods.update(cx, |mods, cx| mods.hidden(cx)),
            (Tab::Manage, _, Some(manage)) => manage.update(cx, |manage, cx| manage.hidden(cx)),
            _ => {}
        }
    }

    /// The view of what the Manage tab shows, once it was opened.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn manage(&self) -> Option<Entity<Manage>> {
        self.manage.clone()
    }

    fn modpack(&self) -> Option<&Arc<LocalModpack>> {
        match &self.of {
            Of::Pack(modpack, _) => Some(modpack),
            Of::Own(..) => None,
        }
    }

    #[cfg(feature = "screenshot")]
    pub fn settings(&self) -> Option<Entity<GamePage>> {
        self.settings.clone()
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match (self.tab, self.mods(), &self.log) {
            (Tab::Mods, Some(mods), _) => {
                mods.update(cx, |mods, cx| mods.focus_search(window, cx));
            }
            (Tab::Log, _, Some(log)) => log.update(cx, |log, cx| log.focus_search(window, cx)),
            (Tab::GameSettings, ..) => {
                if let Some(settings) = &self.settings {
                    settings.update(cx, |settings, cx| settings.focus_search(window, cx));
                }
            }
            _ => {}
        }
    }

    /// Leaves what the open tab shows in place of its list.
    pub fn back(&self, cx: &mut Context<Self>) -> bool {
        match (self.tab, self.mods(), &self.worlds) {
            (Tab::Mods, Some(mods), _) => mods.update(cx, |mods, cx| mods.back(cx)),
            (Tab::Worlds, _, Some(worlds)) => worlds.update(cx, |worlds, cx| worlds.back(cx)),
            _ => false,
        }
    }

    /// Reads what the open tab shows again, which the game and whoever is in its
    /// folder change.
    pub fn revalidate(&self, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Worlds => {
                if let Some(worlds) = &self.worlds {
                    worlds.update(cx, |worlds, cx| worlds.revalidate(cx));
                }
            }
            Tab::Screenshots => {
                if let Some(screenshots) = &self.screenshots {
                    screenshots.update(cx, |screenshots, cx| screenshots.revalidate(cx));
                }
            }
            Tab::GameSettings => {
                if let Some(settings) = &self.settings {
                    settings.update(cx, |settings, cx| settings.revalidate(cx));
                }
            }
            Tab::Manage | Tab::Mods | Tab::Log => {}
        }
    }

    /// The tabs that the entry has. A modpack that wasn't played yet has no game
    /// to set up or to hear of.
    fn tabs(&self) -> &'static [Tab] {
        match (&self.of, &self.plays) {
            (Of::Pack(..), None) => &[Tab::Manage, Tab::Mods, Tab::Worlds],
            (Of::Pack(..), Some(_)) => &[
                Tab::Manage,
                Tab::Mods,
                Tab::Worlds,
                Tab::Screenshots,
                Tab::GameSettings,
                Tab::Log,
            ],
            (Of::Own(..), _) => &[Tab::Worlds, Tab::Screenshots, Tab::GameSettings, Tab::Log],
        }
    }

    pub fn show_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let is_other = self.tab != tab;
        let scrolled = self.top_scrolled(cx);
        let before = self.tab;
        if is_other {
            self.hidden(cx);
        }
        self.tab = tab;
        self.revalidate(cx);
        self.fill_tab(window, cx);
        if is_other {
            self.take_turns(before, scrolled, cx);
        }
        cx.notify();
    }

    /// Makes what the open tab shows. Some of it asks the network, so it isn't
    /// made before.
    fn fill_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs().contains(&self.tab) {
            self.tab = match self.of {
                Of::Pack(..) => Tab::Mods,
                Of::Own(..) => self.tabs()[0],
            };
        }
        let id = self.plays.clone();
        match (self.tab, id) {
            (Tab::Manage, _) if self.manage.is_none() => {
                let name = self.modpack().map(|modpack| modpack.name.clone());
                let cloud = self.list.read(cx).cards.cloud.clone();
                self.manage =
                    name.map(|name| cx.new(|cx| Manage::new(name, Some(cloud), window, cx)));
            }
            (Tab::Worlds, id) if self.whose.is_none() => {
                let pack = self.modpack().map(|modpack| modpack.name.clone());
                let whose = cx.new(|cx| Whose::new(pack.clone(), id.clone(), cx));
                self.whose = Some(whose.clone());
                let top = self.top(Tab::Worlds);
                self.worlds = id.map(|id| {
                    cx.new(|cx| {
                        let worlds = Worlds::new(id, window, cx).of(pack);
                        worlds.below(top).above(whose.into())
                    })
                });
            }
            (Tab::Screenshots, Some(id)) if self.screenshots.is_none() => {
                let top = self.top(Tab::Screenshots);
                self.screenshots = Some(cx.new(|cx| Screenshots::new(id, window, cx).below(top)));
            }
            (Tab::GameSettings, Some(id)) if self.settings.is_none() => {
                let pack = self.modpack().map(|modpack| modpack.name.clone());
                let settings = cx.new(|cx| GamePage::new(id, pack, window, cx));
                cx.subscribe_in(&settings, window, |this, _, _: &Searched, window, cx| {
                    this.scroll.leave_top(window);
                    cx.notify();
                })
                .detach();
                self.settings = Some(settings);
            }
            (Tab::Log, Some(id)) if self.log.is_none() => {
                self.log = Some(cx.new(|cx| LogTab::new(id, window, cx)));
            }
            _ => {}
        }
    }

    /// Shows the entry as it is now, which the user, another page or the command
    /// line changed.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let is_listed = match self.of {
            Of::Pack(..) => self.follow_pack(window, cx),
            Of::Own(..) => self.follow_own(window, cx),
        };
        if let Some(mods) = self.mods() {
            let top = self.top(Tab::Mods);
            mods.update(cx, |mods, cx| mods.set_top(top, cx));
        }
        if is_listed {
            self.follow_instance(cx);
        }
        self.fill_tab(window, cx);
    }

    /// Says whether the modpack is in the list, which it can miss for a moment
    /// while its name changes.
    fn follow_pack(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Of::Pack(known, _) = &mut self.of else {
            return false;
        };
        let name = self.renamed.as_ref().unwrap_or(&known.name).clone();
        let packs = LocalPacks::global(cx);
        let packs = packs.read(cx);
        if let Some(modpack) = packs.named(&name).cloned() {
            self.seen = true;
            if self.renamed.take().is_some() {
                self.of = with_mods(modpack, &self.list, window, cx);
                self.manage = None;
                self.whose = None;
                self.settings = None;
            } else {
                *known = modpack;
            }
            return true;
        }
        let are_read = matches!(packs.packs(), Loadable::Ready(_));
        let changes = self.renamed.is_some()
            || InFlight::<Op>::is_any(
                cx,
                |op| matches!(op, Op::Update { from, .. } if *from == name),
            );
        if self.seen && are_read && !changes {
            cx.emit(Gone);
        }
        false
    }

    /// Says whether the instance is in the list. One that a modpack is played
    /// with by now is shown as that.
    fn follow_own(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Of::Own(id, known) = &mut self.of else {
            return false;
        };
        let instances = Instances::global(cx);
        let instances = instances.read(cx);
        if let Some(info) = instances.get(id) {
            self.seen = true;
            *known = Some(Box::new(info.clone()));
        } else if self.seen && instances.is_ready() {
            cx.emit(Gone);
            return false;
        }
        let Some(Entry::Pack(entry)) = instances.entry_with(id) else {
            // It is what the tabs are about, even before it is in the list.
            return true;
        };
        let pack = entry.pack.clone();
        let packs = LocalPacks::global(cx);
        if let Some(modpack) = packs.read(cx).named(&pack).cloned() {
            self.of = with_mods(modpack, &self.list, window, cx);
            self.whose = None;
            self.settings = None;
        }
        true
    }

    fn follow_instance(&mut self, cx: &mut Context<Self>) {
        let instances = Instances::global(cx);
        let instances = instances.read(cx);
        let plays = match self.shown() {
            Shown::Own(id) => Some(id),
            Shown::Local(name) => match instances.entry_for(&name) {
                Entry::Pack(entry) => entry.plays,
                Entry::Own(id) => Some(id),
            },
            Shown::Cloud(_) => None,
        };
        // A modpack's new name is known before the instances are read with it.
        let is_unsure = plays.is_none() && !instances.is_known();
        if plays == self.plays || is_unsure {
            return;
        }
        self.plays = plays;
        self.whose = None;
        self.worlds = None;
        self.screenshots = None;
        self.settings = None;
        self.log = None;
    }

    fn op_ended(
        &mut self,
        _: &Entity<InFlight<Op>>,
        ended: &Ended<Op>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (Op::Update { from, to }, Ok(_)) = (&ended.op, &ended.result)
            && *from != to.name
            && self.shown() == Shown::Local(from.clone())
        {
            manage::renamed(from, &to.name, cx);
            self.renamed = Some(to.name.clone());
            self.follow(window, cx);
        }
    }

    fn head(&self, cx: &mut Context<Self>) -> Option<Head> {
        self.list.update(cx, |list, cx| match &self.of {
            Of::Pack(modpack, _) => Some(list.pack_head(modpack, cx)),
            Of::Own(_, info) => Some(list.cards.own_head(info.as_ref()?, cx)),
        })
    }

    fn render_header(
        &self,
        head: Head,
        notes: Vec<Div>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let back = back_button("backToList", cx);
        let is_busy = head.activity.is_some();
        let invite = self.invite_button(cx);
        // It comes in as the game does something.
        let activity = div()
            .when(is_busy, |line| line.pt_3())
            .children(head.activity.map(|activity| {
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_3()
                    .justify_between()
                    .child(div().flex_1().min_w_0().child(activity))
                    .children(invite)
            }));
        header_bar(Some(back), head.about, head.buttons)
            .debug_selector(|| "entry-header".into())
            .child(motion::arriving(
                activity,
                "activity",
                is_busy,
                motion::PART,
            ))
            .children(head.server.map(|server| div().pt_4().child(server)))
            .children(header_notes(notes))
    }

    /// For a game with a world that friends can come into.
    fn invite_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        let id = self.plays.clone()?;
        let together = Together::global(cx);
        let together = together.read(cx);
        if !social::can_play_together(cx) || together.world_of(&id).is_none() {
            return None;
        }
        let label = match together.hosts(&id) {
            true => "manageWorld",
            false => "inviteFriends",
        };
        let button =
            widgets::small_pill_button("invite-friends", Tone::Positive, t(label), None, cx)
                .debug_selector(|| "invite-friends".into())
                .on_click(move |_, window, cx| host::open(&id, window, cx));
        Some(button)
    }

    /// What is wrong with the modpack, or with the mods that the game would
    /// have.
    fn render_notes(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let instances = Instances::global(cx);
        let instances = instances.read(cx);
        let info = self.plays.as_ref().and_then(|id| instances.get(id));
        let (broken, info) = match &self.of {
            // Another modpack that is played with the instance may have been last.
            Of::Pack(modpack, _) => {
                let is_its = |info: &&InstanceInfo| info.modpack.as_ref() == Some(&modpack.name);
                (unreadable_notice(modpack), info.filter(is_its))
            }
            Of::Own(..) => (None, info),
        };
        let info = info.cloned();
        let mods = info.and_then(|info| render_mods_note(&info, cx));
        broken.into_iter().chain(mods).collect()
    }

    fn render_tabs(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tabs = self.tabs().iter();
        let tabs = tabs.map(|&tab| (tab, tab.names(), &self.tab_focus[tab as usize]));
        tab_row(tabs, self.tab, Self::show_tab, &self.ride, window, cx)
    }

    /// The header and the tabs, once the entry is known.
    fn render_top(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let head = self.head(cx)?;
        let notes = self.render_notes(cx);
        let top = v_flex()
            .child(self.render_header(head, notes, cx))
            .child(self.render_tabs(window, cx));
        Some(top)
    }
}

impl Render for EntryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "entry-page".into())
            .size_full()
            .child(self.render_tab_pages(window, cx))
    }
}

/// What is wrong with the instance's mods, and how to mend it.
fn render_mods_note(info: &InstanceInfo, cx: &mut Context<EntryPage>) -> Option<Div> {
    let (name, text, button, label, op) = match mismatch::note(info) {
        Some(text) => {
            let op = mismatch::take_game(info);
            ("other-game", text, "take-game", "modpackTakeGame", op)
        }
        None => {
            let stray = info.stray_mods.as_ref()?;
            let text = if stray.is_there {
                let path = stray.target.display().to_string();
                t_with("instanceModpackElsewhere", &[("path", &path)])
            } else {
                let name = stray.target.file_name().unwrap_or_default();
                let name = name.to_string_lossy();
                t_with("instanceModpackGone", &[("name", &name)])
            };
            let op = instances::Op::DetachModpack(info.instance.id().to_string());
            ("stray-mods", text, "own-mods", "instanceOwnMods", op)
        }
    };
    let busy = InFlight::<instances::Op>::global(cx).read(cx).waits(&op);
    let info = info.clone();
    let button = widgets::pill_button(button, Tone::Control, t(label), None, cx)
        .debug_selector(move || button.into())
        .loading(busy)
        .on_click(move |_, window, cx| {
            if info.made_for.is_none() {
                InFlight::start(op.clone(), cx);
                return;
            }
            let (op, id) = (op.clone(), info.instance.id().to_string());
            let then = move |take, _: &mut Window, cx: &mut App| {
                if take {
                    let op = op.clone();
                    let start = |cx: &mut App| {
                        InFlight::start(op, cx);
                    };
                    Instances::settle(&id, start, cx);
                }
            };
            mismatch::ask_about(&info, then, window, cx);
        });
    Some(
        widgets::note_with(widgets::note_of_names(text), Some(button))
            .debug_selector(move || name.into()),
    )
}

impl ModpacksPage {
    /// Shows a tab of the entry that the instance with this id is in. What it
    /// does and prints is of the modpack that it has now, if others share it.
    pub fn open_instance(
        &mut self,
        id: String,
        tab: Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let instances = Instances::global(cx);
        let instances = instances.read(cx);
        let shown = match (instances.plays(&id), instances.entry_with(&id)) {
            (Some(pack), _) => Shown::Local(pack.to_string()),
            (None, Some(Entry::Pack(entry))) => Shown::Local(entry.pack.clone()),
            _ => Shown::Own(id),
        };
        self.open_entry(shown, tab, window, cx);
    }

    pub(super) fn open_entry(
        &mut self,
        shown: Shown,
        tab: Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_shown = launcher::is_shown(cx);
        match shown {
            Shown::Local(name) => {
                let packs = LocalPacks::global(cx);
                match packs.read(cx).named(&name).cloned() {
                    Some(modpack) if is_shown => self.open_pack(modpack, tab, window, cx),
                    Some(modpack) => self.open_details(modpack, window, cx),
                    None => {}
                }
            }
            // It was asked for just before the launcher was hidden.
            Shown::Own(_) if !is_shown => {}
            Shown::Own(id) => {
                if !self.turn_to(&Shown::Own(id.clone()), tab, window, cx) {
                    let view = self.entry_view(Of::Own(id, None), tab, window, cx);
                    self.show(view, cx);
                }
            }
            Shown::Cloud(_) => {}
        }
    }

    pub(super) fn open_pack(
        &mut self,
        modpack: Arc<LocalModpack>,
        tab: Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.turn_to(&Shown::Local(modpack.name.clone()), tab, window, cx) {
            let of = with_mods(modpack, &self.list, window, cx);
            let view = self.entry_view(of, tab, window, cx);
            self.show(view, cx);
        }
    }

    /// Shows the tab if this entry's page is open, or says that it isn't.
    fn turn_to(
        &mut self,
        shown: &Shown,
        tab: Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let View::Entry { view, .. } = &self.view else {
            return false;
        };
        let is_open = view.read(cx).shown() == *shown;
        if is_open {
            view.update(cx, |view, cx| view.show_tab(tab, window, cx));
        }
        is_open
    }

    fn entry_view(
        &mut self,
        of: Of,
        tab: Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> View {
        let list = self.list.clone();
        let view = cx.new(|cx| EntryPage::new(of, tab, list, window, cx));
        let events = [
            cx.subscribe(&view, |this, _, _: &Back, cx| this.show(View::List, cx)),
            cx.subscribe(&view, |this, _, _: &Gone, cx| this.drop_view(cx)),
        ];
        View::Entry {
            view,
            _events: events,
        }
    }

    /// Has a modpack's open mods be a tab of its page, or its Details again if
    /// the launcher is hidden now, when what has no modpack has no page. The
    /// rest stays as it is.
    pub(super) fn follow_launcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list
            .update(cx, |list, cx| list.follow_launcher(window, cx));
        let is_shown = launcher::is_shown(cx);
        match &self.view {
            View::Details { view, .. } if is_shown => {
                let view = view.read(cx);
                let of = Of::Pack(view.modpack().clone(), view.mods().clone());
                let tab = match view.manages() {
                    true => Tab::Manage,
                    false => Tab::Mods,
                };
                self.view = self.entry_view(of, tab, window, cx);
                self.follow_details(cx);
            }
            View::Entry { view, .. } if !is_shown => match &view.read(cx).of {
                Of::Pack(modpack, mods) => {
                    let (modpack, mods) = (modpack.clone(), mods.clone());
                    let manages = view.read(cx).tab == Tab::Manage;
                    let view = cx.new(|cx| ModpackView::with_mods(modpack, mods, None, window, cx));
                    self.view = Self::details_view(view.clone(), cx);
                    self.follow_details(cx);
                    if manages {
                        view.update(cx, |view, cx| view.show_manage(window, cx));
                    }
                }
                Of::Own(..) => self.drop_view(cx),
            },
            _ => {}
        }
        if !is_shown && matches!(self.leaving, Some(View::Entry { .. })) {
            self.leaving = None;
            self.flight = None;
        }
        cx.notify();
    }
}
