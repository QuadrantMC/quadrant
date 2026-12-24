//! A Quadrant Share or Sync pack's mods, after the desktop app's
//! `SharedModpackView`: a header with its download, then a card per mod in
//! `ModpackView`'s grid, Online mods included. Cards show the manifest's
//! record until the mod's provider answers through the
//! [`ModCatalog`](crate::mod_catalog::ModCatalog). The header warns about the
//! files Quadrant can't verify and the mods that download from links.

use std::{collections::HashSet, rc::Rc};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, SharedString, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    h_flex,
    input::{InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use quadrant_core::{account::quadrant_sync::CloudLink, mc_mod::Mod, models::InstalledModpack};

use super::{
    ModpacksPage, View,
    install::Installer,
    review::{self, Review},
};
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    mod_catalog::{ModCatalog, ModKey, Tally},
    motion,
    pages::{
        mod_grid::{self, CardSlot, GridList, Item, RowHeights, Rows, Shape},
        mod_ui::{CardStatus, OnCardPress, card_key, mod_card},
        modpack_view::{
            catalog_keys, empty_mod_search, filtered_indices, grid_row, header_row, installed_card,
            mod_search_bar, with_record,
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

/// An open shared pack: what the view draws from, made once when it opens.
pub struct SharedPack {
    pub modpack: Rc<InstalledModpack>,
    pub link: Option<CloudLink>,
    /// The Quadrant Share code the pack was opened with.
    share_code: Option<String>,
    review: Review,
    /// The pack's mods as cards that only open in the web.
    cards: Vec<Mod>,
    /// `cards` as their providers know them, kept as the catalog notifies.
    merged: Vec<Rc<Mod>>,
    /// The indices into `merged` matching the current search query.
    shown: Vec<usize>,
    keys: Vec<ModKey>,
    /// How many of `keys` the catalog has answered, kept as it notifies.
    tally: Tally,
    search: Option<Entity<InputState>>,
    _search_changed: Option<Subscription>,
    _prefs_changed: Option<Subscription>,
    list: GridList,
    row_heights: RowHeights,
}

impl SharedPack {
    pub fn new(modpack: InstalledModpack, link: Option<CloudLink>) -> Self {
        let cards = cards(&modpack);
        let keys = catalog_keys(&cards);
        Self {
            review: Review::of(&modpack.mods, &HashSet::new()),
            modpack: Rc::new(modpack),
            link,
            share_code: None,
            cards,
            merged: Vec::new(),
            shown: Vec::new(),
            keys,
            tally: Tally::default(),
            search: None,
            _search_changed: None,
            _prefs_changed: None,
            list: GridList::new(ROW_HINT),
            row_heights: RowHeights::default(),
        }
    }

    /// The pack a Quadrant Share `code` stands for.
    pub fn from_share(modpack: InstalledModpack, code: String) -> Self {
        Self {
            share_code: Some(code),
            ..Self::new(modpack, None)
        }
    }

    pub fn keys(&self) -> &[ModKey] {
        &self.keys
    }

    /// Reviews the pack again knowing which uploads are the account's own.
    pub fn trust_uploads(&mut self, own_uploads: &HashSet<String>) {
        self.review = Review::of(&self.modpack.mods, own_uploads);
    }

    fn ensure_search(&mut self, window: &mut Window, cx: &mut Context<ModpacksPage>) {
        if self.search.is_some() {
            return;
        }
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("searchModsInModpack"))
                .clean_on_escape()
        });
        let changed = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let prefs = cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            if let View::Shared(shared) = &this.view
                && let Some(search) = &shared.search
            {
                search.update(cx, |input, cx| {
                    input.set_placeholder(t("searchModsInModpack"), window, cx);
                });
            }
        });
        self.search = Some(search);
        self._search_changed = Some(changed);
        self._prefs_changed = Some(prefs);
    }

    /// Focuses the mod search box when the pack has mods to search.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<ModpacksPage>) {
        if self.cards.is_empty() {
            return;
        }
        self.ensure_search(window, cx);
        if let Some(search) = &self.search {
            search.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn query(&self, cx: &App) -> SharedString {
        self.search
            .as_ref()
            .map(|search| search.read(cx).value())
            .unwrap_or_default()
    }

    /// Takes in the catalog's answers, after it changed.
    pub fn retally(&mut self, cx: &mut App) {
        let catalog = ModCatalog::global(cx);
        let catalog = catalog.read(cx);
        self.tally = catalog.tally(&self.keys);
        self.merged = self
            .cards
            .iter()
            .map(|card| Rc::new(with_record(card, catalog.get(&card.source, &card.id))))
            .collect();
    }

    /// Lays the list out for this frame's width and current search query.
    pub fn prepare(&mut self, leaving: bool, window: &mut Window, cx: &mut Context<ModpacksPage>) {
        if !leaving {
            self.ensure_search(window, cx);
        }
        let width = window.viewport_size().width;
        self.row_heights.next_frame(width);
        let query = self.query(cx);
        self.shown = filtered_indices(&self.merged, &query);
        let empty_search = self.shown.is_empty()
            && !self.cards.is_empty()
            && !query.trim().is_empty()
            && self.tally.pending == 0;
        self.list.set_shape(Shape {
            headers: 1,
            rows: Rows::new(self.shown.len(), mod_grid::modpack_columns(width)),
            trailers: usize::from(empty_search),
        });
    }
}

