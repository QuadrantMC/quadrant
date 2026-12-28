//! The results of a search: the query, what it found, and the page of cards
//! shown. `grid.rs` draws the cards.

mod grid;
#[cfg(any(feature = "screenshot", feature = "perf"))]
mod preview;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Rems, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    point, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    Icon, h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    select::{SearchableVec, Select, SelectEvent, SelectState},
    tooltip::Tooltip,
    v_flex,
};
use quadrant_core::providers::{Provider, SortBy};

use super::{
    controls,
    filters::{FiltersChanged, FiltersPanel},
    found::{Answer, Found, More, search_all},
    logic::{ContentType, Filters, sort_label_key},
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    installs::{InstallRequest, Installs, ModOp},
    loadable::Loadable,
    local_packs::LocalPacks,
    motion::{Cards, Clock},
    ops::{Ended, InFlight},
    pages::{
        installed_content::op::Op as ContentOp,
        mod_grid::{self, RowHeights, WidthProbe},
        mod_ui::{CardPress, CardStatus, ModCard, Primary},
    },
    prefs::Prefs,
    theme::{self, Tone},
    widgets::{self, Choice},
};

/// What the providers answered, and the one the settings prefer.
type Answers = (Vec<Answer>, Option<Provider>);

/// A card asks for its mod's install page.
pub struct CardOpened {
    pub card: ModCard,
    pub bounds: Bounds<Pixels>,
}

