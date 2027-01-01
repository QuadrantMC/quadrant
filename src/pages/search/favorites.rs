//! The favorites in Search: as the cards a search has, one kind of them or all,
//! and several at once to add to a modpack (`add.rs`).

mod add;

use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window,
    accesskit::{Role, Toggled},
    div, list,
    prelude::FluentBuilder as _,
    px, rems,
};
use gpui_component::{
    h_flex,
    input::{InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use quadrant_core::providers::Project;

use super::{controls, logic::ContentType, results::CardOpened};
use crate::{
    assets::MdIcon,
    favorites::FavoriteStore,
    i18n::{t, t_count},
    installs::{AddSeveral, Installs},
    mod_catalog::ModCatalog,
    motion::{CardId, Entrance},
    ops::{self, Ended, InFlight},
    pages::{
        mod_cards::Query,
        mod_grid::{self, CardSlot, GridList, Item, RowHeights, Rows, Shape},
        mod_ui::{CardPress, CardStatus, ModCard, Offer, OnCardPress, card_key, opening_card},
        pack_ui,
    },
    prefs::Prefs,
    theme::{self, Tone},
    widgets::{self, Round},
};

/// About one row of cards, for the scrollbar until rows are measured.
const ROW_HINT: Pixels = px(190.);

/// The user goes back to the search.
pub struct Left;

pub struct FavoritesView {
    store: Entity<FavoriteStore>,
    installs: Entity<Installs>,
    /// Each as its provider knows it, once that answered.
    cards: Vec<ModCard>,
    /// The favorites or the catalog changed since `cards` were made.
    stale: bool,
    /// Every kind without one.
    kind: Option<ContentType>,
    search: Entity<InputState>,
    /// What is ticked, while several are being chosen.
    selection: Option<Vec<Arc<Project>>>,
    /// The modpack they are chosen for, if the user came from there.
    target: Option<String>,
    /// The cards that are shown, as places in `cards`.
    found: Vec<usize>,
    list: GridList,
    heights: RowHeights,
    entrance: Entrance,
}

impl EventEmitter<CardOpened> for FavoritesView {}
impl EventEmitter<Left> for FavoritesView {}

/// Whether both are the same project of the same provider.
fn is_same(a: &Project, b: &Project) -> bool {
    (&a.source, &a.id) == (&b.source, &b.id)
}

impl FavoritesView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = FavoriteStore::global(cx);
        let catalog = ModCatalog::global(cx);
        cx.observe(&store, |this, _, cx| this.outdated(cx)).detach();
        cx.observe(&catalog, |this, _, cx| this.outdated(cx))
            .detach();
        let installs = Installs::global(cx);
        cx.observe(&installs, |_, _, cx| cx.notify()).detach();
        let adding = InFlight::<AddSeveral>::follow(cx);
        cx.subscribe(&adding, |this, _, ended: &Ended<AddSeveral>, cx| {
            if ended.result.is_ok() {
                this.selection = None;
                this.target = None;
                cx.notify();
            }
        })
        .detach();
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("findFavorite"))
                .clean_on_escape()
        });
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            this.search.update(cx, |search, cx| {
                search.set_placeholder(t("findFavorite"), window, cx);
            });
        })
        .detach();
        let mut entrance = Entrance::default();
        entrance.play(0);
        Self {
            store,
            installs,
            cards: Vec::new(),
            stale: true,
            kind: None,
            search,
            selection: None,
            target: None,
            found: Vec::new(),
            list: GridList::new(ROW_HINT),
            heights: RowHeights::default(),
            entrance,
        }
    }

    fn outdated(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        cx.notify();
    }

    /// Has several chosen to add to `modpack`.
    pub fn choose_for(&mut self, modpack: String, cx: &mut Context<Self>) {
        self.target = Some(modpack);
        self.start_choosing(cx);
    }

    fn start_choosing(&mut self, cx: &mut Context<Self>) {
        self.selection = Some(Vec::new());
        if self.kind == Some(ContentType::Modpacks) {
            self.kind = None;
        }
        self.entrance.play(0);
        cx.notify();
    }

    fn stop_choosing(&mut self, cx: &mut Context<Self>) {
        self.selection = None;
        self.target = None;
        self.entrance.play(0);
        cx.notify();
    }

    /// Stops choosing. Answers whether there was something to leave.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let was_choosing = self.selection.is_some();
        if was_choosing {
            self.stop_choosing(cx);
        }
        was_choosing
    }

    fn learn(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        let projects: Vec<_> = {
            let favorites = self.store.read(cx).all().iter();
            favorites.map(|it| Arc::new(Project::from(it))).collect()
        };
        let catalog = ModCatalog::global(cx);
        catalog.update(cx, |catalog, cx| {
            catalog.want(projects.iter().map(|it| &**it), cx)
        });
        let catalog = catalog.read(cx);
        let cards = projects.iter().map(|project| ModCard {
            project: catalog.record(project).clone(),
            twin: None,
            offer: Offer::Install,
        });
        self.cards = cards.collect();
        if let Some(selection) = &mut self.selection {
            let cards = self.cards.iter().map(|card| &card.project);
            selection.retain(|it| cards.clone().any(|card| is_same(card, it)));
        }
    }

    /// The cards there are to show before they are searched: only what a
    /// modpack can have while some are chosen for one.
    fn offered(&self) -> impl Iterator<Item = (usize, &ModCard)> {
        let choosing = self.selection.is_some();
        let cards = self.cards.iter().enumerate();
        cards.filter(move |(_, card)| !choosing || card.project.mod_type.is_in_modpacks())
    }

    /// The kinds to choose from, where there is more than one.
    fn kinds(&self) -> Vec<ContentType> {
        let is_there = |kind: &ContentType| {
            let mut offered = self.offered();
            offered.any(|(_, card)| card.project.mod_type == kind.mod_type())
        };
        let kinds: Vec<_> = ContentType::ALL.into_iter().filter(is_there).collect();
        match kinds.as_slice() {
            [_] => Vec::new(),
            _ => kinds,
        }
    }

    fn status(&self, card: &ModCard, cx: &App) -> CardStatus {
        let installs = self.installs.read(cx);
        CardStatus {
            running: installs.running(&card.project.id, None, cx),
            ..CardStatus::default()
        }
    }

    fn press(&mut self, _: CardPress, card: &ModCard, cx: &mut Context<Self>) {
        if card.project.distributable {
            let id = CardId::of(card.project.id.clone(), cx);
            let card = card.clone();
            cx.emit(CardOpened { card, id });
        }
    }

    fn is_chosen(&self, project: &Project) -> bool {
        let mut chosen = self.selection.iter().flatten();
        chosen.any(|it| is_same(it, project))
    }

    fn toggle(&mut self, project: &Arc<Project>, cx: &mut Context<Self>) {
        let Some(selection) = &mut self.selection else {
            return;
        };
        match selection.iter().position(|it| is_same(it, project)) {
            Some(place) => drop(selection.remove(place)),
            None => selection.push(project.clone()),
        }
        cx.notify();
    }
}

