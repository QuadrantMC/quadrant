//! Finds data packs for a world where they are published, and adds them.

use std::{collections::HashSet, time::Duration};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, Styled as _, Subscription, Task, Window, div,
    list, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    Icon, WindowExt as _, h_flex,
    input::{Enter, InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use quadrant_core::{
    install::ProjectRef,
    models::ModType,
    providers::{Project, Provider, SearchQuery, SortBy},
};

use super::{Act, DataPacks, Op};
use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{self, Ask, Ready},
    i18n::{t, t_with},
    instances::Instances,
    loadable::Loadable,
    ops::{Ended, InFlight},
    pages::{
        entry_tabs::ui,
        mod_grid::HintedList,
        mod_ui::{ModCard, mod_icon},
        search::found::{Answer, Found, More, search_all},
    },
    prefs::Prefs,
    theme::Tone,
    web::open_external,
    widgets,
};

/// How long the typing rests before the providers are asked.
const TYPING: Duration = Duration::from_millis(300);
const ROW_HINT: Pixels = px(68.);

#[derive(Clone, PartialEq, Eq, Debug)]
enum Row {
    Pack {
        source: SharedString,
        id: String,
    },
    /// Asks for more, or says that it is asked for.
    Further,
}

pub struct Finder {
    packs: Entity<DataPacks>,
    /// The Minecraft version of the game.
    version: Option<String>,
    input: Entity<InputState>,
    /// What was asked for last, and in which order.
    text: String,
    found: Loadable<Found>,
    asking: Task<()>,
    /// Projects that were added since this was opened.
    added: HashSet<String>,
    list: HintedList,
    rows: Vec<Row>,
    /// What was found is another search's, so it starts at its top.
    is_new: bool,
    _subscriptions: [Subscription; 3],
}

impl Finder {
    pub fn open(packs: &Entity<DataPacks>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let finder = cx.new(|cx| Self::new(packs.clone(), window, cx));
        let shown = finder.clone();
        Ask::reading(t("searchDataPacks")).of_launcher().open_form(
            move |_, _| shown.clone(),
            |_| Ready::Yes,
            |dialog, window, cx| window.close_dialog_by_id(dialog, cx),
            window,
            cx,
        );
        finder
    }