/// The pack's mods as cards that only open in the web.
fn cards(modpack: &InstalledModpack) -> Vec<Mod> {
    modpack
        .mods
        .iter()
        .map(|installed| Mod {
            deleteable: false,
            ..installed_card(installed, &modpack.name)
        })
        .collect()
}

impl ModpacksPage {
    /// The open shared pack, or the one fading out as `leaving`.
    fn shared(&self, leaving: bool) -> Option<&SharedPack> {
        let view = if leaving {
            &self.leaving.as_ref()?.0
        } else {
            &self.view
        };
        match view {
            View::Shared(shared) => Some(shared),
            View::List | View::Details { .. } => None,
        }
    }

    /// The header bar with a way back to the list and the download beside
    /// the summary, then the cards, only the rows on screen drawn.
    pub(super) fn render_shared(
        &self,
        shared: &SharedPack,
        leaving: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .size_full()
            .relative()
            .child(
                gpui::list(
                    shared.list.state().clone(),
                    cx.processor(move |this, ix, window, cx| {
                        this.render_shared_item(leaving, ix, window, cx)
                    }),
                )
                .size_full(),
            )
            .child(shared.list.probe(cx.entity_id()))
            .vertical_scrollbar(shared.list.state())
            .into_any_element()
    }

    fn render_shared_item(
        &mut self,
        leaving: bool,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(shared) = self.shared(leaving) else {
            return div().into_any_element();
        };
        let shape = shared.list.shape();
        match shape.item(ix) {
            Item::Header(_) => v_flex()
                .w_full()
                .px_4()
                .pt_4()
                .child(self.render_shared_header(shared, cx))
                .into_any_element(),
            Item::Row { row, cards } => {
                let shown: Vec<&Rc<Mod>> = shared.shown[cards.clone()]
                    .iter()
                    .filter_map(|&card| shared.merged.get(card))
                    .collect();
                let status = CardStatus::default();
                let key = shared.row_heights.key(
                    shape.rows.columns,
                    shown.iter().map(|card| card_key(card, status)),
                    0,
                );
                let on_press: OnCardPress<ModpacksPage> = Rc::new(|_, _, _, _, _, _| {});
                let frame = if leaving { None } else { self.shared_frame };
                let elements = shown
                    .iter()
                    .zip(cards)
                    .enumerate()
                    .map(|(column, (card, index))| {
                        let slot = CardSlot {
                            heights: &shared.row_heights,
                            row: key,
                            first: column == 0,
                        };
                        motion::card_at(
                            mod_card(index, card, status, Some(slot), on_press.clone(), cx),
                            frame,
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
                let query = shared.query(cx);
                v_flex()
                    .w_full()
                    .px_4()
                    .pb_4()
                    .child(div().ml_2().mr_4().mb_12().child(empty_mod_search(
                        &query,
                        shared.search.clone(),
                        cx,
                    )))
                    .into_any_element()
            }
        }
    }

    fn render_shared_header(
        &self,
        shared: &SharedPack,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let modpack = &shared.modpack;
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
            shared.link.clone(),
            cx,
        )
        .debug_selector(|| "shared-download".into());
        let draft = report_link(
            modpack,
            PackOrigin {
                share_code: shared.share_code.as_deref(),
                sync_id: shared.link.as_ref().map(|link| link.modpack_id.as_str()),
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
            .on_click(cx.listener(|this, _, _, cx| this.show(View::List, cx)));
        let header = v_flex()
            .debug_selector(|| "shared-header".into())
            .mt_2()
            .mb_5()
            .p_4()
            .rounded(theme::radius_card())
            .bg(theme::palette().control)
            .font_weight(FontWeight::BOLD)
            .child(header_row(Some(back), summary, [download, report]))
            .when(shared.tally.pending > 0, |this| {
                // Online mods have no provider to ask.
                this.child(loading_status(shared.tally.found, shared.keys.len()))
            })
            .when(!shared.review.is_empty(), |this| {
                this.child(
                    div()
                        .mt_4()
                        .font_weight(FontWeight::NORMAL)
                        .child(review::warnings("shared-review", &shared.review)),
                )
            });
        let query = shared.query(cx);
        let match_count =
            (!shared.merged.is_empty()).then_some((shared.shown.len(), shared.merged.len()));
        v_flex()
            .w_full()
            .child(header)
            .when(!shared.cards.is_empty(), |this| {
                this.when_some(shared.search.as_ref(), |this, search| {
                    this.child(div().mb_4().ml_2().mr_4().child(mod_search_bar(
                        search,
                        &query,
                        match_count,
                    )))
                })
            })
    }
}

/// "Loading mods… 3 / 12" under the header while providers are still being
/// asked, as `SharedModpackView` shows it.
fn loading_status(loaded: usize, total: usize) -> impl IntoElement {
    h_flex()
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
    use quadrant_core::models::{InstalledMod, InstalledModpack, ModLoader, ModSource};

    use super::SharedPack;

    #[test]
    fn a_shared_pack_makes_its_cards_and_keys_once() {
        let mods = ["sodium", "lithium"].map(|id| {
            InstalledMod::minimal(
                id.into(),
                ModSource::Modrinth,
                format!("https://cdn.modrinth.com/data/{id}/{id}.jar"),
            )
        });
        let shared = SharedPack::new(
            InstalledModpack {
                mod_config_version: "2".into(),
                quadrant_version: String::new(),
                name: "Alpha".into(),
                version: "1.21.1".into(),
                mod_loader: ModLoader::Fabric,
                mods: mods.to_vec(),
            },
            None,
        );
        assert_eq!(shared.cards.len(), 2);
        assert!(shared.cards.iter().all(|card| !card.deleteable));
        assert_eq!(shared.keys().len(), 2);
    }

    #[test]
    fn shared_pack_cards_filter_across_manifest_metadata_including_online_mods() {
        let mut sodium = InstalledMod::minimal(
            "AANobbMI".into(),
            ModSource::Modrinth,
            "https://cdn.modrinth.com/data/AANobbMI/sodium.jar".into(),
        );
        sodium.name = "Sodium".into();
        sodium.slug = "sodium".into();
        sodium.description = "Modern rendering engine".into();

        let mut custom = InstalledMod::minimal(
            "custom-pack-tweaks".into(),
            ModSource::Online,
            "https://example.com/tweaks.jar".into(),
        );
        custom.name = "Custom Tweaks".into();
        custom.description = "Server balance adjustments".into();

        let shared = SharedPack::new(
            InstalledModpack {
                mod_config_version: "2".into(),
                quadrant_version: String::new(),
                name: "Alpha".into(),
                version: "1.21.1".into(),
                mod_loader: ModLoader::Fabric,
                mods: vec![sodium, custom],
            },
            None,
        );
        let merged: Vec<_> = shared.cards.iter().cloned().map(std::rc::Rc::new).collect();
        assert_eq!(super::filtered_indices(&merged, "rendering"), [0]);
        assert_eq!(super::filtered_indices(&merged, "server tweaks"), [1]);
        assert_eq!(super::filtered_indices(&merged, "aanobbmi"), [0]);
        assert!(super::filtered_indices(&merged, "backpacks").is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_shared_packs_actions_stay_in_its_header() {
        use gpui::{px, size};

        crate::test_app::at_every_size(|locale, page_width| {
            for name in ["Alpha", "Better Minecraft Plus Extended"] {
                let dir = tempfile::tempdir().unwrap();
                let mut cx = crate::test_app::with_real_text();
                let (page, mut cx) =
                    crate::test_app::open(dir.path(), &mut cx, super::ModpacksPage::new);
                cx.simulate_resize(size(page_width, px(500.)));
                let pack = InstalledModpack {
                    mod_config_version: "2".into(),
                    quadrant_version: String::new(),
                    name: name.into(),
                    version: "1.21.1".into(),
                    mod_loader: ModLoader::NeoForge,
                    mods: Vec::new(),
                };
                page.update(&mut cx, |page, cx| {
                    let shared = SharedPack::from_share(pack, "1234567".into());
                    page.show(super::View::Shared(Box::new(shared)), cx);
                    page.leaving = None;
                });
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