#[cfg(feature = "screenshot")]
impl FavoritesView {
    /// Ticks every favorite that is shown.
    pub fn choose_all(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown(cx).into_iter();
        self.selection = Some(shown.map(|ix| self.cards[ix].project.clone()).collect());
        cx.notify();
    }

    /// Asks where the ticked ones go.
    pub fn add_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.selection.clone().unwrap_or_default();
        add::open(chosen, self.target.clone(), window, cx);
    }
}

impl FavoritesView {
    fn bar(&self, cx: &mut Context<Self>) -> Div {
        let bar = h_flex().flex_none().px_6().pt_5().pb_4().gap_2p5();
        if let Some(selection) = &self.selection {
            return bar
                .debug_selector(|| "choosing-bar".into())
                .children(self.choosing_bar(selection, cx));
        }
        let back = widgets::round_button(
            "leave-favorites",
            Tone::Control,
            MdIcon::ArrowBack,
            Round::Toolbar,
            cx,
        )
        .debug_selector(|| "leave-favorites".into())
        .accessibility_label(t("backToSearch"))
        .tooltip(t("backToSearch"))
        .on_click(cx.listener(|_, _, _, cx| cx.emit(Left)));
        let search = self.search.clone();
        let clear = move |window: &mut Window, cx: &mut App| {
            pack_ui::clear_field(&search, window, cx);
        };
        let can_choose = self
            .cards
            .iter()
            .any(|card| card.project.mod_type.is_in_modpacks());
        let choose = widgets::pill_button(
            "choose-favorites",
            Tone::Positive,
            t("addToModpack"),
            None,
            cx,
        )
        .debug_selector(|| "choose-favorites".into())
        .on_click(cx.listener(|this, _, _, cx| this.start_choosing(cx)));
        bar.child(back)
            .when(!self.cards.is_empty(), |this| {
                this.child(pack_ui::find_field(
                    t("findFavorite"),
                    &self.search,
                    clear,
                    cx,
                ))
            })
            .children(can_choose.then_some(choose))
    }