pub struct SearchResults {
    /// What to search for besides the query, and where to install it.
    filters: Entity<FiltersPanel>,
    query: Entity<InputState>,
    /// The query the shown results answer, kept for "search further".
    submitted: String,
    found: Loadable<Found>,
    page: usize,
    sort_picker: Entity<SelectState<SearchableVec<Choice<SortBy>>>>,
    /// What each card's mod is doing, whichever page started it.
    installs: Entity<Installs>,
    scroll: ScrollHandle,
    /// How wide the results panel was last frame, for its column count.
    width: WidthProbe,
    /// The grid's row heights, so an unchanged grid lays out once.
    row_heights: RowHeights,
    /// The cards' entrance, and where it puts them this frame.
    entrance: Clock,
    card_frame: Cards,
    /// The newest search; replacing it drops a stale one's answer.
    searching: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CardOpened> for SearchResults {}

impl SearchResults {
    pub fn new(filters: Entity<FiltersPanel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let content = filters.read(cx).filters().content;
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder(content)));
        let sorts = SortBy::ALL.map(|sort| Choice::translated(sort_label_key(sort), sort));
        let sort_picker =
            cx.new(|cx| SelectState::new(SearchableVec::new(sorts.to_vec()), None, window, cx));
        let installs = Installs::global(cx);
        let ops = InFlight::global(cx);
        let content = InFlight::global(cx);
        let packs = LocalPacks::global(cx);
        let subscriptions = vec![
            cx.observe(&installs, |_, _, cx| cx.notify()),
            // From here on the modpack itself says whether it has a mod. It
            // knows nothing of resource and shader packs.
            cx.observe(&packs, |this, _, cx| {
                if this.filters.read(cx).filters().content == ContentType::Mods
                    && let Loadable::Ready(found) = &mut this.found
                {
                    found.installed.clear();
                }
            }),
            cx.subscribe(&ops, |this, _, ended: &Ended<ModOp>, cx| {
                if let (ModOp::Install(request), Ok(())) = (&ended.op, &ended.result)
                    && !request.is_update()
                {
                    this.retire(request, cx);
                    cx.notify();
                }
            }),
            // It names a file and not the project it came from, so what is
            // still there is offered again too.
            cx.subscribe(&content, |this, _, ended: &Ended<ContentOp>, cx| {
                if let (ContentOp::Delete { .. }, Loadable::Ready(found)) =
                    (&ended.op, &mut this.found)
                {
                    found.installed.clear();
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &filters,
                window,
                |this, filters, _: &FiltersChanged, window, cx| {
                    let sort = filters.read(cx).filters().sort;
                    this.sort_picker.update(cx, |picker, cx| {
                        picker.set_selected_value(&sort, window, cx)
                    });
                    this.name_query(window, cx);
                    this.search(cx);
                },
            ),
            cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.search(cx);
                }
            }),
            // The query's placeholder follows a language change.
            cx.observe_global_in::<Prefs>(window, |this, window, cx| this.name_query(window, cx)),
            cx.subscribe_in(&sort_picker, window, |this, _, event, window, cx| {
                let SelectEvent::Confirm(Some(sort)) = event else {
                    return;
                };
                let sort = *sort;
                this.change_filters(window, cx, |filters| filters.sort = sort);
            }),
        ];
        Self {
            filters,
            query,
            submitted: String::new(),
            found: Loadable::Loading,
            page: 0,
            sort_picker,
            installs,
            scroll: ScrollHandle::new(),
            width: WidthProbe::default(),
            row_heights: RowHeights::default(),
            entrance: Clock::Rest,
            card_frame: Cards::default(),
            searching: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    /// Plays the cards' entrance again, as it does each time the page is shown.
    pub fn replay_entrance(&mut self) {
        self.entrance.restart();
    }

    /// Has the query's placeholder say what is searched for.
    fn name_query(&self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = placeholder(self.filters.read(cx).filters().content);
        self.query.update(cx, |query, cx| {
            query.set_placeholder(placeholder, window, cx)
        });
    }

    fn change_filters(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Filters),
    ) {
        self.filters
            .update(cx, |filters, cx| filters.change(window, cx, edit));
    }

    /// Searches every active provider.
    fn search(&mut self, cx: &mut Context<Self>) {
        if !self.filters.read(cx).booted() {
            return;
        }
        self.submitted = self.query.read(cx).value().to_string();
        self.found = Loadable::Loading;
        self.page = 0;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.ask(&[], cx, |this, answers, sort| {
            let found =
                answers.and_then(|(answers, preferred)| Found::new(answers, sort, preferred));
            this.found = Loadable::from_result(found);
            this.entrance.restart();
        });
    }

    /// Asks each provider for what comes after its results, and appends that.
    fn search_further(&mut self, cx: &mut Context<Self>) {
        let Loadable::Ready(found) = &mut self.found else {
            return;
        };
        let Some(offsets) = found.ask_further() else {
            return;
        };
        self.ask(&offsets, cx, |this, answers, sort| {
            if let Loadable::Ready(found) = &mut this.found {
                match answers {
                    Ok((answers, _)) => found.extend(answers, sort),
                    Err(_) => found.more = More::Available,
                }
            }
        });
    }

    fn ask(
        &mut self,
        offsets: &[usize],
        cx: &mut Context<Self>,
        answered: impl FnOnce(&mut Self, anyhow::Result<Answers>, SortBy) + 'static,
    ) {
        let filters = self.filters.read(cx);
        let requests = filters.requests(&self.submitted, offsets);
        let sort = filters.filters().sort;
        let task = Backend::global(cx).run(cx, move |host| async move {
            let preferred = host.enabled_providers()?.first().copied();
            Ok((search_all(requests).await, preferred))
        });
        self.searching = cx.spawn(async move |this, cx| {
            let answers = task.await;
            let _ = this.update(cx, |this, cx| {
                answered(this, answers, sort);
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Shows the mods that both providers have as the settings now prefer them.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move { host.enabled_providers() });
        cx.spawn(async move |this, cx| {
            let Ok(enabled) = task.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let sort = this.filters.read(cx).filters().sort;
                if let Loadable::Ready(found) = &mut this.found {
                    found.prefer(enabled.first().copied(), sort);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn press(
        &self,
        press: CardPress,
        card: &ModCard,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let filters = self.filters.read(cx);
        match press {
            CardPress::Primary(Primary::Download)
                if let Some(target) = filters
                    .target_modpack(cx)
                    .filter(|target| filters.filters().suit(target)) =>
            {
                let location = filters.install_location(cx);
                let mut request = InstallRequest::into_target(&card.project, &target, location);
                if filters.keeps_source() {
                    request = request.keeping_source();
                }
                InFlight::start(ModOp::Install(request), cx);
            }
            CardPress::Primary(Primary::Download | Primary::Installed) | CardPress::Open => {
                if card.project.distributable {
                    let card = card.clone();
                    cx.emit(CardOpened { card, bounds });
                }
            }
            CardPress::Primary(Primary::Update) | CardPress::Delete | CardPress::Select => {}
        }
    }

    /// Retires the download button of what `done` installed. Another target
    /// or location still offers it.
    fn retire(&mut self, done: &InstallRequest, cx: &App) {
        if self.filters.read(cx).filters().target == done.modpack
            && let Loadable::Ready(found) = &mut self.found
        {
            let place = (done.id.clone(), done.content_location.clone());
            found.installed.insert(place);
        }
    }

    /// Its install page may have installed it from either provider.
    fn card_status(&self, card: &ModCard, found: &Found, cx: &App) -> CardStatus {
        let filters = self.filters.read(cx);
        let location = filters.install_location(cx);
        CardStatus {
            installed: filters.target_modpack(cx).is_some_and(|target| {
                card.records()
                    .any(|record| record.installed_in(&target.mods).is_some())
            }),
            finished: card.records().any(|record| {
                let place = (record.id.clone(), location.clone());
                found.installed.contains(&place)
            }),
            running: card.records().find_map(|record| {
                let target = filters.filters().target.as_deref();
                self.installs.read(cx).running(&record.id, target, cx)
            }),
        }
    }

    fn set_page(&mut self, page: usize, cx: &mut Context<Self>) {
        self.page = page;
        self.entrance.restart();
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    /// The query, which the page shows above the filters and the results.
    pub fn search_bar(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .flex_none()
            .px_6()
            .pt_5()
            .pb_4()
            .gap_2p5()
            .items_center()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.query)
                        .appearance(false)
                        .prefix(
                            Icon::new(MdIcon::Search)
                                .size_4()
                                .text_color(theme::palette().text_subtle),
                        )
                        .h_10()
                        .pl_3p5()
                        .pr_4()
                        .rounded(theme::radius_pill())
                        .map(theme::field)
                        .bg(theme::palette().surface)
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM),
                ),
            )
            .child(
                widgets::search_button("search", t("search"), cx)
                    .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
            )
    }
}

impl Render for SearchResults {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.row_heights.next_frame(window.viewport_size().width);
        self.card_frame = self.entrance.cards(window, cx);
        let panel = self.filters.read(cx);
        let chips = panel.chips();
        let any_source = !panel.active_providers().is_empty();
        let filters_open = panel.is_open();
        let content_label = t(panel.filters().content.label_key()).to_lowercase();
        let count = match &self.found {
            Loadable::Ready(found) => found.shown.len(),
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => 0,
        };
        let header = h_flex()
            .flex_none()
            .flex_wrap()
            .mb_3()
            .gap_3()
            .items_center()
            .when(!filters_open, |this| {
                this.child(
                    div()
                        .id("expand-filters")
                        .tooltip(|window, cx| Tooltip::new(t("expandFilters")).build(window, cx))
                        .relative()
                        .flex_none()
                        .size_9()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(theme::radius_pill())
                        .bg(theme::palette().surface)
                        .text_color(theme::palette().text_badge)
                        .cursor_pointer()
                        .child(Icon::new(MdIcon::FilterAlt).size(rems(1.125)))
                        .when(!chips.is_empty(), |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .top(rems(-0.25))
                                    .right(rems(-0.25))
                                    .child(controls::count_badge(chips.len())),
                            )
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.filters
                                .update(cx, |filters, cx| filters.set_open(true, cx))
                        })),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::palette().text_muted)
                    .child(t_with(
                        "resultCount",
                        &[("count", &count.to_string()), ("type", &content_label)],
                    )),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme::palette().text_subtle)
                            .child(t("sortBy")),
                    )
                    .child(
                        Select::new(&self.sort_picker)
                            .appearance(false)
                            .w(rems(13.))
                            .h_9()
                            .px_2()
                            .rounded(theme::radius_pill())
                            .map(theme::field)
                            .bg(theme::palette().surface)
                            .text_size(rems(13.5 / theme::FONT_SIZE))
                            .font_weight(FontWeight::BOLD),
                    ),
            );

        let chip_row = (!chips.is_empty()).then(|| {
            h_flex().flex_none().flex_wrap().gap_2().mb_3p5().children(
                chips.iter().enumerate().map(|(index, chip)| {
                    let removed = chip.clone();
                    h_flex()
                        .id(("chip", index))
                        .min_h_8()
                        .max_w_full()
                        .pl_3p5()
                        .pr_2()
                        .py_1()
                        .gap_1p5()
                        .items_center()
                        .rounded(theme::radius_pill())
                        .bg(theme::palette().control)
                        .text_color(theme::palette().text_badge)
                        .text_size(rems(12.5 / theme::FONT_SIZE))
                        .font_weight(FontWeight::BOLD)
                        .cursor_pointer()
                        .hover(|this| {
                            this.bg(theme::palette().chip_remove)
                                .text_color(theme::palette().chip_remove_text)
                        })
                        .child(div().min_w_0().truncate().child(chip.label()))
                        .child(Icon::new(MdIcon::Close).flex_none().size_3p5())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let removed = removed.clone();
                            this.change_filters(window, cx, move |filters| {
                                filters.remove_chip(&removed)
                            })
                        }))
                }),
            )
        });

        let missing = match &self.found {
            Loadable::Ready(found) => &found.missing[..],
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => &[],
        };
        let missing_note = (!missing.is_empty()).then(|| {
            let sources: Vec<_> = missing.iter().map(|provider| provider.label()).collect();
            let sources = [("sources", &*sources.join(", "))];
            div()
                .debug_selector(|| "missing-sources".into())
                .flex_none()
                .mb_3p5()
                .child(widgets::warning_note(t_with(
                    "resultsMissingFrom",
                    &sources,
                )))
        });

        let body = if !any_source {
            empty_state(
                MdIcon::FilterAlt,
                t("noActiveSourceTitle"),
                t("noActiveSourceHint"),
                !chips.is_empty(),
                cx,
            )
        } else {
            match &self.found {
                Loadable::Idle | Loadable::Loading => h_flex()
                    .py_16()
                    .justify_center()
                    .child(widgets::circular_progress("progress"))
                    .into_any_element(),
                Loadable::Failed(error) => div()
                    .p_4()
                    .rounded(theme::radius_card())
                    .bg(theme::palette().destructive_hover)
                    .text_color(theme::palette().on_danger)
                    .font_weight(FontWeight::BOLD)
                    .child(error.clone())
                    .into_any_element(),
                Loadable::Ready(found) if found.shown.is_empty() => empty_state(
                    MdIcon::Search,
                    t("noResultsTitle"),
                    t("noResultsHint"),
                    !chips.is_empty(),
                    cx,
                ),
                Loadable::Ready(found) => self.render_grid(found, cx),
            }
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(header)
            .children(chip_row)
            .children(missing_note)
            .child(
                widgets::panel()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("results-scroll")
                            .size_full()
                            .track_scroll(&self.scroll)
                            .overflow_y_scroll()
                            .p(RESULTS_PADDING)
                            .child(body),
                    )
                    .vertical_scrollbar(&self.scroll)
                    .child(self.width.element(cx.entity_id(), result_columns)),
            )
    }
}

