//! A Quadrant Share or Sync pack's mods, after the desktop app's
//! `SharedModpackView`: a header with its download, then a card per mod in
//! `ModpackView`'s grid, Online mods included. Cards show the manifest's
//! record until the mod's provider answers through the
//! [`ModCatalog`](crate::mod_catalog::ModCatalog). The header warns about the
//! files Quadrant can't verify and the mods that download from links.

use std::{collections::HashSet, rc::Rc};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    Styled as _, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    h_flex,
    input::{InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use quadrant_core::{account::quadrant_sync::CloudLink, models::InstalledModpack};

use super::{
    install::Installer,
    op::Op,
    review::{self, Review},
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    mod_catalog::{ModCatalog, ModKey, Tally},
    motion::{self, CardEntrance},
    ops::InFlight,
    pages::{
        mod_grid::{self, CardSlot, GridList, Item, RowHeights, Rows, Shape},
        mod_ui::{CardStatus, ModCard, Offer, OnCardPress, card_key, mod_card},
        modpack_view::{
            Back, catalog_keys, empty_mod_search, filtered_indices, grid_row, header_row,
            installed_card, mod_search_bar, with_record,
        },
    },
    prefs::Prefs,
    report::{PackOrigin, REPORT_EMAIL, report_link},
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets,
};

/// About one row of cards, for the scrollbar until rows are measured.
const ROW_HINT: Pixels = px(190.);

/// The gap between cards, across and down.
fn gap() -> gpui::Rems {
    gpui::rems(1.)
}

/// Where a shared pack was opened from.
pub enum Origin {
    /// The account's Quadrant Sync.
    Cloud(CloudLink),
    /// A Quadrant Share code.
    Share(String),
}

/// An open shared pack.
pub struct SharedPack {
    modpack: Rc<InstalledModpack>,
    origin: Origin,
    review: Review,
    installer: Entity<Installer>,
    /// The pack's mods as cards that only open in the web.
    cards: Vec<ModCard>,
    /// `cards` as their providers know them, kept as the catalog notifies.
    merged: Vec<ModCard>,
    /// The indices into `merged` matching the current search query.
    shown: Vec<usize>,
    keys: Vec<ModKey>,
    /// How many of `keys` the catalog has answered, kept as it notifies.
    tally: Tally,
    search: Entity<InputState>,
    list: GridList,
    row_heights: RowHeights,
    /// The cards' `Mod.tsx` entrance, and where it puts them this frame.
    entrance: CardEntrance,
    card_frame: Option<(Pixels, f32)>,
    /// The read of the account's own uploads, which need no warning.
    _trusting: Task<()>,
}

impl EventEmitter<Back> for SharedPack {}

impl SharedPack {
    pub fn new(
        modpack: InstalledModpack,
        origin: Origin,
        installer: Entity<Installer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
        // The search field's placeholder follows a language change.
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            this.search.update(cx, |search, cx| {
                search.set_placeholder(t("searchModsInModpack"), window, cx);
            });
        })
        .detach();
        InFlight::<Op>::follow(cx);
        cx.observe(&installer, |_, _, cx| cx.notify()).detach();
        let cards = cards(&modpack);
        let keys = catalog_keys(&cards);
        // The cards fill in as their providers answer.
        let catalog = ModCatalog::global(cx);
        catalog.update(cx, |catalog, cx| catalog.want(keys.clone(), cx));
        cx.observe(&catalog, |this, _, cx| {
            this.retally(cx);
            cx.notify();
        })
        .detach();
        let mut pack = Self {
            review: Review::of(&modpack.mods, &HashSet::new()),
            _trusting: trust_own_uploads(&modpack, cx),
            modpack: Rc::new(modpack),
            origin,
            installer,
            cards,
            merged: Vec::new(),
            shown: Vec::new(),
            keys,
            tally: Tally::default(),
            search,
            list: GridList::new(ROW_HINT),
            row_heights: RowHeights::default(),
            entrance: CardEntrance::Pending,
            card_frame: None,
        };
        pack.retally(cx);
        pack
    }

    pub fn name(&self) -> SharedString {
        self.modpack.name.clone().into()
    }

    /// Focuses the mod search box when the pack has mods to search.
    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.cards.is_empty() {
            self.search.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn query(&self, cx: &App) -> SharedString {
        self.search.read(cx).value()
    }

    /// Takes in the catalog's answers, after it changed.
    fn retally(&mut self, cx: &mut App) {
        let catalog = ModCatalog::global(cx);
        let catalog = catalog.read(cx);
        self.tally = catalog.tally(&self.keys);
        self.merged = self
            .cards
            .iter()
            .map(|card| with_record(card, catalog))
            .collect();
    }

    fn render_item(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let shape = self.list.shape();
        match shape.item(ix) {
            Item::Header(_) => v_flex()
                .w_full()
                .px_4()
                .pt_4()
                .child(self.render_header(cx))
                .into_any_element(),
            Item::Row { row, cards } => {
                let shown: Vec<&ModCard> = self.shown[cards.clone()]
                    .iter()
                    .filter_map(|&card| self.merged.get(card))
                    .collect();
                let status = CardStatus::default();
                let key = self.row_heights.key(
                    shape.rows.columns,
                    shown.iter().map(|card| card_key(card, status)),
                    0,
                );
                let on_press: OnCardPress<Self> = Rc::new(|_, _, _, _, _, _| {});
                let elements = shown
                    .iter()
                    .zip(cards)
                    .enumerate()
                    .map(|(column, (card, index))| {
                        let slot = CardSlot {
                            heights: &self.row_heights,
                            row: key,
                            first: column == 0,
                        };
                        motion::card_at(
                            mod_card(index, card, status, Some(slot), on_press.clone(), cx),
                            self.card_frame,
                        )
                        .into_any_element()
                    })
                    .collect();
                grid_row(
                    row,
                    shape.rows.len(),
                    gap(),
                    mod_grid::row(shape.rows.columns, gap(), elements),
                )
            }
            Item::Trailer(_) => {
                let query = self.query(cx);
                v_flex()
                    .w_full()
                    .px_4()
                    .pb_4()
                    .child(div().ml_2().mr_4().mb_12().child(empty_mod_search(
                        &query,
                        Some(self.search.clone()),
                        cx,
                    )))
                    .into_any_element()
            }
        }
    }

    /// The header bar with a way back to the list and the download beside the
    /// summary, then the search box.
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let modpack = &self.modpack;
        let (link, share_code) = match &self.origin {
            Origin::Cloud(link) => (Some(link), None),
            Origin::Share(code) => (None, Some(code.as_str())),
        };
        let summary: SharedString = format!(
            "{} | {} | {} | {}",
            modpack.name,
            modpack.mod_loader,
            modpack.version,
            t_with("modCount", &[("amount", &modpack.mods.len().to_string())])
        )
        .into();
        let download = Installer::button(
            &self.installer,
            "shared-download",
            t("download"),
            modpack.clone(),
            &modpack.name,
            link.cloned(),
            cx,
        )
        .debug_selector(|| "shared-download".into());
        let draft = report_link(
            modpack,
            PackOrigin {
                share_code,
                sync_id: link.map(|link| link.modpack_id.as_str()),
            },
        );
        let report = widgets::pill_button(
            "shared-report",
            Tone::Inset,
            t("reportContent"),
            Some(MdIcon::Flag),
            cx,
        )
        .debug_selector(|| "shared-report".into())
        .on_click(move |_, _, cx| {
            cx.open_url(&draft);
            // Named on screen too: without an email app the link opens nothing.
            snackbar::show(
                cx,
                SnackbarKind::Neutral,
                t_with("reportContentSent", &[("email", REPORT_EMAIL)]),
            );
        });
        let back = widgets::cancel_button("back", t("cancel"), cx)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Back)));
        let header = v_flex()
            .debug_selector(|| "shared-header".into())
            .mt_2()
            .mb_5()
            .p_4()
            .rounded(theme::radius_card())
            .bg(theme::palette().control)
            .font_weight(FontWeight::BOLD)
            .child(header_row(Some(back), summary, [download, report]))
            .when(self.tally.pending > 0, |this| {
                // Online mods have no provider to ask.
                this.child(loading_status(self.tally.found, self.keys.len()))
            })
            .when(!self.review.is_empty(), |this| {
                this.child(
                    div()
                        .mt_4()
                        .font_weight(FontWeight::NORMAL)
                        .child(review::warnings("shared-review", &self.review)),
                )
            });
        let query = self.query(cx);
        let match_count =
            (!self.merged.is_empty()).then_some((self.shown.len(), self.merged.len()));
        v_flex()
            .w_full()
            .child(header)
            .when(!self.cards.is_empty(), |this| {
                this.child(div().mb_4().ml_2().mr_4().child(mod_search_bar(
                    &self.search,
                    &query,
                    match_count,
                )))
            })
    }
}