    fn choosing_bar(&self, selection: &[Arc<Project>], cx: &mut Context<Self>) -> [AnyElement; 3] {
        let every: Vec<_> = {
            let shown = self.shown(cx).into_iter();
            shown.map(|ix| self.cards[ix].project.clone()).collect()
        };
        let all = !every.is_empty() && every.iter().all(|it| self.is_chosen(it));
        let state = match (all, selection.is_empty()) {
            (true, _) => Toggled::True,
            (false, true) => Toggled::False,
            (false, false) => Toggled::Mixed,
        };
        let count = t_count("modsSelected", selection.len(), &[]);
        let select_all = widgets::tick_row("select-all", t("installedContentSelectAll"), state)
            .debug_selector(|| "select-all".into())
            .w_auto()
            .h_10()
            .child(div().font_weight(FontWeight::EXTRA_BOLD).child(count))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selection = Some(if all { Vec::new() } else { every.clone() });
                cx.notify();
            }));
        let label = match &self.target {
            Some(modpack) => crate::i18n::t_with("addToNamed", &[("name", modpack)]),
            None => t("addToModpack"),
        };
        let add = widgets::pill_button("add-chosen", Tone::Positive, label, None, cx)
            .debug_selector(|| "add-chosen".into());
        let (chosen, target) = (selection.to_vec(), self.target.clone());
        let add = ops::opener(
            add,
            |_: &AddSeveral| true,
            move |_, window, cx| add::open(chosen.clone(), target.clone(), window, cx),
            cx,
        )
        .map(widgets::disabled_when(selection.is_empty()));
        let cancel = widgets::pill_button("stop-choosing", Tone::Control, t("cancel"), None, cx)
            .debug_selector(|| "stop-choosing".into())
            .on_click(cx.listener(|this, _, _, cx| this.stop_choosing(cx)));
        [
            div()
                .flex_1()
                .min_w_0()
                .child(select_all)
                .into_any_element(),
            add.into_any_element(),
            cancel.into_any_element(),
        ]
    }

    fn kind_chips(&self, cx: &mut Context<Self>) -> Option<Div> {
        let kinds = self.kinds();
        let every = (None, t("favoritesAll"), MdIcon::Favorite);
        let each = kinds
            .iter()
            .map(|kind| (Some(*kind), t(kind.label_key()), kind.icon()));
        let chips: Vec<_> = std::iter::once(every)
            .chain(each)
            .enumerate()
            .map(|(index, (kind, label, icon))| {
                let picked = self.kind == kind;
                controls::option_chip(("kind", index), label, Some(icon), picked, false)
                    .debug_selector(move || format!("kind-{index}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.kind = kind;
                        this.entrance.play(0);
                        cx.notify();
                    }))
            })
            .collect();
        (!kinds.is_empty()).then(|| {
            h_flex()
                .flex_none()
                .flex_wrap()
                .px_6()
                .pb_3()
                .gap_2()
                .children(chips)
        })
    }

    /// The places of the cards that the chosen kind and the search leave.
    fn shown(&self, cx: &App) -> Vec<usize> {
        let query = Query::new(self.search.read(cx).value());
        self.offered()
            .filter(|(_, card)| {
                let kind = self.kind.map(ContentType::mod_type);
                kind.is_none_or(|kind| kind == card.project.mod_type) && query.finds("", [*card])
            })
            .map(|(ix, _)| ix)
            .collect()
    }

    fn row(&self, columns: usize, places: std::ops::Range<usize>, cx: &mut Context<Self>) -> Div {
        let gap = rems(0.75);
        let cards: Vec<_> = self.found[places.clone()]
            .iter()
            .map(|&ix| {
                let mut card = self.cards[ix].clone();
                // The tick is in the place of what can't be pressed meanwhile.
                if self.selection.is_some() {
                    card.offer = Offer::Nothing;
                }
                let status = self.status(&card, cx);
                (card, status)
            })
            .collect();
        let keys = cards.iter().map(|(card, status)| card_key(card, *status));
        let key = self.heights.key(columns, keys, 0);
        let on_press: OnCardPress<Self> =
            Rc::new(|this, press, card, _, cx| this.press(press, card, cx));
        let elements = cards
            .into_iter()
            .zip(places)
            .enumerate()
            .map(|(column, ((card, status), index))| {
                let slot = CardSlot {
                    heights: &self.heights,
                    row: key,
                    first: column == 0,
                };
                let entrance = (&self.entrance, index);
                let shown = opening_card(
                    index,
                    &card,
                    status,
                    Some(slot),
                    on_press.clone(),
                    entrance,
                    cx,
                );
                match self.selection {
                    Some(_) => div()
                        .relative()
                        .child(shown)
                        .child(self.tick(index, &card.project, cx))
                        .into_any_element(),
                    None => shown,
                }
            })
            .collect();
        mod_grid::row(columns, gap, elements)
    }

    /// Over a card while some are chosen, so that a press anywhere on it
    /// chooses it.
    fn tick(
        &self,
        index: usize,
        project: &Arc<Project>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = theme::palette();
        let is_chosen = self.is_chosen(project);
        let (name, pressed) = (SharedString::from(project.name.clone()), project.clone());
        let id = project.id.clone();
        div()
            .id(("choose", index))
            .debug_selector(move || format!("choose-{id}"))
            .role(Role::CheckBox)
            .aria_label(name)
            .aria_toggled(Toggled::from(is_chosen))
            .tab_index(0)
            .absolute()
            .inset_0()
            .occlude()
            .cursor_pointer()
            .rounded(theme::radius_tile())
            .border_2()
            .border_color(match is_chosen {
                true => p.primary.into(),
                false => gpui::transparent_black(),
            })
            .focus_visible(|this| this.border_color(p.text_muted))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&pressed, cx)))
            .child(
                div()
                    .absolute()
                    .bottom_4()
                    .left_4()
                    .child(widgets::checkbox(("tick", index), is_chosen)),
            )
    }

    fn nothing(&self, cx: &mut Context<Self>) -> Div {
        let empty = if !self.store.read(cx).were_read() {
            h_flex().justify_center().p_8().child(widgets::spinner())
        } else if self.offered().next().is_none() {
            let (title, hint) = match self.cards.is_empty() {
                true => ("noFavorites", "noFavoritesHint"),
                false => ("noFavoritesForModpack", "noFavoritesForModpackHint"),
            };
            widgets::empty_state(MdIcon::FavoriteBorder, t(title), t(hint))
        } else {
            widgets::empty_state(
                MdIcon::Search,
                t("noMatchingFavorites"),
                t("noMatchingFavoritesHint"),
            )
        };
        empty.debug_selector(|| "no-favorites".into())
    }
}