/// The results panel's padding on each side.
const RESULTS_PADDING: Rems = rems(1.125);

/// `grid-cols-[repeat(auto-fill,minmax(300px,1fr))] gap-3` in a results
/// panel `panel_width` wide.
fn result_columns(panel_width: Pixels) -> usize {
    mod_grid::auto_fill_columns(
        panel_width - RESULTS_PADDING.to_pixels(theme::rem()) * 2.,
        mod_grid::search_card_min(),
        theme::rem() * 0.75,
    )
}

fn placeholder(content: ContentType) -> SharedString {
    let label = t(content.label_key()).to_lowercase();
    t_with("searchPlaceholder", &[("type", &label)])
}

fn empty_state(
    icon: MdIcon,
    title: SharedString,
    hint: SharedString,
    can_clear: bool,
    cx: &mut Context<SearchResults>,
) -> AnyElement {
    v_flex()
        .py(rems(4.375))
        .px_5()
        .items_center()
        .justify_center()
        .text_center()
        .text_color(theme::palette().text_subtle)
        .child(
            Icon::new(icon)
                .size_12()
                .text_color(theme::palette().control),
        )
        .child(
            div()
                .mt_4()
                .text_size(px(17.))
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_color(theme::palette().text_muted)
                .child(title),
        )
        .child(
            div()
                .mt_1p5()
                .max_w(rems(22.5))
                .text_size(px(13.5))
                .child(hint),
        )
        .when(can_clear, |this| {
            this.child(
                widgets::pill_button(
                    "clear-all-filters",
                    Tone::Control,
                    t("clearAllFilters"),
                    None,
                    cx,
                )
                .mt_4()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.change_filters(window, cx, Filters::clear_all)
                })),
            )
        })
        .into_any_element()
}