impl Render for SharedPack {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = window.viewport_size().width;
        self.row_heights.next_frame(width);
        self.card_frame = self.entrance.frame(window);
        let query = self.query(cx);
        self.shown = filtered_indices(&self.merged, &query);
        // A mod still being asked about may turn out to match.
        let empty_search = self.shown.is_empty()
            && !self.cards.is_empty()
            && !query.trim().is_empty()
            && self.tally.pending == 0;
        self.list.set_shape(Shape {
            headers: 1,
            rows: Rows::new(self.shown.len(), mod_grid::modpack_columns(width)),
            trailers: usize::from(empty_search),
        });
        div()
            .size_full()
            .relative()
            .child(
                gpui::list(
                    self.list.state().clone(),
                    cx.processor(|this, ix, _, cx| this.render_item(ix, cx)),
                )
                .size_full(),
            )
            .child(self.list.probe(cx.entity_id()))
            .vertical_scrollbar(self.list.state())
    }
}

/// Reviews `modpack` again once it is known which of its uploads are the
/// account's own.
fn trust_own_uploads(modpack: &InstalledModpack, cx: &mut Context<SharedPack>) -> Task<()> {
    if !review::has_uploaded_mods(&modpack.mods) {
        return Task::ready(());
    }
    let own_uploads = Backend::global(cx).run(cx, |host| async move {
        Ok(host.account().own_upload_hashes().await)
    });
    cx.spawn(async move |this, cx| {
        let own_uploads = own_uploads.await.unwrap_or_default();
        let _ = this.update(cx, |this, cx| {
            this.review = Review::of(&this.modpack.mods, &own_uploads);
            cx.notify();
        });
    })
}

