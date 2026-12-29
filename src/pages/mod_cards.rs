//! A pack's mods as cards, for the view of a local pack and the page of a
//! shared or cloud one alike: a grid of [`mod_card`]s and the bar that
//! searches it. A card shows what the manifest records until its provider
//! answers through the [`ModCatalog`].

use std::{cell::Cell, ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Rems, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, list, prelude::FluentBuilder as _,
    px, rems,
};
use gpui_component::{
    Icon, h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    tooltip::Tooltip,
    v_flex,
};
use quadrant_core::models::ModSource;

use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    mod_catalog::{ModCatalog, Tally},
    motion::{Entrance, Grown},
    pages::{
        mod_grid::{self, CardSlot, GridList, Item, RowHeights, Rows, Shape},
        mod_ui::{CardPress, CardStatus, ModCard, OnCardPress, card_key, mod_card},
    },
    prefs::Prefs,
    theme::{self, Colors, Tone},
    widgets,
};

/// About one row of cards, for the scrollbar until rows are measured.
const ROW_HINT: Pixels = px(190.);

/// A view that shows a pack's mods in [`ModCards`].
pub trait PackView: Sized + 'static {
    fn mod_cards(&self) -> &ModCards;

    fn mod_cards_mut(&mut self) -> &mut ModCards;

    /// Puts the view where it is on its way out of its pack's card, until told
    /// otherwise.
    fn grow(&mut self, grown: Grown) {
        self.mod_cards_mut().grown = grown;
    }

    /// What is above the cards and scrolls with them.
    fn header(&self, cx: &mut Context<Self>) -> AnyElement;

    /// What is under the header while no card is.
    fn empty(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement;

    /// The gap between cards, across and down.
    fn gap(&self) -> Rems {
        rems(1.)
    }

    fn status(&self, _card: &ModCard, _cx: &App) -> CardStatus {
        CardStatus::default()
    }

    fn press(&mut self, _press: CardPress, _card: &ModCard, _cx: &mut Context<Self>) {}
}

/// What the search box asks for.
pub struct Query {
    text: SharedString,
    words: Vec<String>,
}

impl Query {
    fn new(text: SharedString) -> Self {
        let words = text.split_whitespace().map(str::to_lowercase).collect();
        Self { text, words }
    }

    /// Whether each word is in `name` or in the name, slug, description or id
    /// of one of `cards`. Leaves their source out, so that "mod" or "forge"
    /// doesn't find every Modrinth or CurseForge mod, and the id of an uploaded
    /// mod, its file's hash, which no one searches for.
    pub fn finds<'a>(&self, name: &str, cards: impl IntoIterator<Item = &'a ModCard>) -> bool {
        if self.words.is_empty() {
            return true;
        }
        let mut text = name.to_string();
        for card in cards {
            let project = &card.project;
            let id = match project.source {
                ModSource::Quadrant => "",
                _ => &project.id,
            };
            for field in [&project.name, &project.slug, &project.description, id] {
                text.push('\n');
                text.push_str(field);
            }
        }
        let text = text.to_lowercase();
        self.words.iter().all(|word| text.contains(word.as_str()))
    }
}

pub struct ModCards {
    /// Each as its provider knows it, once that answered.
    cards: Vec<ModCard>,
    /// The cards or the catalog changed since [`Self::learn`]. The next frame
    /// catches up, so a view that isn't shown costs nothing.
    stale: Cell<bool>,
    tally: Tally,
    search: Entity<InputState>,
    /// The cards the search finds, as indices into `cards`.
    found: Vec<usize>,
    list: GridList,
    /// Kept so that an unchanged row lays out once.
    heights: RowHeights,
    /// The cards coming in.
    entrance: Entrance,
    /// The view on its way out of the pack's card, or back.
    grown: Grown,
}