    fn new(packs: Entity<DataPacks>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("search")));
        let ops = InFlight::<Op>::global(cx);
        let subscriptions = [
            cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                let text = input.read(cx).value().trim().to_lowercase();
                if matches!(event, InputEvent::Change) && text != this.text {
                    this.text = text;
                    this.search(TYPING, cx);
                }
            }),
            cx.subscribe(&ops, |this, _, ended: &Ended<Op>, cx| {
                if let (Act::Install { project, .. }, Ok(_)) = (&ended.op.act, &ended.result) {
                    this.added.insert(project.id.clone());
                }
                cx.notify();
            }),
            cx.observe(&packs, |_, _, cx| cx.notify()),
        ];
        let instances = Instances::global(cx);
        let info = instances.read(cx).get(&packs.read(cx).of);
        let mut this = Self {
            version: info.map(|info| info.instance.minecraft_version.clone()),
            packs,
            input,
            text: String::new(),
            found: Loadable::Idle,
            asking: Task::ready(()),
            added: HashSet::new(),
            list: HintedList::new(ROW_HINT),
            rows: Vec::new(),
            is_new: false,
            _subscriptions: subscriptions,
        };
        this.search(Duration::ZERO, cx);
        this
    }

    /// The most used ones come first until something is typed.
    fn sort(&self) -> SortBy {
        match self.text.is_empty() {
            true => SortBy::Downloads,
            false => SortBy::Relevance,
        }
    }

    /// Asks the providers from `offsets` on, one for each of them, and answers
    /// with the one that the user prefers.
    fn ask(
        &self,
        offsets: Vec<usize>,
        cx: &App,
    ) -> Task<anyhow::Result<(Vec<Answer>, Option<Provider>)>> {
        let query = SearchQuery {
            text: self.text.clone(),
            mod_type: ModType::DataPack,
            minecraft_version: self.version.clone(),
            mod_loader: None,
            categories: Vec::new(),
            open_source: false,
            sort: self.sort(),
            offset: 0,
        };
        Backend::global(cx).run(cx, move |host| async move {
            let providers = host.enabled_providers()?;
            let preferred = providers.first().copied();
            let mut offsets = offsets.into_iter();
            let requests = providers.into_iter().map(|provider| {
                let offset = offsets.next().unwrap_or(0).try_into().unwrap_or(u32::MAX);
                (
                    provider,
                    SearchQuery {
                        offset,
                        ..query.clone()
                    },
                )
            });
            Ok((search_all(requests.collect()).await, preferred))
        })
    }

    fn search(&mut self, after: Duration, cx: &mut Context<Self>) {
        // What was found before stays until the answer is there.
        self.found.reload();
        self.asking = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            let Ok(asked) = this.update(cx, |this, cx| this.ask(Vec::new(), cx)) else {
                return;
            };
            let answers = asked.await;
            let _ = this.update(cx, |this, cx| {
                let sort = this.sort();
                this.show(
                    answers.and_then(|(answers, preferred)| Found::new(answers, sort, preferred)),
                );
                cx.notify();
            });
        });
        cx.notify();
    }

    fn show(&mut self, found: anyhow::Result<Found>) {
        self.found = Loadable::from_result(found);
        self.is_new = true;
    }

    fn search_further(&mut self, cx: &mut Context<Self>) {
        // Another search is on its way, and this would take its place.
        if !self.asking.is_ready() {
            return;
        }
        let Loadable::Ready(found) = &mut self.found else {
            return;
        };
        let Some(offsets) = found.ask_further() else {
            return;
        };
        let asked = self.ask(offsets, cx);
        self.asking = cx.spawn(async move |this, cx| {
            let answers = asked.await;
            let _ = this.update(cx, |this, cx| {
                let sort = this.sort();
                if let Loadable::Ready(found) = &mut this.found {
                    match answers {
                        Ok((answers, _)) => found.extend(answers, sort),
                        Err(_) => found.more = More::Available,
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn rows(&self) -> Vec<Row> {
        let Loadable::Ready(found) = &self.found else {
            return Vec::new();
        };
        let packs = found.shown.iter().map(|card| Row::Pack {
            source: crate::pages::mod_ui::source_label(&card.project.source),
            id: card.project.id.clone(),
        });
        let further =
            (!found.shown.is_empty() && found.more != More::Exhausted).then_some(Row::Further);
        packs.chain(further).collect()
    }

    fn render_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Loadable::Ready(found) = &self.found else {
            return div().into_any_element();
        };
        let row = match found.shown.get(ix) {
            Some(card) => {
                let card = card.clone();
                self.render_found(&card, cx)
            }
            None => {
                let further = widgets::pill_button(
                    "data-packs-further",
                    Tone::Control,
                    t("searchFurther"),
                    None,
                    cx,
                )
                .loading(found.more == More::Loading)
                .on_click(cx.listener(|this, _, _, cx| this.search_further(cx)));
                h_flex().w_full().py_2().justify_center().child(further)
            }
        };
        // Room for the scrollbar.
        div().w_full().pr_3().child(row).into_any_element()
    }

    fn render_found(&self, card: &ModCard, cx: &mut Context<Self>) -> gpui::Div {
        let project = &card.project;
        let packs = self.packs.read(cx);
        let is_there = card.records().any(|project| {
            self.added.contains(&project.id) || packs.has(&project.source, &project.id)
        });
        let round = Prefs::global(cx).clip_icons;
        let icon = mod_icon(&project.mod_icon_url, &project.name, rems(2.75), round);
        let what = SharedString::from(project.description.replace(['\n', '\r'], " "));
        ui::row(format!("found-{}", project.id))
            .child(icon)
            .child(ui::about(project.name.clone().into(), ui::line(what)))
            .child(match is_there {
                true => h_flex()
                    .flex_none()
                    .gap_1()
                    .text_sm()
                    .child(Icon::new(MdIcon::Check).size_4())
                    .child(t("installed"))
                    .into_any_element(),
                false => self.render_add(project, cx).into_any_element(),
            })
    }

    fn render_add(&self, project: &Project, cx: &mut Context<Self>) -> widgets::Button {
        let selector = format!("add-{}", project.id);
        let provider = project.source.provider().ok();
        // The others are only to be had from their page.
        let adds = provider.filter(|_| project.distributable).map(|provider| {
            self.packs.read(cx).act(Act::Install {
                project: ProjectRef {
                    provider,
                    id: project.id.clone(),
                },
                called: project.name.clone(),
            })
        });
        let (icon, label) = match adds {
            Some(_) => (MdIcon::Add, t("addDataPack")),
            None => (MdIcon::OpenInNew, t("openInTheWeb")),
        };
        let packs = self.packs.clone();
        let busy = packs.update(cx, |packs, cx| packs.is_busy(cx));
        let runs = adds
            .as_ref()
            .is_some_and(|op| InFlight::<Op>::is_any(cx, |other| other == op));
        let url = project.url.clone();
        widgets::small_pill_button(
            SharedString::from(selector.clone()),
            Tone::Control,
            label,
            Some(icon),
            cx,
        )
        .debug_selector(move || selector)
        .loading(runs)
        .map(widgets::disabled_when(busy && !runs && adds.is_some()))
        .on_click(move |_, _, cx| match &adds {
            Some(op) => {
                InFlight::start(op.clone(), cx);
            }
            None => open_external(&url, cx),
        })
    }
}

impl Render for Finder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows();
        self.list.show(&mut self.rows, rows);
        if std::mem::take(&mut self.is_new) {
            self.list.state.scroll_to(Default::default());
        }
        let content = match &self.found {
            Loadable::Ready(found) if found.shown.is_empty() => ui::nothing(t("noDataPacksFound"))
                .text_center()
                .into_any_element(),
            Loadable::Ready(_) => div()
                .size_full()
                .relative()
                .child(
                    list(
                        self.list.state.clone(),
                        cx.processor(|this, ix, _, cx| this.render_row(ix, cx)),
                    )
                    .size_full(),
                )
                .child(self.list.probe(cx.entity_id()))
                .vertical_scrollbar(&self.list.state)
                .into_any_element(),
            Loadable::Failed(error) => widgets::failed_state(error).into_any_element(),
            _ => h_flex()
                .size_full()
                .justify_center()
                .child(widgets::circular_progress("progress"))
                .into_any_element(),
        };
        let missing = match &self.found {
            Loadable::Ready(found) => &found.missing[..],
            _ => &[],
        };
        let missing = (!missing.is_empty()).then(|| {
            let sources: Vec<_> = missing.iter().map(|provider| provider.label()).collect();
            let sources = [("sources", &*sources.join(", "))];
            div()
                .debug_selector(|| "missing-packs".into())
                .flex_none()
                .child(widgets::note(t_with("resultsMissingFrom", &sources)))
        });
        // As high whatever is found, so nothing moves while one types.
        let rem = window.rem_size();
        let search = rems(3.25) * rem;
        let height = (dialog::room(window) - search).min(rems(26.) * rem);
        v_flex()
            .gap_3()
            .child(
                // Enter in it doesn't press Close.
                ui::search_field("data-pack-query", &self.input).on_action(|_: &Enter, _, _| {}),
            )
            .child(
                v_flex()
                    .w_full()
                    .h(height)
                    .gap_2()
                    .child(div().w_full().flex_1().min_h_0().child(content))
                    .children(missing),
            )
    }
}
