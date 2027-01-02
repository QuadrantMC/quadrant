//! One local modpack with its mods, where no page of its own has them: the
//! Current modpack page shows the applied pack in it, and a pack's Details on
//! the Apply page opens it. What the pack is and the tabs stand over its
//! [`ModsTab`] and its [`Manage`], and scroll away with either.

use std::{cell::Cell, rc::Rc, sync::Arc};

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, canvas, div,
    point, px,
};
use gpui_component::scroll::ScrollableElement as _;
use quadrant_core::models::LocalModpack;

use crate::{
    loadable::Loadable,
    local_packs::LocalPacks,
    motion::{BESIDE, Coming, Leaving, Ramp, Ride},
    ops::{Ended, InFlight},
    pages::{
        entry_tabs::mods::ModsTab,
        modpacks::{
            CloudList, Op, find_tag,
            manage::{self, Manage},
        },
        notes,
        pack_ui::{
            Back, Badge, Gone, about, back_button, facts, header_bar, header_notes, sync_dates,
            unreadable_notice,
        },
        search::controls::tab_row,
    },
};

/// Where else a pack is, as the list says too.
#[derive(Clone, Default, PartialEq)]
pub struct Elsewhere {
    /// When its Quadrant Sync copy was synced, if it has one.
    pub synced_at: Option<DateTime<Utc>>,
    /// Who shares that copy, and what can be done with it.
    pub sync_panel: Option<AnyView>,
    /// The Prism Launcher instances it is applied to, in a sentence.
    pub prism: Option<SharedString>,
    /// What else is in Quadrant Sync.
    pub cloud: Option<Entity<CloudList>>,
}

/// What of the modpack is shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Manage,
    Mods,
}

impl Part {
    const ALL: [Self; 2] = [Self::Manage, Self::Mods];

    /// What the tests call its tab, and what the locales do.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::Manage => ("tabManage", "manage"),
            Self::Mods => ("tabMods", "mods"),
        }
    }
}

/// What the header says of `modpack`, and in Details also where `elsewhere` it
/// is.
fn details(
    modpack: &LocalModpack,
    elsewhere: Option<&Elsewhere>,
    cx: &App,
) -> impl IntoElement + use<> {
    let in_sync = elsewhere.and_then(|elsewhere| elsewhere.synced_at);
    let synced = match elsewhere {
        Some(_) => in_sync.is_some(),
        None => modpack.synced_at().is_some(),
    };
    let badges = [
        (modpack.is_applied, Badge::Applied),
        (elsewhere.is_some(), Badge::Local),
        (synced, Badge::Synced),
    ];
    let badges = badges
        .into_iter()
        .filter(|(has, _)| *has)
        .map(|(_, badge)| badge.element());
    let prism = elsewhere.and_then(|elsewhere| elsewhere.prism.clone());
    about(
        &modpack.name,
        facts(modpack.mod_loader, &modpack.version, Some(&modpack.mods)),
        badges,
        sync_dates(modpack, in_sync).into_iter().chain(prism),
    )
    .children(notes::in_header(&modpack.notes.pack, find_tag, cx))
}

pub struct ModpackView {
    modpack: Arc<LocalModpack>,
    /// Where else the pack is, in Details.
    elsewhere: Option<Elsewhere>,
    /// The name that the modpack has now, until the list has it too.
    renamed: Option<String>,
    /// Whether the list had the modpack, which is gone if it hasn't any more.
    seen: bool,
    part: Part,
    /// The tile of the open tab.
    ride: Ride,
    /// The tab that was open before, until it has made way for this one.
    leaving: Leaving<Part>,
    /// What the Manage tab shows, as that is opened.
    coming: Coming<()>,
    /// The tabs' own. Each part draws them in a view of its own, which would
    /// forget who had the focus.
    tab_focus: [FocusHandle; 2],
    /// The header and the tabs, as each [`Part`] has them.
    tops: [AnyView; 2],
    /// How high they were drawn last.
    top_height: Rc<Cell<Pixels>>,
    mods: Entity<ModsTab>,
    /// Made once its tab is opened.
    manage: Option<Entity<Manage>>,
    /// Of [`Self::manage`] with what is over it.
    scroll: ScrollHandle,
}

impl EventEmitter<Back> for ModpackView {}
impl EventEmitter<Gone> for ModpackView {}

impl ModpackView {
    /// Follows its pack's manifest in [`LocalPacks`] for as long as it lives.
    pub fn new(
        modpack: Arc<LocalModpack>,
        elsewhere: Option<Elsewhere>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mods = cx.new(|cx| ModsTab::new(modpack.name.clone(), window, cx));
        Self::with_mods(modpack, mods, elsewhere, window, cx)
    }