impl ModCards {
    pub fn new<V: PackView>(window: &mut Window, cx: &mut Context<V>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("searchModsInModpack"))
                .clean_on_escape()
        });
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        // The placeholder follows a language change.
        cx.observe_global_in::<Prefs>(window, |view, window, cx| {
            let search = view.mod_cards().search.clone();
            search.update(cx, |search, cx| {
                search.set_placeholder(t("searchModsInModpack"), window, cx);
            });
        })
        .detach();
        let mut entrance = Entrance::default();
        entrance.play(0);
        let catalog = ModCatalog::global(cx);
        cx.observe(&catalog, |view, _, cx| {
            view.mod_cards().stale.set(true);
            cx.notify();
        })
        .detach();
        Self {
            cards: Vec::new(),
            stale: Cell::new(false),
            tally: Tally::default(),
            search,
            found: Vec::new(),
            list: GridList::new(ROW_HINT),
            heights: RowHeights::default(),
            entrance,
            grown: Grown::THERE,
        }
    }

    /// Where the header puts its bar, which grows, and what is under that.
    pub fn grown(&self) -> &Grown {
        &self.grown
    }

    /// Whether the bar may be on screen.
    pub fn shows_header(&self) -> bool {
        self.list.state().logical_scroll_top().item_ix == 0
    }

    /// Puts `cards` in place of the ones there are and asks about their mods.
    pub fn show(&mut self, cards: Vec<ModCard>, cx: &mut App) {
        self.cards = cards;
        self.stale.set(true);
        let mods = self.cards.iter().map(|card| &*card.project);
        ModCatalog::global(cx).update(cx, |catalog, cx| catalog.want(mods, cx));
    }

    pub fn retain(&mut self, keep: impl FnMut(&ModCard) -> bool) {
        self.cards.retain(keep);
    }

    pub fn cards(&self) -> &[ModCard] {
        &self.cards
    }

    /// How far the providers got with the cards.
    pub fn tally(&self) -> Tally {
        self.tally
    }

    /// How many of the cards the search finds, once there are any.
    pub fn counts(&self) -> Option<(usize, usize)> {
        (!self.cards.is_empty()).then_some((self.found.len(), self.cards.len()))
    }

    /// Brings the cards on screen in again, as each time they are shown.
    pub fn replay_entrance(&mut self) {
        self.entrance.play(self.list.first_card());
    }

    #[cfg(test)]
    pub fn entrance(&mut self) -> &mut Entrance {
        &mut self.entrance
    }

    #[cfg(test)]
    pub fn first_card(&self) -> usize {
        self.list.first_card()
    }

    pub fn query(&self, cx: &App) -> Query {
        Query::new(self.search.read(cx).value())
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    /// Takes in what the catalog knows by now.
    fn learn(&mut self, cx: &mut App) {
        if !self.stale.take() {
            return;
        }
        let catalog = ModCatalog::global(cx);
        let catalog = catalog.read(cx);
        for card in &mut self.cards {
            card.project = catalog.record(&card.project).clone();
        }
        self.tally = catalog.tally(self.cards.iter().map(|card| &*card.project));
    }

    /// The view's header, then the cards the search finds.
    pub fn render<V: PackView>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> impl IntoElement + use<V> {
        self.learn(cx);
        let width = window.viewport_size().width;
        self.heights.next_frame(width);
        self.entrance.frame(window, cx);
        let query = self.query(cx);
        self.found = (0..self.cards.len())
            .filter(|&card| query.finds("", [&self.cards[card]]))
            .collect();
        let shape = Shape {
            headers: 1,
            rows: Rows::new(self.found.len(), mod_grid::modpack_columns(width)),
            trailers: usize::from(self.found.is_empty()),
        };
        self.list.set_shape(shape);
        let grown = self.grown.clone();
        let item = move |view: &mut V, ix, window: &mut Window, cx: &mut Context<V>| {
            let part = v_flex().w_full().px_4();
            match shape.item(ix) {
                Item::Header(_) => part.pt_4().child(view.header(cx)).into_any_element(),
                Item::Row { row, cards } => {
                    let last = row + 1 == shape.rows.len();
                    let cards = Self::row(view, shape.rows.columns, cards, cx);
                    // A slice of the slate-800 panel the grid sits on.
                    let panel = div()
                        .ml_2()
                        .mr_4()
                        .px_4()
                        .bg(theme::palette().surface)
                        .when(row == 0, |this| this.pt_4().rounded_t(theme::radius_card()))
                        .map(|this| match last {
                            true => this.mb_12().pb_4().rounded_b(theme::radius_card()),
                            false => this.pb(view.gap()),
                        });
                    part.when(last, |this| this.pb_4())
                        .child(grown.below(panel.child(cards)))
                        .into_any_element()
                }
                Item::Trailer(_) => {
                    let empty = v_flex().w_full().child(view.empty(window, cx));
                    part.pb_4().child(grown.below(empty)).into_any_element()
                }
            }
        };
        div()
            .size_full()
            .relative()
            .child(list(self.list.state().clone(), cx.processor(item)).size_full())
            .child(self.list.probe(cx.entity_id()))
            .vertical_scrollbar(self.list.state())
    }

    /// The found cards `range` side by side in `columns` columns.
    fn row<V: PackView>(
        view: &V,
        columns: usize,
        range: Range<usize>,
        cx: &mut Context<V>,
    ) -> gpui::Div {
        let this = view.mod_cards();
        let gap = view.gap();
        let cards: Vec<(&ModCard, CardStatus)> = this.found[range.clone()]
            .iter()
            .map(|&card| &this.cards[card])
            .map(|card| (card, view.status(card, cx)))
            .collect();
        let key = this.heights.key(
            columns,
            cards.iter().map(|(card, status)| card_key(card, *status)),
            u64::from(gap.0.to_bits()),
        );
        let elements = cards
            .into_iter()
            .zip(range)
            .enumerate()
            .map(|(column, ((card, status), index))| {
                let slot = CardSlot {
                    heights: &this.heights,
                    row: key,
                    first: column == 0,
                };
                this.card(index, card, status, Some(slot), cx)
            })
            .collect();
        mod_grid::row(columns, gap, elements)
    }

    /// `card` where the entrance puts it, in a row whose height is kept or, with
    /// no `slot`, wherever the view lays it out.
    pub fn card<V: PackView>(
        &self,
        index: usize,
        card: &ModCard,
        status: CardStatus,
        slot: Option<CardSlot>,
        cx: &mut Context<V>,
    ) -> AnyElement {
        let on_press: OnCardPress<V> =
            Rc::new(|view, press, card, _, _, cx| view.press(press, card, cx));
        let card = mod_card(index, card, status, slot, on_press, cx);
        self.entrance.place(card, index).into_any_element()
    }

    /// The bar that searches the mods, with how many of what the view lists
    /// the search finds.
    pub fn search_bar(&self, counts: Option<(usize, usize)>, cx: &App) -> impl IntoElement + use<> {
        let query = self.query(cx);
        let p = theme::palette();
        let clear = Colors {
            hover_label: p.text_bright,
            ..Colors::new(p.control_hover.alpha(0.), p.control_hover, p.text_muted)
        };
        let input = Input::new(&self.search)
            .appearance(false)
            .aria_label(t("searchModsInModpack"))
            .prefix(
                Icon::new(MdIcon::Search)
                    .size_4()
                    .text_color(theme::palette().text_muted),
            )
            .when(!query.text.is_empty(), |this| {
                this.suffix(
                    div()
                        .id("clear-mod-search-icon")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size_7()
                        .rounded(theme::radius_pill())
                        .cursor_pointer()
                        .map(|this| widgets::glow(this, clear))
                        .tooltip(|window, cx| Tooltip::new(t("clearSearch")).build(window, cx))
                        .child(Icon::new(MdIcon::Close).size_4())
                        .on_click(self.clear()),
                )
            })
            .h_10()
            .pl_3p5()
            .pr_3()
            .rounded(theme::radius_pill())
            .map(theme::field)
            .text_sm()
            .font_weight(FontWeight::BOLD);
        let counts = counts.filter(|_| !query.words.is_empty());
        h_flex()
            .mb_4()
            .ml_2()
            .mr_4()
            .items_center()
            .gap_3()
            .child(div().flex_1().min_w_0().child(input))
            .when_some(counts, |this, (shown, total)| {
                this.child(
                    div()
                        .flex_none()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::palette().text_muted)
                        .child(t_with(
                            "modSearchCount",
                            &[("shown", &shown.to_string()), ("total", &total.to_string())],
                        )),
                )
            })
    }

    /// Says that the search finds nothing, with a button to clear it.
    pub fn no_match(&self, cx: &App) -> AnyElement {
        let query = self.query(cx);
        v_flex()
            .debug_selector(|| "no-matching-mods".into())
            .ml_2()
            .mr_4()
            .mb_12()
            .items_center()
            .justify_center()
            .px_5()
            .py_12()
            .rounded(theme::radius_card())
            .bg(theme::palette().surface)
            .text_color(theme::palette().text_muted)
            .child(
                Icon::new(MdIcon::Search)
                    .size_12()
                    .text_color(theme::palette().text_disabled),
            )
            .child(
                div()
                    .mt_4()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .text_color(theme::palette().text_soft)
                    .child(t_with("noMatchingMods", &[("query", query.text.trim())])),
            )
            .child(
                widgets::pill_button(
                    "clear-mod-search",
                    Tone::Control,
                    t("clearSearch"),
                    None,
                    cx,
                )
                .debug_selector(|| "clear-mod-search".into())
                .mt_4()
                .on_click(self.clear()),
            )
            .into_any_element()
    }

    /// Empties the search box and leaves the cursor in it.
    fn clear(&self) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
        let search = self.search.clone();
        move |_, window, cx| {
            search.update(cx, |search, cx| {
                search.set_value(String::new(), window, cx);
                search.focus(window, cx);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::mod_ui::Offer;
    use quadrant_core::models::InstalledMod;

    fn card(id: &str, source: ModSource, [name, slug, description]: [&str; 3]) -> ModCard {
        let link = format!("https://example.com/{id}.jar");
        let mut entry = InstalledMod::minimal(id.into(), source, link);
        entry.name = name.into();
        entry.slug = slug.into();
        entry.description = description.into();
        ModCard::installed(&entry, Offer::Delete)
    }

    fn query(text: &str) -> Query {
        Query::new(text.to_string().into())
    }

    #[test]
    fn a_search_looks_for_every_word_in_a_mods_name_slug_description_and_id() {
        let engine = "Modern rendering engine for Minecraft";
        let shaders = "Modern shaders mod compatible with Sodium";
        let cards = [
            card(
                "AANobbMI",
                ModSource::Modrinth,
                ["Sodium", "sodium", engine],
            ),
            card(
                "YL57xq9U",
                ModSource::Modrinth,
                ["Iris Shaders", "iris", shaders],
            ),
            card(
                "238222",
                ModSource::CurseForge,
                ["Just Enough Items", "jei", "View Items and Recipes"],
            ),
        ];
        for (text, found) in [
            ("", &[0, 1, 2][..]),
            ("   ", &[0, 1, 2]),
            ("JEI", &[2]),
            ("recipes", &[2]),
            ("aanobbmi", &[0]),
            ("238222", &[2]),
            ("sodium shaders", &[1]),
            ("just recipes", &[2]),
            ("sodium backpacks", &[]),
            // Where a mod is from isn't looked at: "mod" would find them all.
            ("modrinth", &[]),
            ("curseforge", &[]),
        ] {
            let query = query(text);
            let mut finds = vec![0, 1, 2];
            finds.retain(|&index: &usize| query.finds("", [&cards[index]]));
            assert_eq!(finds, found, "{text:?}");
        }
    }

    #[test]
    fn an_uploaded_mod_is_not_found_by_its_hash() {
        let uploaded = card(
            &"ab12".repeat(32),
            ModSource::Quadrant,
            ["Custom.jar", "", ""],
        );
        assert!(!query("ab12").finds("", [&uploaded]));
        assert!(query("custom").finds("", [&uploaded]));
    }

    #[test]
    fn a_search_finds_a_file_by_its_name_and_by_what_it_may_be() {
        let about = ["Lithium", "lithium", "General-purpose optimization mod"];
        let lithium = [card("gvQqBUqZ", ModSource::Modrinth, about)];
        let finds = |text| query(text).finds("lithium-fabric-0.12.7.jar", &lithium);
        assert!(finds("0.12.7"));
        assert!(finds("optimization"));
        assert!(finds("fabric lithium"));
        assert!(!finds("sodium"));
    }
}