#[cfg(test)]
pub mod tests {
    use std::sync::Arc;

    use quadrant_core::{
        install::FileChoice,
        models::{InstalledMod, LocalModpack, ModLoader, ModSource, ModType, UniversalModFile},
        providers::{Project, Provider},
    };

    use super::*;
    use crate::{
        installs::Running,
        pages::{
            SearchPage,
            installed_content::model::{Control, SectionFiles},
            mod_install::ModInstallView,
            mod_ui::Offer,
            search::{
                filters::tests::{edit, pick_location, wait_until_booted},
                found::tests::found,
                logic::tests::{modpack, result},
            },
        },
        snackbar, test_app,
    };

    #[gpui::test]
    fn the_page_says_which_provider_is_missing(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        let mut shows_note = |failed: bool| {
            let curseforge = match failed {
                true => Err(anyhow::anyhow!("offline")),
                false => Ok(Vec::new()),
            };
            let answers = vec![
                (Provider::CurseForge, curseforge),
                (Provider::Modrinth, Ok(Vec::new())),
            ];
            let found = Found::new(answers, SortBy::Relevance, None).unwrap();
            page.update(&mut cx, |page, cx| show(page, found, cx));
            cx.run_until_parked();
            cx.debug_bounds("missing-sources").is_some()
        };
        assert!(shows_note(true));
        assert!(!shows_note(false));
    }