    /// With the view of the mods that another page had.
    pub fn with_mods(
        modpack: Arc<LocalModpack>,
        mods: Entity<ModsTab>,
        elsewhere: Option<Elsewhere>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let packs = LocalPacks::global(cx);
        cx.observe_in(&packs, window, |this, _, window, cx| {
            this.follow(window, cx)
        })
        .detach();
        let ops = InFlight::<Op>::follow(cx);
        cx.subscribe_in(&ops, window, |this, _, ended: &Ended<Op>, window, cx| {
            if let (Op::Update { from, to }, Ok(_)) = (&ended.op, &ended.result)
                && *from != to.name
                && *from == this.modpack.name
            {
                manage::renamed(from, &to.name, cx);
                this.renamed = Some(to.name.clone());
                this.follow(window, cx);
            }
        })
        .detach();
        let page = cx.entity().downgrade();
        let mut this = Self {
            modpack,
            elsewhere,
            renamed: None,
            seen: false,
            part: Part::Mods,
            ride: Ride::default(),
            leaving: Leaving::default(),
            coming: Coming::default(),
            tab_focus: std::array::from_fn(|_| cx.focus_handle()),
            tops: Part::ALL.map(|of| {
                let page = page.clone();
                cx.new(|_| Top { page, of }).into()
            }),
            top_height: Rc::default(),
            mods,
            manage: None,
            scroll: ScrollHandle::new(),
        };
        this.head_mods(cx);
        this.follow(window, cx);
        this
    }

    /// Has the mods say what is over them.
    fn head_mods(&mut self, cx: &mut Context<Self>) {
        let panel = self.elsewhere.as_ref();
        let panel = panel.and_then(|it| it.sync_panel.clone());
        let top = self.tops[Part::Mods as usize].clone();
        self.mods.update(cx, |mods, cx| {
            mods.show_sync_panel(panel, cx);
            mods.set_top(top, cx);
        });
    }

    /// Takes the modpack as it is now, which may have another name or be gone.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.renamed.as_ref().unwrap_or(&self.modpack.name).clone();
        let packs = LocalPacks::global(cx);
        let packs = packs.read(cx);
        if let Some(modpack) = packs.named(&name).cloned() {
            self.seen = true;
            if self.renamed.take().is_some() {
                self.mods = cx.new(|cx| ModsTab::new(name, window, cx));
                self.head_mods(cx);
                self.manage = None;
            } else if Arc::ptr_eq(&modpack, &self.modpack) {
                return;
            }
            self.modpack = modpack;
            self.fill(window, cx);
            return cx.notify();
        }
        let are_read = matches!(packs.packs(), Loadable::Ready(_));
        if self.seen && are_read && self.renamed.is_none() && self.new_name(cx).is_none() {
            cx.emit(Gone);
        }
    }

    /// What the modpack will be called, while its name changes.
    fn new_name(&self, cx: &mut App) -> Option<String> {
        let ops = InFlight::<Op>::global(cx);
        ops.read(cx).iter().find_map(|op| match op {
            Op::Update { from, to } if *from == self.modpack.name => Some(to.name.clone()),
            _ => None,
        })
    }

    /// Whether it shows the modpack `name`, or the one that has this name now.
    pub fn is_of(&self, name: &str, cx: &mut Context<Self>) -> bool {
        self.modpack.name == name
            || self.renamed.as_deref() == Some(name)
            || self.new_name(cx).as_deref() == Some(name)
    }

    /// Makes what the open tab shows.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.part == Part::Manage && self.manage.is_none() {
            let cloud = self.elsewhere.as_ref().and_then(|it| it.cloud.clone());
            let name = self.modpack.name.clone();
            self.manage = Some(cx.new(|cx| Manage::new(name, cloud, window, cx)));
        }
    }

    fn show_part(&mut self, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        if part == self.part {
            return;
        }
        let scrolled = self.top_scrolled(cx);
        self.hidden(cx);
        let is_left = (part as usize) < self.part as usize;
        let goes = BESIDE.from_left_if(!is_left);
        let comes = BESIDE.from_left_if(is_left);
        (self.leaving).leave(self.part, Ramp::resting(true), goes, cx);
        self.part = part;
        self.fill(window, cx);
        match part {
            Part::Mods => self.mods.update(cx, |mods, _| {
                mods.list().start_into_first(scrolled);
                mods.come_in(comes);
            }),
            Part::Manage => {
                self.coming.come((), comes);
                self.scroll.set_offset(point(px(0.), -scrolled));
            }
        }
        cx.notify();
    }

    /// How far what is over the open tab is scrolled.
    fn top_scrolled(&self, cx: &mut Context<Self>) -> Pixels {
        match self.part {
            Part::Mods => self.mods.update(cx, |mods, _| mods.list().first_scrolled()),
            Part::Manage => {
                let scrolled = -self.scroll.offset().y;
                let head = self.scroll.bounds_for_item(0);
                match head.is_some_and(|head| scrolled < head.size.height) {
                    true => scrolled,
                    false => px(0.),
                }
            }
        }
    }

    #[cfg(feature = "launcher")]
    pub fn manages(&self) -> bool {
        self.part == Part::Manage
    }

    #[cfg(any(feature = "launcher", feature = "screenshot"))]
    pub fn show_manage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_part(Part::Manage, window, cx);
    }

    /// The view of what the Manage tab shows, once it was opened.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn manage(&self) -> Option<Entity<Manage>> {
        self.manage.clone()
    }

    /// Leaves what the open tab shows in place of its own.
    pub fn back(&self, cx: &mut Context<Self>) -> bool {
        self.part == Part::Mods && self.mods.update(cx, |mods, cx| mods.back(cx))
    }

    /// What is open isn't seen any more.
    pub fn hidden(&self, cx: &mut Context<Self>) {
        match (self.part, &self.manage) {
            (Part::Mods, _) => self.mods.update(cx, |mods, cx| mods.hidden(cx)),
            (Part::Manage, Some(manage)) => manage.update(cx, |manage, cx| manage.hidden(cx)),
            (Part::Manage, None) => {}
        }
    }

    pub fn modpack(&self) -> &Arc<LocalModpack> {
        &self.modpack
    }

    pub fn mods(&self) -> &Entity<ModsTab> {
        &self.mods
    }

    pub fn show_elsewhere(&mut self, elsewhere: Elsewhere, cx: &mut Context<Self>) {
        if self.elsewhere.as_ref() == Some(&elsewhere) {
            return;
        }
        let panel = elsewhere.sync_panel.clone();
        self.mods
            .update(cx, |mods, cx| mods.show_sync_panel(panel, cx));
        self.elsewhere = Some(elsewhere);
        cx.notify();
    }

    /// The search is that of the mods.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_part(Part::Mods, window, cx);
        self.mods
            .update(cx, |mods, cx| mods.focus_search(window, cx));
    }
}