impl Render for FavoritesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.learn(cx);
        let width = window.viewport_size().width;
        self.heights.next_frame(width);
        self.entrance.frame(window, cx);
        // The last of a kind may have gone.
        if self.kind.is_some_and(|kind| !self.kinds().contains(&kind)) {
            self.kind = None;
        }
        self.found = self.shown(cx);
        let shape = Shape {
            // What stands in place of the cards. As a trailer it would leave the
            // list at its end once they are there.
            headers: usize::from(self.found.is_empty()),
            rows: Rows::new(self.found.len(), mod_grid::modpack_columns(width)),
            trailers: 0,
        };
        self.list.set_shape(shape);
        let item = move |this: &mut Self, ix, _: &mut Window, cx: &mut Context<Self>| {
            let part = div().w_full().px(rems(1.125));
            match shape.item(ix) {
                Item::Row { row, cards } => part
                    .pt(rems(if row == 0 { 1.125 } else { 0.75 }))
                    .when(row + 1 == shape.rows.len(), |this| this.pb(rems(1.125)))
                    .child(this.row(shape.rows.columns, cards, cx)),
                Item::Header(_) | Item::Trailer(_) => part.py_4().child(this.nothing(cx)),
            }
            .into_any_element()
        };
        let cards = widgets::panel()
            .relative()
            .flex_1()
            .min_h_0()
            .mx_6()
            .mb_6()
            .overflow_hidden()
            .child(list(self.list.state().clone(), cx.processor(item)).size_full())
            .child(self.list.probe(cx.entity_id()))
            .vertical_scrollbar(self.list.state());
        v_flex()
            .debug_selector(|| "favorites".into())
            .size_full()
            .min_h_0()
            .child(self.bar(cx))
            .children(self.kind_chips(cx))
            .child(cards)
    }
}

#[cfg(test)]
mod tests;