/// The pack's mods as cards that only open in the web.
fn cards(modpack: &InstalledModpack) -> Vec<ModCard> {
    modpack
        .mods
        .iter()
        .map(|installed| installed_card(installed, Offer::Nothing))
        .collect()
}

/// "Loading mods… 3 / 12" under the header while providers are still being
/// asked, as `SharedModpackView` shows it.
fn loading_status(loaded: usize, total: usize) -> impl IntoElement {
    h_flex()
        .debug_selector(|| "loading-mods".into())
        .mt_4()
        .justify_center()
        .items_center()
        .gap_3()
        .text_sm()
        .text_color(theme::palette().text_soft)
        .child(widgets::spinner("loading-mods"))
        .child(t_with(
            "loadingMods",
            &[
                ("loaded", &loaded.to_string()),
                ("total", &total.to_string()),
            ],
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quadrant_core::models::{InstalledMod, ModLoader, ModSource};

    fn pack(name: &str, mods: Vec<InstalledMod>) -> InstalledModpack {
        InstalledModpack {
            mod_config_version: "2".into(),
            quadrant_version: String::new(),
            name: name.into(),
            version: "1.21.1".into(),
            mod_loader: ModLoader::NeoForge,
            mods,
        }
    }

    #[test]
    fn a_shared_packs_cards_only_open_in_the_web() {
        let mods = [ModSource::Modrinth, ModSource::Online].map(|source| {
            InstalledMod::minimal("sodium".into(), source, "https://example.com/a.jar".into())
        });
        let cards = cards(&pack("Alpha", mods.to_vec()));
        assert_eq!(cards.len(), 2);
        let nothing = |card: &ModCard| matches!(card.offer, Offer::Nothing);
        assert!(cards.iter().all(nothing));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_shared_packs_actions_stay_in_its_header() {
        use gpui::size;

        crate::test_app::at_every_size(|locale, page_width| {
            for name in ["Alpha", "Better Minecraft Plus Extended"] {
                let dir = tempfile::tempdir().unwrap();
                let mut cx = crate::test_app::with_real_text();
                let (_, mut cx) = crate::test_app::open(dir.path(), &mut cx, |window, cx| {
                    let origin = Origin::Share("1234567".into());
                    let installer = cx.new(Installer::new);
                    SharedPack::new(pack(name, Vec::new()), origin, installer, window, cx)
                });
                cx.simulate_resize(size(page_width, px(500.)));
                cx.run_until_parked();
                let header = cx.debug_bounds("shared-header").unwrap();
                assert!(header.right() <= page_width, "{locale:?}: {header:?}");
                for action in ["shared-download", "shared-report"] {
                    let action = cx.debug_bounds(action).unwrap();
                    assert!(
                        header.left() <= action.left() && action.right() <= header.right(),
                        "{locale:?} {page_width} {name}: {action:?} leaves {header:?}"
                    );
                }
            }
        });
    }
}