    #[gpui::test]
    fn a_changed_filter_is_searched_with(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        for sort in [SortBy::Downloads, SortBy::Updated] {
            page.update_in(&mut cx, |page, window, cx| {
                show(page, found(Vec::new()), cx);
                page.filters.update(cx, |filters, cx| {
                    filters.change(window, cx, |filters| filters.sort = sort)
                });
            });
            page.read_with(&cx, |page, cx| {
                let results = page.results.read(cx);
                assert!(matches!(results.found, Loadable::Loading));
                assert_eq!(results.sort_picker.read(cx).selected_value(), Some(&sort));
            });
        }
    }

    #[gpui::test]
    fn a_result_that_does_not_suit_the_target_opens_its_install_page(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, sodium) = with_sodium(dir.path(), cx);
        page.update(&mut cx, |page, cx| {
            page.filters.update(cx, |filters, _| {
                edit(filters, |filters| filters.loader = Some(ModLoader::Forge))
            });
        });
        press(
            &page,
            CardPress::Primary(Primary::Download),
            &sodium,
            &mut cx,
        );
        page.read_with(&cx, |page, cx| {
            assert!(!card_downloads(page, cx));
            assert!(details(page, cx).is_some());
        });
    }

    #[gpui::test]
    fn an_installed_shader_is_offered_again_elsewhere(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, SearchPage::new);
        let mut shader = result("Complementary", ModSource::Modrinth, 10, "2026-01-01");
        shader.mod_type = ModType::ShaderPack;
        let request = |target: &str, location: Option<&str>| {
            let target = modpack(target, "1.21.1", ModLoader::Fabric);
            InstallRequest::into_target(&shader, &target, location.map(str::to_string))
        };
        let search = |page: &mut SearchPage, target: &str, cx: &mut App| {
            page.filters.update(cx, |filters, _| {
                edit(filters, |filters| filters.target = Some(target.into()))
            });
            show(page, found(vec![vec![shader.clone()]]), cx);
        };
        let retire = |page: &SearchPage, done: InstallRequest, cx: &mut App| {
            page.results
                .update(cx, |results, cx| results.retire(&done, cx))
        };
        let offered = |page: &SearchPage, cx: &App| !first_card(page, cx).finished;
        page.update_in(&mut cx, |page, window, cx| {
            search(page, "Alpha", cx);
            assert!(offered(page, cx));
            retire(page, request("Alpha", None), cx);
            assert!(!offered(page, cx));

            let mut pick = |page: &SearchPage, location: Option<&str>, cx: &mut App| {
                page.filters.update(cx, |filters, cx| {
                    pick_location(filters, location, window, cx)
                });
            };
            pick(page, Some("prism:survival"), cx);
            assert!(offered(page, cx));
            retire(page, request("Alpha", Some("prism:survival")), cx);
            assert!(!offered(page, cx));
            pick(page, None, cx);
            assert!(!offered(page, cx));

            search(page, "Beta", cx);
            assert!(offered(page, cx));
            // An install into Alpha that ends only now.
            retire(page, request("Alpha", None), cx);
            assert!(offered(page, cx));
        });
    }

    #[gpui::test]
    fn an_install_takes_the_offer_away_and_an_update_does_not(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, sodium) = with_sodium(dir.path(), cx);
        let alpha = modpack("Alpha", "1.21.1", ModLoader::Fabric);
        let install = InstallRequest::into_target(&sodium, &alpha, None);
        let update = InstallRequest {
            file: FileChoice::Resolved(UniversalModFile {
                id: None,
                file_name: "sodium.jar".into(),
                download_url: "https://example.com/sodium.jar".into(),
                sha1: String::new(),
                sha512: None,
                size: 0,
            }),
            ..install.clone()
        };
        for (request, taken) in [(update, false), (install, true)] {
            cx.update(|_, cx| {
                InFlight::<ModOp>::global(cx).update(cx, |_, cx| {
                    let op = ModOp::Install(request);
                    cx.emit(Ended { op, result: Ok(()) })
                });
            });
            assert_eq!(page.read_with(&cx, first_card).finished, taken);
        }
    }

    #[gpui::test]
    fn an_installed_mod_is_offered_again_once_it_is_deleted(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, sodium) = with_sodium(dir.path(), cx);
        let alpha = modpack("Alpha", "1.21.1", ModLoader::Fabric);
        let modpack_has = |mods: Vec<InstalledMod>, cx: &mut gpui::VisualTestContext| {
            let alpha = LocalModpack {
                mods,
                ..alpha.clone()
            };
            cx.update(|_, cx| {
                LocalPacks::global(cx).update(cx, |packs, cx| packs.found(Ok(vec![alpha]), cx))
            });
        };
        page.update(&mut cx, |page, cx| {
            let done = InstallRequest::into_target(&sodium, &alpha, None);
            page.results
                .update(cx, |results, cx| results.retire(&done, cx));
            assert!(first_card(page, cx).finished, "before the modpack is read");
        });
        let jar = "https://example.com/sodium.jar".to_string();
        let entry = InstalledMod::minimal(sodium.id.clone(), ModSource::Online, jar);
        modpack_has(vec![entry], &mut cx);
        assert!(page.read_with(&cx, first_card).installed);
        modpack_has(Vec::new(), &mut cx);
        let card = page.read_with(&cx, first_card);
        assert!(!card.installed && !card.finished);
    }

    #[gpui::test]
    fn an_installed_shader_is_offered_again_once_a_pack_is_deleted(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        let mut shader = result("Complementary", ModSource::Modrinth, 10, "2026-01-01");
        shader.mod_type = ModType::ShaderPack;
        page.update(&mut cx, |page, cx| {
            show(page, found(vec![vec![shader.clone()]]), cx);
            let alpha = modpack("Alpha", "1.21.1", ModLoader::Fabric);
            let done = InstallRequest::into_target(&shader, &alpha, None);
            page.results
                .update(cx, |results, cx| results.retire(&done, cx));
            assert!(first_card(page, cx).finished);
            let delete = ContentOp::Delete {
                control: Control::Selection,
                groups: vec![SectionFiles::of(
                    "minecraft",
                    ModType::ShaderPack,
                    &["Complementary.zip"],
                )],
            };
            InFlight::start(delete, cx);
        });
        test_app::wait_for(&mut cx, "the download button", |cx| {
            page.read_with(cx, |page, cx| !first_card(page, cx).finished)
        });
    }

    #[gpui::test]
    fn an_install_page_left_while_it_installs_shows_on_the_card(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, sodium) = with_sodium(dir.path(), cx);
        press(&page, CardPress::Open, &sodium, &mut cx);
        let view = page
            .read_with(&cx, details)
            .expect("the install page opens");
        test_app::wait_for(&mut cx, "the install page's pickers", |cx| {
            view.read_with(cx, |view, cx| view.ready(cx))
        });
        page.update(&mut cx, |page, cx| {
            view.update(cx, |view, cx| {
                view.install(cx);
                assert!(view.installing(cx));
            });
            page.back(cx);
        });
        page.update(&mut cx, |page, cx| {
            assert!(details(page, cx).is_none(), "back on the results");
            assert!(card_downloads(page, cx));
        });
        drop(view);
        // No page is left to say so.
        test_app::wait_for(&mut cx, "the failure", |cx| {
            cx.update(|_, cx| snackbar::text(cx)).is_some()
        });
        assert!(!page.read_with(&cx, card_downloads));
    }

    #[gpui::test]
    fn a_download_from_a_card_shows_on_the_mods_install_page(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, sodium) = with_sodium(dir.path(), cx);
        page.update(&mut cx, |page, cx| {
            page.results.update(cx, |results, cx| {
                let download = CardPress::Primary(Primary::Download);
                results.press(download, &card(&sodium), Bounds::default(), cx);
                results.press(CardPress::Open, &card(&sodium), Bounds::default(), cx);
            });
            assert!(card_downloads(page, cx));
        });
        page.read_with(&cx, |page, cx| {
            let view = details(page, cx).expect("the install page opens");
            assert!(
                view.read(cx).installing(cx),
                "a second install can't be started"
            );
        });
    }

    #[gpui::test]
    fn coming_back_from_an_install_page_plays_no_entrance(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, sodium) = with_sodium(dir.path(), cx);
        let plays =
            |page: &SearchPage, cx: &App| !matches!(page.results.read(cx).entrance, Clock::Rest);
        page.update(&mut cx, |page, cx| {
            page.results
                .update(cx, |results, _| results.entrance = Clock::Rest)
        });
        press(&page, CardPress::Open, &sodium, &mut cx);
        page.update_in(&mut cx, |page, window, cx| {
            page.revalidate(window, cx);
            page.back(cx);
        });
        page.update_in(&mut cx, |page, window, cx| {
            assert_eq!(page.title(cx), None, "back on the results");
            assert!(!plays(page, cx));
            page.revalidate(window, cx);
            assert!(plays(page, cx));
        });
    }

    /// Search with Sodium found for the modpack Alpha.
    pub fn with_sodium(
        dir: &std::path::Path,
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<SearchPage>, gpui::VisualTestContext, Arc<Project>) {
        let alpha = dir.join("mc/modpacks/Alpha");
        std::fs::create_dir_all(&alpha).unwrap();
        std::fs::write(
            alpha.join("modConfigV2.json"),
            r#"{"modConfigVersion":"2","name":"Alpha","version":"1.21.1","modLoader":"Fabric","mods":[]}"#,
        )
        .unwrap();
        let (page, mut cx) = test_app::open(dir, cx, SearchPage::new);
        // No provider has an Online mod, so nothing is asked and installing it
        // fails.
        let sodium = result("Sodium", ModSource::Online, 10, "2026-01-01");
        let filters = page.read_with(&cx, |page, _| page.filters.clone());
        wait_until_booted(&filters, &mut cx);
        page.update(&mut cx, |page, cx| {
            let alpha = modpack("Alpha", "1.21.1", ModLoader::Fabric);
            page.filters.update(cx, |filters, _| {
                edit(filters, |filters| filters.select_target(Some(&alpha)))
            });
            show(page, found(vec![vec![sodium.clone()]]), cx);
        });
        (page, cx, sodium.into())
    }

    /// Shows `found` instead of what is searched for now.
    fn show(page: &SearchPage, found: Found, cx: &mut App) {
        page.results.update(cx, |results, cx| {
            results.searching = Task::ready(());
            results.found = Loadable::Ready(found);
            cx.notify();
        });
    }

    fn press(
        page: &Entity<SearchPage>,
        press: CardPress,
        project: &Arc<Project>,
        cx: &mut gpui::VisualTestContext,
    ) {
        let card = card(project);
        page.update(cx, |page, cx| {
            page.results.update(cx, |results, cx| {
                results.press(press, &card, Bounds::default(), cx)
            });
        });
    }

    fn card(project: &Project) -> ModCard {
        ModCard::new(project.clone(), Offer::Install)
    }

    fn first_card(page: &SearchPage, cx: &App) -> CardStatus {
        let results = page.results.read(cx);
        let Loadable::Ready(found) = &results.found else {
            unreachable!()
        };
        results.card_status(&found.shown[0], found, cx)
    }

    /// Whether the card of the only result says its mod is downloading.
    fn card_downloads(page: &SearchPage, cx: &App) -> bool {
        matches!(first_card(page, cx).running, Some(Running::Download(_)))
    }

    /// The install page on top.
    pub fn details(page: &SearchPage, cx: &App) -> Option<Entity<ModInstallView>> {
        page.install_pages.read(cx).top().cloned()
    }
}
