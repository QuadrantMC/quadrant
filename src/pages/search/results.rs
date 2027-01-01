//! The results of a search: the query, what it found, and the page of cards
//! shown. `grid.rs` draws the cards.

mod grid;
#[cfg(any(feature = "screenshot", feature = "perf"))]
mod preview;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight,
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
    logic::{ContentType, Filters, PAGE_SIZE, sort_label_key},
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    favorites::FavoriteStore,
    i18n::{t, t_with},
    installs::{InstallRequest, Installs, ModOp},
    loadable::Loadable,
    local_packs::LocalPacks,
    motion::{CardId, Entrance, PART, arriving},
    ops::{Ended, InFlight},
    pages::{
        install_location::Place,
        installed_content::op::Op as ContentOp,
        mod_grid::{self, RowHeights, WidthProbe},
        mod_ui::{CardPress, CardStatus, ModCard, Primary},
    },
    prefs::Prefs,
    theme::{self, Colors, Tone},
    widgets::{self, Choice, Joins},
};

/// What the providers answered, and the one the settings prefer.
type Answers = (Vec<Answer>, Option<Provider>);

/// A card asks for its mod's install page.
pub struct CardOpened {
    pub card: ModCard,
    pub id: CardId,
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
    /// Where the cards were in the last frame.
    cards: ScrollHandle,
    /// The cards coming in.
    entrance: Entrance,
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
        FavoriteStore::follow(cx);
        let ops = InFlight::global(cx);
        let content = InFlight::global(cx);
        let packs = LocalPacks::global(cx);
        let subscriptions = vec![
            cx.observe(&installs, |_, _, cx| cx.notify()),
            // From here on the modpack itself says what it has.
            cx.observe(&packs, |this, _, _| {
                if let Loadable::Ready(found) = &mut this.found {
                    let in_game = |place: &Place| matches!(place, Place::Location(_));
                    found.installed.retain(|(_, place)| in_game(place));
                }
            }),
            cx.subscribe(&ops, |this, _, ended: &Ended<ModOp>, cx| {
                if let (ModOp::Install(request), Ok(_)) = (&ended.op, &ended.result)
                    && !request.is_update()
                {
                    this.retire(request);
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
            cards: ScrollHandle::new(),
            entrance: Entrance::default(),
            searching: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    #[cfg(all(test, feature = "launcher"))]
    pub fn searched(&self) -> String {
        self.submitted.clone()
    }

    /// Searches for `text`, once the filters are there to do it with.
    #[cfg(feature = "launcher")]
    pub fn look_for(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.query
            .update(cx, |query, cx| query.set_value(text, window, cx));
        self.search(cx);
    }

    /// Brings the cards on screen in again, as each time the page is shown.
    pub fn replay_entrance(&mut self) {
        let screen = self.scroll.bounds();
        let on_screen = |card: &usize| {
            let card = self.cards.bounds_for_item(*card);
            card.is_some_and(|card| card.bottom() > screen.top())
        };
        let first = (0..self.cards.children_count()).find(on_screen);
        self.entrance.play(first.unwrap_or(0));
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
            this.entrance.play(0);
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
        self.ask(&offsets, cx, |this, answers, sort| match answers {
            Ok((answers, _)) => this.append(answers, sort),
            Err(_) => {
                if let Loadable::Ready(found) = &mut this.found {
                    found.more = More::Available;
                }
            }
        });
    }

    /// Adds what was found further, whose cards come in where there were none.
    fn append(&mut self, answers: Vec<Answer>, sort: SortBy) {
        if let Loadable::Ready(found) = &mut self.found {
            let before = found.shown.len();
            found.extend(answers, sort);
            let before = before.saturating_sub(self.page * PAGE_SIZE);
            self.entrance.play(before);
        }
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

    fn press(&self, press: CardPress, card: &ModCard, cx: &mut Context<Self>) {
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
                    let id = CardId::of(card.project.id.clone(), cx);
                    cx.emit(CardOpened { card, id });
                }
            }
        }
    }

    /// Retires the download button of what `done` installed. Another place still
    /// offers it.
    fn retire(&mut self, done: &InstallRequest) {
        if let Loadable::Ready(found) = &mut self.found {
            let place = Place::of(done.modpack.as_deref(), done.content_location.as_deref());
            found.installed.insert((done.id.clone(), place));
        }
    }

    /// Its install page may have installed it from either provider.
    fn card_status(&self, card: &ModCard, found: &Found, cx: &App) -> CardStatus {
        let filters = self.filters.read(cx);
        let target = filters.filters().target.as_deref();
        let place = Place::of(target, filters.install_location(cx).as_deref());
        let modpack = filters
            .target_modpack(cx)
            .filter(|_| matches!(place, Place::Modpack(_)));
        CardStatus {
            installed: modpack.is_some_and(|modpack| {
                card.records()
                    .any(|record| record.installed_in(&modpack.mods).is_some())
            }),
            finished: card.records().any(|record| {
                let installed = (record.id.clone(), place.clone());
                found.installed.contains(&installed)
            }),
            running: card
                .records()
                .find_map(|record| self.installs.read(cx).running(&record.id, target, cx)),
        }
    }

    fn set_page(&mut self, page: usize, cx: &mut Context<Self>) {
        self.page = page;
        self.entrance.play(0);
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
        self.entrance.frame(window, cx);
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

        let p = theme::palette();
        let chip_colors = Colors {
            hover_label: p.chip_remove_text,
            ..Colors::new(p.control, p.chip_remove, p.text_badge)
        };
        let chip_row = (!chips.is_empty()).then(|| {
            h_flex().flex_none().flex_wrap().gap_2().mb_3p5().children(
                chips.iter().enumerate().map(|(index, chip)| {
                    let removed = chip.clone();
                    let button = h_flex()
                        .id(("chip", index))
                        .min_h_8()
                        .max_w_full()
                        .pl_3p5()
                        .pr_2()
                        .py_1()
                        .gap_1p5()
                        .items_center()
                        .rounded(theme::radius_pill())
                        .text_size(rems(12.5 / theme::FONT_SIZE))
                        .font_weight(FontWeight::BOLD)
                        .cursor_pointer();
                    widgets::glow(button, chip_colors)
                        .raised()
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
            widgets::note(t_with("resultsMissingFrom", &sources))
                .debug_selector(|| "missing-sources".into())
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
                Loadable::Failed(error) => {
                    let (icon, label) = (Some(MdIcon::Refresh), t("tryAgain"));
                    let retry = widgets::small_pill_button("retry", Tone::Control, label, icon, cx)
                        .mt_4()
                        .on_click(cx.listener(|this, _, _, cx| this.search(cx)));
                    widgets::failed_state(error).child(retry).into_any_element()
                }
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
        // The cards come in by themselves.
        let says_why = !any_source
            || match &self.found {
                Loadable::Idle | Loadable::Loading => false,
                Loadable::Failed(_) => true,
                Loadable::Ready(found) => found.shown.is_empty(),
            };
        let body = div().debug_selector(|| "results".into()).child(body);
        let body = arriving(body, "results", says_why, PART);

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(header)
            .children(chip_row)
            .child(
                widgets::panel()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .children(
                        widgets::strip(missing_note, Joins::Top(theme::radius_panel().into()))
                            .map(|strip| strip.px_5()),
                    )
                    .child(
                        // Beside the results alone, as it is as high as they are.
                        div()
                            .relative()
                            .w_full()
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
                            .vertical_scrollbar(&self.scroll),
                    )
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
    widgets::empty_state(icon, title, hint)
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
    use std::{sync::Arc, time::Duration};

    use gpui::{
        KeyDownEvent, KeyUpEvent, Keystroke, MouseDownEvent, MouseUpEvent, PlatformInput, size,
    };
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
            installed_content::model::SectionFiles,
            mod_install::ModInstallView,
            mod_ui::Offer,
            search::{
                filters::tests::{edit, pick_location, wait_until_booted},
                found::tests::found,
                logic::tests::{modpack, result},
            },
        },
        snackbar,
        test_app::{self, frame},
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
            page.results.update(cx, |results, _| results.retire(&done))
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
                    cx.emit(Ended {
                        op,
                        result: Ok(None),
                    })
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
            page.results.update(cx, |results, _| results.retire(&done));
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
            page.results.update(cx, |results, _| results.retire(&done));
            assert!(first_card(page, cx).finished);
            let delete = ContentOp::Delete(vec![SectionFiles::of(
                "minecraft",
                ModType::ShaderPack,
                &["Complementary.zip"],
            )]);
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
                results.press(download, &card(&sodium), cx);
                results.press(CardPress::Open, &card(&sodium), cx);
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
        let plays = |page: &SearchPage, cx: &App| page.results.read(cx).entrance.playing();
        page.update(&mut cx, |page, cx| {
            page.results
                .update(cx, |results, _| results.entrance = Entrance::default())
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

    const MS: Duration = Duration::from_millis(1);

    fn place(name: &'static str, cx: &mut gpui::VisualTestContext) -> gpui::Bounds<Pixels> {
        cx.debug_bounds(name).expect(name)
    }

    fn double_click(name: &'static str, cx: &mut gpui::VisualTestContext) {
        // On its corner, where no button is.
        let position = place(name, cx).origin + point(px(4.), px(4.));
        for click_count in [1, 2] {
            cx.simulate_event(MouseDownEvent {
                position,
                click_count,
                ..Default::default()
            });
            cx.simulate_event(MouseUpEvent {
                position,
                click_count,
                ..Default::default()
            });
        }
    }

    #[gpui::test]
    fn an_install_page_grows_out_of_its_card_and_turns_back_anywhere(
        cx: &mut gpui::TestAppContext,
    ) {
        const PAGE: &str = "mod-install";
        const CARD: &str = "mod-Sodium-id";
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        let cx = &mut cx;
        test_app::at_rest(cx);
        let card = place(CARD, cx);
        let back = |cx: &mut gpui::VisualTestContext| {
            page.update(cx, |page, cx| assert!(page.back(cx)));
            cx.run_until_parked();
        };
        let open_page = |cx: &gpui::VisualTestContext| page.read_with(cx, details);

        double_click(CARD, cx);
        let opened = open_page(cx).expect("the install page opens");
        assert_eq!(place(CARD, cx), card, "it starts as the card");
        assert!(frame(cx, 80 * MS));
        let growing = place(CARD, cx);
        assert!(
            growing.size.width > card.size.width,
            "the card itself grows"
        );
        // Back before it has grown.
        back(cx);
        assert_eq!(place(CARD, cx), growing, "it turns without a jump");
        assert!(open_page(cx).is_none(), "the results are back at once");
        assert!(frame(cx, 120 * MS));
        let shrinking = place(CARD, cx);
        assert!(shrinking.size.width < growing.size.width);
        assert!(shrinking.size.width > card.size.width);

        // And opened again before it is gone, by the card that flies.
        double_click(CARD, cx);
        assert_eq!(open_page(cx).as_ref(), Some(&opened), "the same page");
        assert_eq!(place(CARD, cx), shrinking, "it turns without a jump");
        // All the way out, without a jump where the page takes over.
        let mut last = shrinking.left();
        while frame(cx, 10 * MS) {
            let now = cx.debug_bounds(PAGE).unwrap_or_else(|| place(CARD, cx));
            let now = now.left();
            assert!((last - now).abs() < px(60.), "{last} to {now}");
            last = now;
        }
        test_app::at_rest(cx);
        let rest = place(PAGE, cx);
        assert!(!frame(cx, 50 * MS), "nothing asks for frames");
        assert!(cx.debug_bounds(CARD).is_none(), "it covers them");

        back(cx);
        assert_eq!(place(PAGE, cx), rest, "it leaves from where it is");
        assert!(frame(cx, 100 * MS));
        assert!(place(CARD, cx).size.width > card.size.width);
        // All the way, and never away from it.
        let mut last = place(CARD, cx);
        while frame(cx, 10 * MS) {
            let now = place(CARD, cx);
            assert!(now.size.width <= last.size.width && now.size.width >= card.size.width);
            // As far down as it is across.
            let across = (now.size.width - card.size.width) / (rest.size.width - card.size.width);
            let down = (now.size.height - card.size.height) / (rest.size.height - card.size.height);
            assert!((across - down).abs() < 0.02, "{across} across, {down} down");
            last = now;
        }
        assert_eq!(place(CARD, cx), card, "it is the card again");
        assert!((last.origin - card.origin).magnitude() < 2., "{last:?}");
        assert!(cx.debug_bounds(PAGE).is_none());
        assert!(!frame(cx, 50 * MS), "nothing asks for frames");

        cx.update(|_, cx| cx.set_reduce_motion(true));
        double_click(CARD, cx);
        assert_eq!(place(PAGE, cx), rest);
        // What is under the pointer now answers it.
        frame(cx, MS);
        assert!(!frame(cx, MS));
        back(cx);
        assert!(cx.debug_bounds(PAGE).is_none());
        assert_eq!(place(CARD, cx), card);
    }

    #[gpui::test]
    fn an_install_page_hidden_as_it_closes_is_gone(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        test_app::at_rest(&mut cx);
        double_click("mod-Sodium-id", &mut cx);
        test_app::at_rest(&mut cx);
        page.update_in(&mut cx, |page, window, cx| {
            page.back(cx);
            page.hidden(cx);
            page.revalidate(window, cx);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("install-details").is_none());
    }

    #[gpui::test]
    fn keys_dont_reach_an_install_page_that_closes(cx: &mut gpui::TestAppContext) {
        for closes in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (page, mut cx, _) = with_sodium(dir.path(), cx);
            test_app::at_rest(&mut cx);
            double_click("mod-Sodium-id", &mut cx);
            let view = page.read_with(&cx, details).unwrap();
            test_app::wait_for(&mut cx, "the install page's pickers", |cx| {
                view.read_with(cx, |view, cx| view.ready(cx))
            });
            test_app::at_rest(&mut cx);
            // Install is the last but one.
            cx.update(|window, cx| {
                window.activate_window();
                window.blur(cx);
                window.focus_prev(cx);
                window.focus_prev(cx);
            });
            if closes {
                page.update(&mut cx, |page, cx| page.back(cx));
            }
            cx.run_until_parked();
            let keystroke = Keystroke::parse("enter").unwrap();
            let down = KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            };
            // Asked at once, since the install fails.
            let installing = cx.update(|window, cx| {
                window.dispatch_event(PlatformInput::KeyDown(down), cx);
                window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
                view.read(cx).installing(cx)
            });
            assert_eq!(installing, !closes);
        }
    }

    /// Shows 25 mods for a search, and one more to be found further.
    fn show_many(page: &Entity<SearchPage>, cx: &mut gpui::VisualTestContext) {
        const NAMES: [&str; 25] = [
            "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q",
            "R", "S", "T", "U", "V", "W", "X", "Y",
        ];
        let mods = NAMES.iter().rev().zip(1..);
        let mods = mods.map(|(name, downloads)| result(name, ModSource::Online, downloads, ""));
        page.update(cx, |page, cx| show(page, found(vec![mods.collect()]), cx));
        test_app::at_rest(cx);
    }

    #[gpui::test]
    fn cards_come_in_from_the_first_on_screen(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        let cx = &mut cx;
        // One column.
        cx.simulate_resize(size(px(800.), px(700.)));
        show_many(&page, cx);
        let names = ["mod-A-id", "mod-B-id", "mod-H-id", "mod-I-id", "mod-J-id"];
        let tops =
            |cx: &mut gpui::VisualTestContext| names.map(|name| f32::from(place(name, cx).top()));
        let below =
            |at: [f32; 5], rest: [f32; 5]| std::array::from_fn::<_, 5, _>(|i| at[i] - rest[i]);
        let results = page.read_with(cx, |page, _| page.results.clone());
        let replay = |cx: &mut gpui::VisualTestContext| {
            results.update(cx, |results, cx| {
                results.replay_entrance();
                cx.notify();
            });
            cx.run_until_parked();
        };

        let rest = tops(cx);
        replay(cx);
        assert_eq!(below(tops(cx), rest), [24.; 5]);
        assert!(frame(cx, 60 * MS));
        let [a, b, h, ..] = below(tops(cx), rest);
        assert!(a < b && b < h && h == 24., "{a} {b} {h}");
        test_app::at_rest(cx);
        assert_eq!(tops(cx), rest);
        assert!(!frame(cx, 50 * MS), "nothing asks for frames");

        // Scrolled to where H is cut off at the top.
        let screen = results.read_with(cx, |results, _| results.scroll.bounds());
        let up = rest[2] - f32::from(screen.top()) + 20.;
        results.update(cx, |results, cx| {
            results.scroll.set_offset(point(px(0.), px(-up)));
            cx.notify();
        });
        test_app::at_rest(cx);
        let rest = tops(cx);
        assert!(rest[2] < screen.top().into() && rest[3] > screen.top().into());
        replay(cx);
        assert!(frame(cx, 40 * MS));
        let [a, b, h, i, j] = below(tops(cx), rest);
        assert_eq!([a, b], [0., 0.], "nobody sees them");
        assert!(h < i && i < j, "{h} {i} {j}");

        // Another page starts at its top.
        results.update(cx, |results, cx| results.set_page(0, cx));
        cx.run_until_parked();
        assert!(frame(cx, 40 * MS));
        let [a, b] = ["mod-A-id", "mod-B-id"].map(|name| place(name, cx).top());
        test_app::at_rest(cx);
        assert!(a > place("mod-A-id", cx).top() && b > place("mod-B-id", cx).top());

        cx.update(|_, cx| cx.set_reduce_motion(true));
        let rest = tops(cx);
        replay(cx);
        assert_eq!(tops(cx), rest);
        assert!(!frame(cx, MS));
    }

    #[gpui::test]
    fn what_is_found_further_comes_in_after_the_arrow_slid_away(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        let cx = &mut cx;
        // One column.
        cx.simulate_resize(size(px(800.), px(700.)));
        test_app::at_rest(cx);
        let results = page.read_with(cx, |page, _| page.results.clone());
        let arrow = |cx: &mut gpui::VisualTestContext| f32::from(place("further", cx).left());
        let more = |more: More, cx: &mut gpui::VisualTestContext| {
            results.update(cx, |results, cx| {
                let Loadable::Ready(found) = &mut results.found else {
                    unreachable!()
                };
                found.more = more;
                cx.notify();
            });
            cx.run_until_parked();
        };
        let rest = arrow(cx);
        more(More::Loading, cx);
        assert_eq!(arrow(cx), rest);
        assert!(frame(cx, 60 * MS));
        let sliding = arrow(cx) - rest;
        assert!(sliding > 20. && sliding < 240., "{sliding}");
        test_app::at_rest(cx);
        assert_eq!(arrow(cx), rest + 260.);
        assert!(!frame(cx, 50 * MS), "nothing asks for frames");

        let sodium = place("mod-Sodium-id", cx);
        let iris = result("Iris", ModSource::Online, 5, "2026-01-01");
        results.update(cx, |results, cx| {
            results.append(
                vec![(Provider::Modrinth, Ok(vec![iris]))],
                SortBy::Downloads,
            );
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(place("mod-Sodium-id", cx), sodium, "it was there before");
        assert_eq!(test_app::comes_in("mod-Iris-id", cx), 24.);
        assert_eq!(place("mod-Sodium-id", cx), sodium);
        assert_eq!(arrow(cx), rest, "it is back for the next time");
    }

    #[gpui::test]
    fn what_replaces_the_spinner_without_a_result_comes_in(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        page.update(&mut cx, |page, cx| {
            page.results.update(cx, |results, cx| {
                results.found = Loadable::Loading;
                cx.notify();
            })
        });
        test_app::at_rest(&mut cx);
        page.update(&mut cx, |page, cx| show(page, found(vec![Vec::new()]), cx));
        cx.run_until_parked();
        assert_eq!(test_app::comes_in("results", &mut cx), 8.);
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
        test_app::wait_for(&mut cx, "the host", test_app::has_answers);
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
            page.results
                .update(cx, |results, cx| results.press(press, &card, cx));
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
        page.install_pages.read(cx).top(cx).cloned()
    }
}