/// What the pack is, and the tabs under it, over the part `of` the page while
/// that is the open one. Over one that leaves there is as much space.
struct Top {
    page: WeakEntity<ModpackView>,
    of: Part,
}

impl Render for Top {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page.upgrade();
        if let Some(page) = page.filter(|page| page.read(cx).part != self.of) {
            return div().h(page.read(cx).top_height.get());
        }
        let (top, height) = (self.page)
            .update(cx, |page, cx| {
                let header = page.render_header(cx).into_any_element();
                let tabs = page.render_tabs(window, cx);
                ([header, tabs], page.top_height.clone())
            })
            .ok()
            .unzip();
        let measure = height.map(|height| {
            canvas(
                move |bounds, _, _| height.set(bounds.size.height),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        });
        div()
            .relative()
            .px_4()
            .pt_4()
            .pb_4()
            .children(top.into_iter().flatten())
            .children(measure)
    }
}

impl ModpackView {
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let elsewhere = self.elsewhere.as_ref();
        let back = elsewhere
            .is_some()
            .then(|| back_button("backToModpacks", cx));
        let details = details(&self.modpack, elsewhere, cx);
        header_bar(back, details, None::<AnyElement>)
            .debug_selector(|| "pack-header".into())
            .children(header_notes(unreadable_notice(&self.modpack)))
    }

    fn render_tabs(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tabs = Part::ALL.map(|part| (part, part.names(), &self.tab_focus[part as usize]));
        tab_row(tabs, self.part, Self::show_part, &self.ride, window, cx).into_any_element()
    }

    /// The page with the Manage tab open, which scrolls as one.
    fn render_manage(&self, manage: Entity<Manage>) -> Div {
        let body = div().w_full().child(manage);
        let body = self.coming.place(body, |_| true);
        let page = div()
            .id("manage-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .child(self.tops[Part::Manage as usize].clone()),
            )
            .child(body);
        div()
            .size_full()
            .child(page)
            .vertical_scrollbar(&self.scroll)
    }
}

impl Render for ModpackView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.coming.frame(window, cx);
        let leaving = self.leaving.frame(window, cx);
        let leaving = leaving.map(|(part, placed)| (*part, placed));
        // One that is opened again meanwhile is not two pages.
        let leaving = leaving.filter(|(part, _)| *part != self.part);
        let page = |part: Part| {
            let shown = match (part, self.manage.clone()) {
                (Part::Manage, Some(manage)) => self.render_manage(manage),
                _ => div().size_full().child(self.mods.clone()),
            };
            let page = div().id(("part", part as usize)).absolute().inset_0();
            page.child(shown)
        };
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(page(self.part))
            .children(leaving.map(|(part, placed)| placed.apply(page(part))))
    }
}
