//! The Search page, after `SearchPage` in the desktop app: a query, the
//! filters sidebar, and a paged grid of results from every enabled provider.

mod controls;
pub mod logic;
#[cfg(any(feature = "screenshot", feature = "perf"))]
mod preview;

use std::{collections::HashSet, rc::Rc, sync::Arc, time::Instant};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, Context, Entity,
    FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Rems, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, div, point, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    Disableable as _, Icon, h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    select::{SearchableVec, Select, SelectEvent, SelectState},
    tooltip::Tooltip,
    v_flex,
};
use quadrant_core::{
    links::ModLink,
    mc_mod::{ModType, Project, Provider, SearchCategory, SearchQuery, SortBy, get_versions},
    models::{LocalModpack, ModLoader},
    search::{MergedCategory, merge_categories, order_results},
    settings,
};
use serde_json::{Value, json};

use self::logic::{
    Chip, ContentType, Filters, PAGE_SIZE, Section, loader_options, page_count, sections,
    sort_label_key,
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{describe, t, t_with},
    installs::{InstallRequest, Installs, ModOp},
    loadable::Loadable,
    local_packs::{LocalPacks, Watch},
    motion::{self, CardEntrance},
    ops::{Ended, InFlight},
    pages::{
        install_location::LocationPicker,
        mod_grid::{self, CardSlot, RowHeights, WidthProbe},
        mod_install::{InstallViewEvent, LastUsed, ModInstallView, remember},
        mod_ui::{
            self, CardPress, CardStatus, ModCard, Offer, OnCardPress, Primary, card_key, mod_card,
            pack_label,
        },
    },
    prefs::Prefs,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Choice},
};

/// Whether "search further" can fetch more.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum More {
    Available,
    Loading,
    Exhausted,
}

/// What one provider of a search answered.
type Answer = (Provider, anyhow::Result<Vec<Project>>);

struct Results {
    /// Each searched provider's answers, in request order, so a further
    /// page lines up with the list it extends.
    lists: Vec<Vec<Project>>,
    /// The providers that failed when they were last asked. Searching further
    /// asks them for the same results again.
    missing: Vec<Provider>,
    /// `lists` merged in the sort order.
    shown: Vec<ModCard>,
    more: More,
    /// Installed since they were found, by mod id and the location picked for
    /// it: their download button retires.
    installed: HashSet<(String, Option<String>)>,
}

impl Results {
    /// A search's first answers, or the first error when every provider
    /// failed.
    fn new(mut answers: Vec<Answer>, sort: SortBy) -> anyhow::Result<Self> {
        if answers.iter().all(|(_, answer)| answer.is_err()) {
            answers
                .drain(..)
                .try_for_each(|(_, answer)| answer.map(drop))?;
        }
        let mut results = Self {
            lists: vec![Vec::new(); answers.len()],
            missing: Vec::new(),
            shown: Vec::new(),
            more: More::Available,
            installed: HashSet::new(),
        };
        results.extend(answers, sort);
        Ok(results)
    }

    /// Adds what the providers answered when asked further.
    fn extend(&mut self, answers: Vec<Answer>, sort: SortBy) {
        let before = self.found();
        self.missing.clear();
        for (list, (provider, answer)) in self.lists.iter_mut().zip(answers) {
            match answer {
                Ok(more) => list.extend(more),
                Err(_) => self.missing.push(provider),
            }
        }
        self.more = if self.found() == before && self.missing.is_empty() {
            More::Exhausted
        } else {
            More::Available
        };
        self.order(sort);
    }

    fn found(&self) -> usize {
        self.lists.iter().map(Vec::len).sum()
    }

    fn order(&mut self, sort: SortBy) {
        self.shown = order_results(&self.lists, sort)
            .into_iter()
            .map(|project| ModCard::new(project, Offer::Install))
            .collect();
    }
}

/// What the page restores on start: the saved filters and the versions to
/// pick from.
struct Boot {
    filters: Filters,
    filters_open: bool,
    versions: Vec<String>,
}

type Picker<V> = Entity<SelectState<SearchableVec<Choice<V>>>>;

pub struct SearchPage {
    query: Entity<InputState>,
    /// The query the shown results answer, kept for "search further".
    submitted: String,
    filters: Filters,
    filters_open: bool,
    /// Facet sections the user folded away, by header.
    folded: Vec<String>,
    categories: Loadable<Vec<MergedCategory>>,
    /// `categories` grouped for the sidebar, made as they load.
    facets: Vec<Section>,
    packs: Entity<LocalPacks>,
    /// Held while the page is shown.
    watch: Option<Watch>,
    results: Loadable<Results>,
    page: usize,
    /// What each card's mod is doing, whichever page started it.
    installs: Entity<Installs>,
    /// Install pages opened from a result, the newest on top.
    details: InstallPages<(Entity<ModInstallView>, Subscription)>,
    target_picker: Picker<Option<String>>,
    version_picker: Picker<Option<String>>,
    sort_picker: Picker<SortBy>,
    /// Where a quick-installed pack goes. Not saved: it follows the
    /// content type.
    install_to: Entity<LocationPicker>,
    results_scroll: ScrollHandle,
    /// How wide the results panel was last frame, for its column count.
    results_width: WidthProbe,
    /// The result grid's row heights, so an unchanged grid lays out once.
    row_heights: RowHeights,
    /// The filters sidebar folding away or out, its clock starting at the
    /// first frame that draws it, and its width share and panel opacity this
    /// frame.
    sidebar: Option<Option<Instant>>,
    sidebar_frame: Option<(f32, f32)>,
    /// Changes as the sidebar starts and stops moving. Part of the result
    /// rows' height keys, so the cards are measured again for the width the
    /// sidebar leaves them, but not on every frame while it moves.
    sidebar_epoch: u64,
    /// The result cards' `Mod.tsx` entrance, and where it puts them this
    /// frame.
    entrance: CardEntrance,
    card_frame: Option<(Pixels, f32)>,
    filters_scroll: ScrollHandle,
    /// The newest search; replacing it drops a stale one's answer.
    searching: Task<()>,
    loading_categories: Task<()>,
    /// The saved filters, once read, while the modpacks they may name
    /// aren't yet.
    boot: Option<Boot>,
    /// Until the saved filters load, changes don't search or save.
    booted: bool,
    _subscriptions: Vec<Subscription>,
}

impl SearchPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filters = Filters::default();
        let query =
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder(filters.content)));
        let target_picker =
            cx.new(|cx| SelectState::new(SearchableVec::new(vec![no_target()]), None, window, cx));
        let version_picker = cx.new(|cx| {
            SelectState::new(SearchableVec::new(vec![any_version()]), None, window, cx)
                .searchable(true)
        });
        let sorts = SortBy::ALL.map(|sort| Choice::translated(sort_label_key(sort), sort));
        let sort_picker =
            cx.new(|cx| SelectState::new(SearchableVec::new(sorts.to_vec()), None, window, cx));
        let packs = LocalPacks::global(cx);
        let installs = Installs::global(cx);
        let ops = InFlight::global(cx);
        let subscriptions = vec![
            cx.observe(&installs, |_, _, cx| cx.notify()),
            cx.subscribe(&ops, |this, _, ended: &Ended<ModOp>, cx| {
                if let (ModOp::Install(request), Ok(())) = (&ended.op, &ended.result) {
                    this.retire(request);
                    cx.notify();
                }
            }),
            cx.observe_in(&packs, window, |this, _, window, cx| {
                this.offer_targets(window, cx);
                this.finish_boot(window, cx);
                cx.notify();
            }),
            cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.search(false, cx);
                }
            }),
            cx.subscribe_in(&target_picker, window, |this, _, event, window, cx| {
                let SelectEvent::Confirm(Some(name)) = event else {
                    return;
                };
                this.pick_target(name.clone(), window, cx);
            }),
            cx.subscribe_in(&version_picker, window, |this, _, event, window, cx| {
                let SelectEvent::Confirm(Some(version)) = event else {
                    return;
                };
                let version = version.clone();
                remember(cx, LastUsed::Version(version.as_deref()));
                let target = this.target_modpack(cx);
                this.change(window, cx, |filters| {
                    filters.set_version(version, target.as_deref())
                });
            }),
            // The query's placeholder follows a language change.
            cx.observe_global_in::<Prefs>(window, |this, window, cx| {
                let content = this.filters.content;
                this.query.update(cx, |query, cx| {
                    query.set_placeholder(placeholder(content), window, cx)
                })
            }),
            cx.subscribe_in(&sort_picker, window, |this, _, event, window, cx| {
                let SelectEvent::Confirm(Some(sort)) = event else {
                    return;
                };
                let sort = *sort;
                this.change(window, cx, |filters| filters.sort = sort);
            }),
        ];
        let mut page = Self {
            query,
            submitted: String::new(),
            filters,
            filters_open: true,
            folded: Vec::new(),
            categories: Loadable::Idle,
            facets: Vec::new(),
            packs,
            watch: Some(LocalPacks::watch(cx)),
            results: Loadable::Loading,
            page: 0,
            installs,
            details: InstallPages::new(),
            target_picker,
            version_picker,
            sort_picker,
            install_to: cx.new(|cx| LocationPicker::new(window, cx)),
            results_scroll: ScrollHandle::new(),
            results_width: WidthProbe::default(),
            row_heights: RowHeights::default(),
            sidebar: None,
            sidebar_frame: None,
            sidebar_epoch: 0,
            entrance: CardEntrance::Rest,
            card_frame: None,
            filters_scroll: ScrollHandle::new(),
            searching: Task::ready(()),
            loading_categories: Task::ready(()),
            boot: None,
            booted: false,
            _subscriptions: subscriptions,
        };
        page.offer_targets(window, cx);
        page.start_boot(window, cx);
        page
    }

    fn start_boot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move {
            // A version list that fails to load leaves only "Any version".
            let versions = get_versions()
                .await
                .map(|versions| versions.into_iter().map(|v| v.version).collect())
                .unwrap_or_default();
            let config = host.config_values()?;
            let (filters, filters_open) = restore_filters(
                config.get("searchFilters"),
                settings::CURSEFORGE.read(&config),
                settings::MODRINTH.read(&config),
            );
            Ok(Boot {
                filters,
                filters_open,
                versions,
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.boot = Some(result.unwrap_or_else(|error| {
                    log::warn!("Couldn't read the search filters: {error:#}");
                    Boot {
                        filters: Filters::default(),
                        filters_open: true,
                        versions: Vec::new(),
                    }
                }));
                this.finish_boot(window, cx);
            });
        })
        .detach();
    }

    /// Restores the saved filters once they and the modpacks are read, and
    /// searches with them.
    fn finish_boot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let packs = self.packs.read(cx);
        if matches!(packs.packs(), Loadable::Loading) {
            return;
        }
        let Some(boot) = self.boot.take() else {
            return;
        };
        self.filters = boot.filters;
        self.filters_open = boot.filters_open;
        if self.target_modpack(cx).is_none() {
            self.filters.target = None;
        }
        let versions: Vec<_> = std::iter::once(any_version())
            .chain(
                boot.versions
                    .into_iter()
                    .map(|version| Choice::new(version.clone(), Some(version))),
            )
            .collect();
        self.version_picker.update(cx, |picker, cx| {
            picker.set_items(SearchableVec::new(versions), window, cx)
        });
        self.query.update(cx, |query, cx| {
            query.set_placeholder(placeholder(self.filters.content), window, cx)
        });
        self.booted = true;
        self.load_locations(window, cx);
        self.sync_pickers(window, cx);
        self.load_categories(cx);
        self.search(false, cx);
    }

    /// Fills the target picker with the modpacks as they are now.
    fn offer_targets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choices: Vec<_> = std::iter::once(no_target())
            .chain(self.packs.read(cx).listed().map(|modpack| {
                let choice = Choice::new(pack_label(modpack), Some(modpack.name.clone()));
                if modpack.is_applied {
                    choice.noted("currentModpack")
                } else {
                    choice
                }
            }))
            .collect();
        let target = self.filters.target.clone();
        self.target_picker.update(cx, |picker, cx| {
            picker.set_items(SearchableVec::new(choices), window, cx);
            picker.set_selected_value(&target, window, cx);
        });
    }

    /// Re-reads the "Install to" locations as the page is shown again, once
    /// the first load is done.
    pub fn revalidate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.watch = Some(LocalPacks::watch(cx));
        if !self.booted {
            return;
        }
        // The desktop app mounts the page, and its cards, again. Under an
        // install page they wait: coming back from it plays nothing.
        if self.details.is_empty() {
            self.entrance.restart();
        }
        let mod_type = self.filters.content.mod_type();
        self.install_to
            .update(cx, |picker, cx| picker.revalidate(mod_type, window, cx));
    }

    /// Once the page is hidden the folders needn't be watched for it.
    pub fn hidden(&mut self) {
        self.watch = None;
    }

    fn categories(&self) -> &[MergedCategory] {
        match &self.categories {
            Loadable::Ready(categories) => categories,
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => &[],
        }
    }

    /// The modpack the results install into, while it exists.
    fn target_modpack(&self, cx: &App) -> Option<Arc<LocalModpack>> {
        self.pickable(self.filters.target.as_ref()?, cx)
    }

    /// The modpack called `name`, if the target picker offers it.
    fn pickable(&self, name: &str, cx: &App) -> Option<Arc<LocalModpack>> {
        let mut packs = self.packs.read(cx).listed();
        packs.find(|modpack| modpack.name == name).cloned()
    }

    /// Applies a filter change, then saves the filters and searches again.
    fn change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Filters),
    ) {
        let before = self.filters.clone();
        edit(&mut self.filters);
        if self.filters == before {
            return;
        }
        if self.filters.content != before.content {
            self.query.update(cx, |query, cx| {
                query.set_placeholder(placeholder(self.filters.content), window, cx)
            });
            self.load_locations(window, cx);
        }
        if self.filters.content != before.content
            || self.filters.curseforge != before.curseforge
            || self.filters.modrinth != before.modrinth
        {
            self.load_categories(cx);
        }
        self.sync_pickers(window, cx);
        self.save(cx);
        self.search(false, cx);
    }

    pub fn select_content(
        &mut self,
        content: ContentType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change(window, cx, |filters| filters.select_content(content));
    }

    fn load_locations(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mod_type = self.filters.content.mod_type();
        self.install_to.update(cx, |picker, cx| {
            picker.load_for_search(mod_type, window, cx)
        });
    }

    pub fn pick_target(
        &mut self,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modpack = name.and_then(|name| self.pickable(&name, cx));
        if let Some(modpack) = &modpack {
            remember(cx, LastUsed::Pack(modpack));
        }
        self.change(window, cx, |filters| {
            filters.select_target(modpack.as_deref())
        });
    }

    fn pick_loader(
        &mut self,
        loader: Option<ModLoader>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        remember(cx, LastUsed::Loader(loader));
        let target = self.target_modpack(cx);
        self.change(window, cx, |filters| {
            filters.set_loader(loader, target.as_deref())
        });
    }

    /// Points the pickers at the filters after a change made elsewhere,
    /// such as a removed chip.
    fn sync_pickers(&self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.filters.target.clone();
        self.target_picker.update(cx, |picker, cx| {
            picker.set_selected_value(&target, window, cx)
        });
        let version = self.filters.version.clone();
        self.version_picker.update(cx, |picker, cx| {
            picker.set_selected_value(&version, window, cx)
        });
        let sort = self.filters.sort;
        self.sort_picker.update(cx, |picker, cx| {
            picker.set_selected_value(&sort, window, cx)
        });
    }

    fn save(&self, cx: &mut Context<Self>) {
        if !self.booted {
            return;
        }
        let saved = save_filters(&self.filters, self.filters_open);
        Backend::global(cx).run_logged(cx, "save the search filters", move |host| async move {
            host.set_config_value("searchFilters", saved)
        });
    }

    fn load_categories(&mut self, cx: &mut Context<Self>) {
        let curseforge = self.filters.curseforge && Provider::CurseForge.is_available();
        let modrinth = self.filters.modrinth;
        let mod_type = self.filters.content.mod_type();
        self.categories = Loadable::Loading;
        self.facets.clear();
        let task = Backend::global(cx).run(cx, move |_| async move {
            let fetch = |enabled: bool, provider: Provider| async move {
                if !enabled {
                    return Vec::new();
                }
                // A provider without facets leaves the sidebar without them.
                provider.categories(mod_type).await.unwrap_or_default()
            };
            let (curseforge, modrinth): (Vec<SearchCategory>, _) = futures::join!(
                fetch(curseforge, Provider::CurseForge),
                fetch(modrinth, Provider::Modrinth)
            );
            Ok(merge_categories(&curseforge, &modrinth))
        });
        self.loading_categories = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.categories = Loadable::from_result(result);
                this.facets = sections(this.categories());
                // Picked categories gain or lose provider ids with the
                // taxonomy, which changes the requests.
                if !this.filters.selected.is_empty() {
                    this.search(false, cx);
                }
                cx.notify();
            });
        });
    }

    /// Searches every active provider. `further` asks each for the page
    /// after the results it already returned and appends them.
    fn search(&mut self, further: bool, cx: &mut Context<Self>) {
        if !self.booted {
            return;
        }
        let offsets: Vec<usize> = match (&self.results, further) {
            (Loadable::Ready(results), true) => results.lists.iter().map(Vec::len).collect(),
            _ => Vec::new(),
        };
        if further {
            match &mut self.results {
                Loadable::Ready(results) if results.more == More::Available => {
                    results.more = More::Loading
                }
                _ => return,
            }
        } else {
            self.submitted = self.query.read(cx).value().to_string();
            self.results = Loadable::Loading;
            self.page = 0;
            self.results_scroll.set_offset(point(px(0.), px(0.)));
        }
        let requests = self
            .filters
            .requests(&self.submitted, self.categories(), &offsets);
        let sort = self.filters.sort;
        let task =
            Backend::global(cx).run(cx, move |_| async move { Ok(search_all(requests).await) });
        self.searching = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match (&mut this.results, result) {
                    (Loadable::Ready(results), Ok(answers)) if further => {
                        results.extend(answers, sort)
                    }
                    (Loadable::Ready(results), Err(_)) if further => {
                        results.more = More::Available;
                    }
                    (_, result) => {
                        let found = result.and_then(|answers| Results::new(answers, sort));
                        this.results = Loadable::from_result(found);
                        this.entrance.restart();
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn press(
        &mut self,
        press: CardPress,
        project: &Arc<Project>,
        origin: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match press {
            CardPress::Primary(Primary::Download)
                if let Some(target) = self
                    .target_modpack(cx)
                    .filter(|target| self.filters.suit(target)) =>
            {
                let location = self.install_to.read(cx).selected(cx);
                let request = InstallRequest::into_target(project, &target, location);
                InFlight::start(ModOp::Install(request), cx);
            }
            CardPress::Primary(Primary::Download | Primary::Installed) | CardPress::Open => {
                if project.distributable {
                    self.open_details(project.clone(), Some(origin), None, window, cx);
                }
            }
            CardPress::Primary(Primary::Update) | CardPress::Delete | CardPress::Select => {}
        }
    }

    /// Retires the download button of what `done` installed. Another target
    /// or location still offers it.
    fn retire(&mut self, done: &InstallRequest) {
        if self.filters.target == done.modpack
            && let Loadable::Ready(results) = &mut self.results
        {
            let place = (done.id.clone(), done.content_location.clone());
            results.installed.insert(place);
        }
    }

    fn card_status(&self, item: &Project, results: &Results, cx: &App) -> CardStatus {
        let location = self.install_to.read(cx).selected(cx);
        CardStatus {
            installed: self
                .target_modpack(cx)
                .is_some_and(|target| item.installed_in(&target.mods).is_some()),
            finished: results.installed.contains(&(item.id.clone(), location)),
            running: self
                .installs
                .read(cx)
                .running(&item.id, self.filters.target.as_deref(), cx),
        }
    }

    /// Opens `item`'s install page. With the `origin` of the card pressed,
    /// the page's details grow out of the card, as the desktop app's
    /// `expanded` page does, rather than the page entering from below.
    pub fn open_details(
        &mut self,
        item: Arc<Project>,
        origin: Option<Bounds<Pixels>>,
        file_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.filters.target.clone();
        let location = self.install_to.read(cx).selected(cx);
        let view =
            cx.new(|cx| ModInstallView::new(item, target, location, origin, file_id, window, cx));
        let subscription = cx.subscribe_in(&view, window, Self::on_install_event);
        self.details.open((view, subscription), origin.is_some());
        cx.notify();
    }

    fn on_install_event(
        &mut self,
        _: &Entity<ModInstallView>,
        event: &InstallViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InstallViewEvent::Close => {
                self.details.close();
            }
            InstallViewEvent::Open(item, origin) => {
                self.open_details(item.clone(), Some(*origin), None, window, cx)
            }
        }
        cx.notify();
    }

    /// Opens the install page of the mod a link names, as the desktop app's
    /// deep links do: entering as a page switch does, with no card to grow
    /// out of. A link to a file installs that file.
    pub fn open_link(&mut self, link: ModLink, window: &mut Window, cx: &mut Context<Self>) {
        let (source, id) = (link.source.clone(), link.id.clone());
        let task =
            Backend::global(cx).run(
                cx,
                move |_| async move { source.provider()?.project(&id).await },
            );
        cx.spawn_in(window, async move |this, cx| {
            let found = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(error) = &found {
                    log::warn!("No mod {} at {:?}: {error:#}", link.id, link.source);
                }
                this.show_linked(found, link.file_id, window, cx);
            });
        })
        .detach();
    }

    /// Opens the install page of what a link turned out to name.
    fn show_linked(
        &mut self,
        found: anyhow::Result<Project>,
        file_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match found {
            Ok(item) if item.mod_type != ModType::Unknown => {
                log::info!("Opening the install page of {}", item.name);
                self.open_details(item.into(), None, file_id, window, cx);
            }
            Ok(_) => snackbar::show(cx, SnackbarKind::Error, t("unsupportedDownload")),
            Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
        }
    }

    /// The open install page's mod, which the title bar names as the desktop
    /// app does.
    pub fn title(&self, cx: &App) -> Option<SharedString> {
        self.details()
            .map(|view| view.read(cx).item().name.clone().into())
    }

    /// Closes the install page on top, which may first shrink back into
    /// its card; false when none is open.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.details() else {
            return false;
        };
        view.clone().update(cx, |view, cx| view.close(cx));
        true
    }

    /// The install page on top, if one is open.
    fn details(&self) -> Option<&Entity<ModInstallView>> {
        self.details.top().map(|(view, _)| view)
    }

    pub fn set_filters_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if open != self.filters_open {
            self.sidebar = Some(None);
            self.sidebar_epoch += 1;
        }
        self.filters_open = open;
        self.save(cx);
        cx.notify();
    }

    fn set_page(&mut self, page: usize, cx: &mut Context<Self>) {
        self.page = page;
        self.entrance.restart();
        self.results_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn render_search_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                        .rounded_full()
                        .bg(theme::palette().surface)
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM),
                ),
            )
            .child(
                widgets::search_button("search", t("search"), cx)
                    .on_click(cx.listener(|this, _, _, cx| this.search(false, cx))),
            )
    }

    fn render_filters(&self, chips: usize, cx: &mut Context<Self>) -> gpui::Div {
        let header = h_flex()
            .flex_none()
            .justify_between()
            .items_center()
            .px_6()
            .pt_5()
            .pb_3()
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(
                        Icon::new(MdIcon::FilterAlt)
                            .flex_none()
                            .size(rems(1.125))
                            .text_color(theme::palette().text_badge),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(rems(17. / theme::FONT_SIZE))
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .child(t("filter")),
                    )
                    .when(chips > 0, |this| this.child(count_badge(chips))),
            )
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .when(chips > 0, |this| {
                        this.child(
                            div()
                                .id("clear-all")
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::palette().text_muted)
                                .cursor_pointer()
                                .hover(|this| this.text_color(theme::palette().text_danger))
                                .child(t("clearAll"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.change(window, cx, Filters::clear_all)
                                })),
                        )
                    })
                    .child(
                        div()
                            .id("collapse-filters")
                            .tooltip(|window, cx| {
                                Tooltip::new(t("collapseFilters")).build(window, cx)
                            })
                            .text_color(theme::palette().text_muted)
                            .cursor_pointer()
                            .hover(|this| this.text_color(theme::palette().text_bright))
                            .child(Icon::new(MdIcon::ChevronLeft).size_5())
                            .on_click(
                                cx.listener(|this, _, _, cx| this.set_filters_open(false, cx)),
                            ),
                    ),
            );

        widgets::panel()
            .w(FILTERS_WIDTH)
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("filters-scroll")
                            .size_full()
                            .track_scroll(&self.filters_scroll)
                            .overflow_y_scroll()
                            .px_6()
                            .pb_6()
                            .child(self.render_sources(cx))
                            .child(self.render_content_types(cx))
                            .child(self.render_target(cx))
                            .children(self.render_install_to(cx))
                            .child(self.render_version())
                            .children(self.render_loaders(cx))
                            .children(self.render_facets(cx))
                            .child(self.render_open_source(cx)),
                    )
                    .vertical_scrollbar(&self.filters_scroll),
            )
    }

    fn render_sources(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let categories = self.categories();
        let filters = &self.filters;
        let lock = filters.lock(categories);
        let active = filters.active_providers(categories);
        v_flex()
            .mb_6()
            .child(controls::filter_label(t("source")))
            .child(
                h_flex()
                    .gap_2()
                    .children(Provider::available().iter().map(|&provider| {
                        let disabled = filters.source_disabled(provider, categories);
                        let dot = match provider {
                            Provider::CurseForge => theme::CURSEFORGE_DOT,
                            Provider::Modrinth => theme::MODRINTH_DOT,
                        };
                        controls::source_toggle(
                            SharedString::from(format!("source-{}", provider.label())),
                            provider.label(),
                            dot,
                            active.contains(&provider),
                            disabled,
                        )
                        .when(!disabled, |this| {
                            this.on_click(cx.listener(move |this, _, window, cx| {
                                this.change(window, cx, |filters| filters.toggle_source(provider))
                            }))
                        })
                    })),
            )
            .when_some(lock, |this, lock| {
                this.child(div().mt_2p5().child(widgets::warning_note(t_with(
                    "sourceLockHint",
                    &[("source", lock.label())],
                ))))
            })
    }

    fn render_content_types(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filters = &self.filters;
        v_flex()
            .mb_6()
            .child(controls::filter_label(t("contentType")))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1p5()
                    .children(ContentType::ALL.map(|content| {
                        controls::option_chip(
                            SharedString::from(format!("content-{content:?}")),
                            t(content.label_key()),
                            Some(content.icon()),
                            filters.content == content,
                            false,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| this.select_content(content, window, cx),
                        ))
                    })),
            )
    }

    fn render_target(&self, cx: &App) -> impl IntoElement + use<> {
        let filters = &self.filters;
        let no_modpacks = self.packs.read(cx).listed().next().is_none();
        let target_hint = if filters.target.is_some() {
            t("installIntoHint")
        } else {
            t("noTargetModpackHint")
        };
        let target_color = if filters.target.is_some() {
            theme::palette().primary
        } else {
            theme::palette().control
        };
        v_flex()
            .mb_6()
            .child(controls::filter_label(t("installInto")))
            .child(picker(Select::new(&self.target_picker).disabled(no_modpacks)).bg(target_color))
            .child(
                div()
                    .mt_1p5()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::palette().text_subtle)
                    .text_center()
                    .child(target_hint),
            )
    }

    /// Which location a quick-installed pack goes to, when there is a choice.
    fn render_install_to(&self, cx: &gpui::App) -> Option<impl IntoElement> {
        let select = self.install_to.read(cx).select()?;
        Some(
            v_flex()
                .mb_6()
                .child(controls::filter_label(t("installedContentInstallTo")))
                .child(picker(select).bg(theme::palette().control)),
        )
    }

    fn render_version(&self) -> impl IntoElement {
        v_flex()
            .mb_6()
            .child(controls::filter_label(t("minecraftVersion")))
            .child(picker(Select::new(&self.version_picker)).bg(theme::palette().control))
    }

    /// Only mods have a loader, so the section is absent for packs.
    fn render_loaders(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let categories = self.categories();
        let filters = &self.filters;
        filters.content.has_loader().then(|| {
            let providers = filters.active_providers(categories);
            v_flex()
                .mb_6()
                .child(controls::filter_label(t("loader")))
                .child(h_flex().flex_wrap().gap_1p5().children(
                    loader_options(&providers).into_iter().map(|loader| {
                        let picked = filters.loader == Some(loader);
                        controls::option_chip(
                            SharedString::from(format!("loader-{loader:?}")),
                            loader.to_string(),
                            None,
                            picked,
                            false,
                        )
                        .px_3p5()
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.pick_loader((!picked).then_some(loader), window, cx)
                            },
                        ))
                    }),
                ))
        })
    }

    fn render_facets(&self, cx: &mut Context<Self>) -> Vec<impl IntoElement> {
        let categories = self.categories();
        let lock = self.filters.lock(categories);
        self.facets
            .iter()
            .enumerate()
            .map(|(index, section)| {
                let folded = self.folded.contains(&section.header);
                let header = section.header.clone();
                let options: Vec<AnyElement> = section
                    .options
                    .iter()
                    .filter_map(|&option| Some((option, categories.get(option)?)))
                    .map(|(option, category)| {
                        self.render_category(option, category, section.pills, lock, cx)
                    })
                    .collect();
                v_flex()
                    .border_t_1()
                    .border_color(theme::palette().rule)
                    .pt_4()
                    .mb_3p5()
                    .child(
                        h_flex()
                            .id(("section", index))
                            .w_full()
                            .pb_3()
                            .justify_between()
                            .items_center()
                            .cursor_pointer()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(rems(15. / theme::FONT_SIZE))
                                    .font_weight(FontWeight::EXTRA_BOLD)
                                    .child(section.title()),
                            )
                            .child(
                                widgets::fold_arrow(folded)
                                    .size(rems(1.0625))
                                    .text_color(theme::palette().text_muted),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                match this.folded.iter().position(|h| h == &header) {
                                    Some(index) => {
                                        this.folded.remove(index);
                                    }
                                    None => this.folded.push(header.clone()),
                                }
                                cx.notify();
                            })),
                    )
                    .when(!folded, |this| {
                        if section.pills {
                            this.child(h_flex().flex_wrap().gap_1p5().children(options))
                        } else {
                            this.child(v_flex().gap(px(1.)).children(options))
                        }
                    })
            })
            .collect()
    }

    fn render_open_source(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open_source = self.filters.open_source;
        v_flex()
            .border_t_1()
            .border_color(theme::palette().rule)
            .pt_4()
            .child(
                h_flex()
                    .id("open-source")
                    .w_full()
                    .gap_2()
                    .justify_between()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::palette().text_soft)
                            .child(t("openSourceOnly")),
                    )
                    .child(controls::filter_switch(open_source))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let categories = this.categories().to_vec();
                        this.change(window, cx, |filters| {
                            filters.toggle_open_source(&categories)
                        })
                    })),
            )
    }

    /// Category `index` of the loaded ones; `lock` is the filters' lock.
    fn render_category(
        &self,
        index: usize,
        category: &MergedCategory,
        pill: bool,
        lock: Option<Provider>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picked = self.filters.selected.contains(&category.key);
        let disabled = self.filters.category_disabled(category, lock);
        let key = category.key.clone();
        let toggle = cx.listener(move |this, _, window, cx| {
            this.change(window, cx, |filters| filters.toggle_category(&key))
        });
        let id = ("category", index);
        if pill {
            return controls::option_chip(
                id,
                category.name.clone(),
                None,
                picked && !disabled,
                disabled,
            )
            .px_3p5()
            .when(!disabled, |this| this.on_click(toggle))
            .into_any_element();
        }
        let label_color = if disabled {
            theme::palette().text_disabled
        } else if picked {
            theme::palette().text
        } else {
            theme::palette().text_soft
        };
        h_flex()
            .id(id)
            .w_full()
            .px_2()
            .py_1p5()
            .gap_2p5()
            .items_center()
            .rounded_xl()
            .when(disabled, |this| this.opacity(0.55))
            .when(!disabled, |this| {
                this.cursor_pointer()
                    .hover(|this| this.bg(theme::palette().option_hover))
                    .on_click(toggle)
            })
            .child(controls::filter_checkbox(picked, disabled))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(rems(13.5 / theme::FONT_SIZE))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(label_color)
                    .child(category.name.clone()),
            )
            .when_some(category.only_on(), |this, provider| {
                let label = if provider == Provider::CurseForge {
                    "CF"
                } else {
                    "MR"
                };
                this.child(
                    mod_ui::source_pill(label, &provider.into())
                        .text_size(px(9.5))
                        .px_1p5()
                        .rounded_md(),
                )
            })
            .into_any_element()
    }

    fn render_results(&self, chips: &[Chip], cx: &mut Context<Self>) -> gpui::Div {
        let content_label = t(self.filters.content.label_key()).to_lowercase();
        let count = match &self.results {
            Loadable::Ready(results) => results.shown.len(),
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => 0,
        };
        let header = h_flex()
            .flex_none()
            .flex_wrap()
            .mb_3()
            .gap_3()
            .items_center()
            .when(!self.filters_open, |this| {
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
                        .rounded_full()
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
                                    .child(count_badge(chips.len())),
                            )
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.set_filters_open(true, cx))),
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
                            .rounded_full()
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
                        .rounded_full()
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
                            this.change(window, cx, move |filters| filters.remove_chip(&removed))
                        }))
                }),
            )
        });

        let missing = match &self.results {
            Loadable::Ready(results) => &results.missing[..],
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

        let any_source = !self.filters.active_providers(self.categories()).is_empty();
        let body = if !any_source {
            empty_state(
                MdIcon::FilterAlt,
                t("noActiveSourceTitle"),
                t("noActiveSourceHint"),
                !chips.is_empty(),
                cx,
            )
        } else {
            match &self.results {
                Loadable::Idle | Loadable::Loading => h_flex()
                    .py_16()
                    .justify_center()
                    .child(widgets::circular_progress("progress"))
                    .into_any_element(),
                Loadable::Failed(error) => div()
                    .p_4()
                    .rounded(theme::radius_card())
                    .bg(theme::palette().destructive_hover)
                    .text_color(theme::palette().on_accent)
                    .font_weight(FontWeight::BOLD)
                    .child(error.clone())
                    .into_any_element(),
                Loadable::Ready(results) if results.shown.is_empty() => empty_state(
                    MdIcon::Search,
                    t("noResultsTitle"),
                    t("noResultsHint"),
                    !chips.is_empty(),
                    cx,
                ),
                Loadable::Ready(results) => self.render_grid(results, cx),
            }
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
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
                            .track_scroll(&self.results_scroll)
                            .overflow_y_scroll()
                            .p(RESULTS_PADDING)
                            .child(body),
                    )
                    .vertical_scrollbar(&self.results_scroll)
                    .child(self.results_width.element(cx.entity_id(), result_columns)),
            )
    }

    fn render_grid(&self, results: &Results, cx: &mut Context<Self>) -> AnyElement {
        let pages = page_count(results.shown.len());
        let page = self.page.min(pages - 1);
        let on_press: OnCardPress<Self> = Rc::new(|this, press, card, origin, window, cx| {
            this.press(press, &card.project, origin, window, cx)
        });
        let columns = result_columns(self.results_width.width());
        let shown: Vec<(&ModCard, CardStatus)> = results
            .shown
            .iter()
            .skip(page * PAGE_SIZE)
            .take(PAGE_SIZE)
            .map(|card| (card, self.card_status(&card.project, results, cx)))
            .collect();
        let further = page + 1 >= pages && results.more != More::Exhausted;
        let row_keys: Vec<u64> = shown
            .chunks(columns)
            .enumerate()
            .map(|(row, cards)| {
                let last = (row + 1) * columns >= shown.len();
                let keys = cards.iter().map(|(card, status)| card_key(card, *status));
                self.row_heights.key(
                    columns,
                    keys,
                    u64::from(last && further) | self.sidebar_epoch << 1,
                )
            })
            .collect();
        let mut cells: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .map(|(index, (card, status))| {
                let slot = CardSlot {
                    heights: &self.row_heights,
                    row: row_keys[index / columns],
                    first: index % columns == 0,
                };
                motion::card_at(
                    mod_card(
                        page * PAGE_SIZE + index,
                        card,
                        *status,
                        Some(slot),
                        on_press.clone(),
                        cx,
                    ),
                    self.card_frame,
                )
                .into_any_element()
            })
            .collect();
        if further {
            let loading = results.more == More::Loading;
            cells.push(
                div()
                    .id("search-further")
                    .tooltip(|window, cx| Tooltip::new(t("searchFurther")).build(window, cx))
                    .min_h_32()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!loading, |this| {
                        this.cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.search(true, cx)))
                    })
                    .child({
                        let arrow = div()
                            .relative()
                            .size_10()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(theme::palette().positive)
                            .text_color(theme::palette().on_accent)
                            .child(Icon::new(MdIcon::ArrowForward).size_5());
                        // The desktop app's arrow slides away right while
                        // more results load, rather than turning into a
                        // spinner.
                        if loading {
                            arrow
                                .with_animation(
                                    "search-further-slide",
                                    Animation::new(motion::FURTHER_SLIDE),
                                    |this, progress| {
                                        let eased = motion::EASE_IN.ease(progress);
                                        this.left(motion::FURTHER_SLIDE_BY * eased)
                                            .opacity(1. - eased)
                                    },
                                )
                                .into_any_element()
                        } else {
                            arrow.into_any_element()
                        }
                    })
                    .into_any_element(),
            );
        }
        v_flex()
            .child(
                div()
                    .grid()
                    .grid_cols(result_columns(self.results_width.width()) as u16)
                    .gap_3()
                    .children(cells),
            )
            .when(pages > 1, |this| {
                this.child(
                    h_flex()
                        .mt_5()
                        .flex_wrap()
                        .gap_2()
                        .justify_center()
                        .items_center()
                        .child(
                            controls::page_icon_button("first-page", MdIcon::FirstPage, cx)
                                .tooltip(t("firstPage"))
                                .disabled(page == 0)
                                .on_click(cx.listener(|this, _, _, cx| this.set_page(0, cx))),
                        )
                        .child(
                            controls::page_button("previous-page", t("previous"), page == 0).when(
                                page > 0,
                                |this| {
                                    this.on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_page(page.saturating_sub(1), cx)
                                    }))
                                },
                            ),
                        )
                        .child(
                            div()
                                .px_2()
                                .text_size(px(13.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::palette().text_muted)
                                .child(t_with(
                                    "pageOf",
                                    &[
                                        ("current", &(page + 1).to_string()),
                                        ("total", &pages.to_string()),
                                    ],
                                )),
                        )
                        .child(
                            controls::page_button("next-page", t("next"), page + 1 >= pages).when(
                                page + 1 < pages,
                                |this| {
                                    this.on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_page(page + 1, cx)
                                    }))
                                },
                            ),
                        )
                        .child(
                            controls::page_icon_button("last-page", MdIcon::LastPage, cx)
                                .tooltip(t("lastPage"))
                                .disabled(page + 1 >= pages)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.set_page(pages - 1, cx)),
                                ),
                        ),
                )
            })
            .into_any_element()
    }
}

/// The install pages opened over the results, the newest on top.
///
/// One opened without a card to grow out of enters as a page switch does;
/// `entrances` counts those. Closing one changes nothing beneath it: the
/// results, or the install page it was opened from, come back as they were,
/// scrolled where they were and without an entrance.
struct InstallPages<V> {
    pages: Vec<V>,
    entrances: usize,
}

impl<V> InstallPages<V> {
    fn new() -> Self {
        Self {
            pages: Vec::new(),
            entrances: 0,
        }
    }

    fn open(&mut self, page: V, from_card: bool) {
        if !from_card {
            self.entrances += 1;
        }
        self.pages.push(page);
    }

    fn close(&mut self) -> Option<V> {
        self.pages.pop()
    }

    fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    fn top(&self) -> Option<&V> {
        self.pages.last()
    }

    /// The install page the top one was opened from.
    fn under(&self) -> Option<&V> {
        let below = self.pages.len().checked_sub(2)?;
        self.pages.get(below)
    }
}

/// `w-79`: the filters panel, and its sidebar when open.
const FILTERS_WIDTH: Rems = rems(19.75);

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

/// Runs the requests side by side and answers in their order.
async fn search_all(requests: Vec<(Provider, SearchQuery)>) -> Vec<Answer> {
    futures::future::join_all(requests.into_iter().map(async |(provider, query)| {
        let answer = provider
            .search(query)
            .await
            .inspect_err(|error| log::warn!("{} search failed: {error:#}", provider.label()));
        (provider, answer)
    }))
    .await
}

/// Reads the desktop app's `searchFilters` setting and source toggles.
/// Anything missing or malformed keeps its default.
pub fn restore_filters(saved: Option<&Value>, curseforge: bool, modrinth: bool) -> (Filters, bool) {
    let mut filters = Filters {
        curseforge: curseforge && Provider::CurseForge.is_available(),
        modrinth,
        ..Filters::default()
    };
    let Some(saved) = saved else {
        return (filters, true);
    };
    let text = |key: &str| saved.get(key).and_then(Value::as_str);
    filters.content = match text("contentType") {
        Some("ResourcePack") => ContentType::ResourcePacks,
        Some("ShaderPack" | "Shader") => ContentType::Shaders,
        _ => ContentType::Mods,
    };
    if let Some(sort) = SortBy::ALL
        .into_iter()
        .find(|sort| Some(sort.value()) == text("sortBy"))
    {
        filters.sort = sort;
    }
    filters.version = text("version")
        .filter(|version| !version.is_empty() && *version != "any")
        .map(str::to_string);
    filters.loader = text("loader")
        .map(|loader| ModLoader::from(loader.to_string()))
        .filter(|loader| *loader != ModLoader::Unknown);
    filters.selected = saved
        .get("selected")
        .and_then(Value::as_array)
        .map(|keys| {
            keys.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    filters.open_source = saved
        .get("openSource")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    filters.target = text("targetModpack")
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    let collapsed = saved
        .get("filtersCollapsed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    (filters, !collapsed)
}

/// The `searchFilters` setting the desktop app reads back.
pub fn save_filters(filters: &Filters, filters_open: bool) -> Value {
    let content = match filters.content {
        ContentType::Mods => "Mod",
        ContentType::ResourcePacks => "ResourcePack",
        ContentType::Shaders => "ShaderPack",
    };
    json!({
        "contentType": content,
        "sortBy": filters.sort.value(),
        "version": filters.version.as_deref().unwrap_or("any"),
        "loader": filters.loader.map(|loader| loader.to_string()).unwrap_or_default(),
        "selected": filters.selected,
        "openSource": filters.open_source,
        "targetModpack": filters.target.as_deref().unwrap_or(""),
        "filtersCollapsed": !filters_open,
    })
}

fn placeholder(content: ContentType) -> SharedString {
    let label = t(content.label_key()).to_lowercase();
    t_with("searchPlaceholder", &[("type", &label)])
}

fn no_target() -> Choice<Option<String>> {
    Choice::translated("noTargetModpack", None)
}

fn any_version() -> Choice<Option<String>> {
    Choice::translated("anyVersion", None)
}

/// A sidebar select: an `h-11` pill.
fn picker<E: gpui::Styled>(select: E) -> E {
    select
        .h(rems(2.75))
        .px_2()
        .rounded_full()
        .text_sm()
        .font_weight(FontWeight::BOLD)
}

fn count_badge(count: usize) -> impl IntoElement {
    div()
        .min_w(rems(1.375))
        .h(rems(1.375))
        .px(rems(0.4375))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(theme::palette().primary)
        .text_color(theme::palette().on_accent)
        .text_xs()
        .font_weight(FontWeight::EXTRA_BOLD)
        .child(count.to_string())
}

fn empty_state(
    icon: MdIcon,
    title: SharedString,
    hint: SharedString,
    can_clear: bool,
    cx: &mut Context<SearchPage>,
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
                .on_click(
                    cx.listener(|this, _, window, cx| this.change(window, cx, Filters::clear_all)),
                ),
            )
        })
        .into_any_element()
}

impl Render for SearchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.row_heights.next_frame(window.viewport_size().width);
        self.card_frame = match self.details() {
            Some(_) => None,
            None => self.entrance.frame(window),
        };
        self.sidebar_frame = match &mut self.sidebar {
            Some(start) => {
                let elapsed = start.get_or_insert_with(Instant::now).elapsed();
                let frame = motion::sidebar(elapsed, self.filters_open);
                match frame {
                    Some(_) => window.request_animation_frame(),
                    None => {
                        self.sidebar = None;
                        self.sidebar_epoch += 1;
                    }
                }
                frame
            }
            None => None,
        };
        let content = self.render_content(cx);
        if self.details.entrances == 0 {
            return content;
        }
        // An install page opened without a card enters with
        // ModInstallPage's `initial {y: 24, opacity: 0}`.
        motion::entering(
            div().size_full().relative().child(content),
            ("search-entrance", self.details.entrances),
            false,
        )
        .into_any_element()
    }
}

impl SearchPage {
    fn render_content(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(view) = self.details().cloned() else {
            return self.render_results_page(cx);
        };
        if !view.read(cx).closing() {
            return div().size_full().child(view).into_any_element();
        }
        // Shrinking back into its card, over what it returns to: the
        // results, or the install page it was opened from, as they were.
        let under = match self.details.under() {
            Some((under, _)) => div().size_full().child(under.clone()).into_any_element(),
            None => self.render_results_page(cx),
        };
        div()
            .size_full()
            .relative()
            .child(under)
            .child(div().absolute().top_0().left_0().size_full().child(view))
            .into_any_element()
    }

    fn render_results_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let chips = self.filters.chips(self.categories());
        // The `aside` grows or shrinks around the panel, which keeps its full
        // width and is clipped; the gap beside it follows the state at once.
        let sidebar = match self.sidebar_frame {
            Some((width, opacity)) => Some(
                div()
                    .flex_none()
                    .h_full()
                    .overflow_hidden()
                    .w(FILTERS_WIDTH.to_pixels(theme::rem()) * width)
                    .when(opacity > 0., |this| {
                        this.child(self.render_filters(chips.len(), cx).opacity(opacity))
                    })
                    .into_any_element(),
            ),
            None if self.filters_open => {
                Some(self.render_filters(chips.len(), cx).into_any_element())
            }
            None => None,
        };
        v_flex()
            .size_full()
            .min_h_0()
            .child(self.render_search_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .px_6()
                    .pb_6()
                    .when(self.filters_open, |this| this.gap_4())
                    .children(sidebar)
                    .child(self.render_results(&chips, cx).h_full()),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installs::Running;
    use crate::{
        pages::search::logic::tests::{modpack, result},
        test_app,
    };
    use quadrant_core::{
        content::{ContentLocation, ContentLocationKind},
        models::ModSource,
    };

    fn found(lists: Vec<Vec<Project>>) -> Results {
        let answers = lists
            .into_iter()
            .map(|list| (Provider::Modrinth, Ok(list)))
            .collect();
        Results::new(answers, SortBy::Downloads).unwrap()
    }

    #[test]
    fn a_provider_that_fails_is_missing_until_it_answers() {
        let failed = || Err(anyhow::anyhow!("offline"));
        let refused = Err(anyhow::anyhow!("refused"));
        let mods = |name: &str| Ok(vec![result(name, ModSource::Modrinth, 1, "")]);
        let (curseforge, modrinth) = (Provider::CurseForge, Provider::Modrinth);
        let sort = SortBy::Relevance;
        let all_failed = Results::new(vec![(curseforge, refused), (modrinth, failed())], sort);
        assert_eq!(all_failed.err().unwrap().to_string(), "refused");
        assert!(Results::new(Vec::new(), sort).is_ok(), "nobody was asked");

        let answers = vec![(curseforge, failed()), (modrinth, mods("Sodium"))];
        let mut results = Results::new(answers, sort).unwrap();
        assert_eq!(
            (results.found(), &results.missing[..]),
            (1, &[curseforge][..])
        );

        results.extend(
            vec![(curseforge, failed()), (modrinth, Ok(Vec::new()))],
            sort,
        );
        assert_eq!(results.missing, [curseforge]);
        assert_eq!(results.more, More::Available, "to ask CurseForge again");

        results.extend(vec![(curseforge, mods("Iris")), (modrinth, failed())], sort);
        assert_eq!(
            (results.found(), &results.missing[..]),
            (2, &[modrinth][..])
        );

        let nothing = || vec![(curseforge, Ok(Vec::new())), (modrinth, Ok(Vec::new()))];
        results.extend(nothing(), sort);
        assert_eq!((results.missing.len(), results.more), (0, More::Exhausted));
    }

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
            page.update(&mut cx, |page, cx| {
                let results = Results::new(answers, SortBy::Relevance).unwrap();
                page.results = Loadable::Ready(results);
                cx.notify();
            });
            cx.run_until_parked();
            cx.debug_bounds("missing-sources").is_some()
        };
        assert!(shows_note(true));
        assert!(!shows_note(false));
    }

    #[test]
    fn results_show_their_lists_in_order_and_again_after_more() {
        let lists = vec![
            vec![result("Sodium", ModSource::Modrinth, 10, "2026-01-01")],
            vec![result("Iris", ModSource::Modrinth, 30, "2026-01-01")],
        ];
        let mut results = found(lists);
        let names = |results: &Results| -> Vec<String> {
            results
                .shown
                .iter()
                .map(|card| card.project.name.clone())
                .collect()
        };
        assert_eq!(names(&results), ["Iris", "Sodium"]);

        results.lists[0].push(result("Lithium", ModSource::Modrinth, 20, "2026-01-01"));
        results.order(SortBy::Downloads);
        assert_eq!(names(&results), ["Iris", "Lithium", "Sodium"]);
    }

    #[gpui::test]
    fn a_link_to_a_mod_that_is_not_there_says_so(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = crate::test_app::open(dir.path(), cx, SearchPage::new);
        page.update_in(&mut cx, |page, window, cx| {
            let link = ModLink {
                source: ModSource::Modrinth,
                // No mod can have this id, so nobody is asked.
                id: "..".into(),
                file_id: None,
            };
            page.open_link(link, window, cx);
        });
        crate::test_app::wait_for(&mut cx, "the link's error", |cx| {
            cx.update(|_, cx| snackbar::text(cx)) == Some(t("errorNotFound"))
        });
    }

    #[gpui::test]
    fn a_link_does_not_offer_what_its_author_bars_other_apps_from(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        for distributable in [true, false] {
            let linked = Project {
                distributable,
                ..result("Iris", ModSource::Online, 10, "2026-01-01")
            };
            let view = page.update_in(&mut cx, |page, window, cx| {
                page.show_linked(Ok(linked), None, window, cx);
                page.details().expect("the install page opens").clone()
            });
            test_app::wait_for(&mut cx, "the install page's pickers", |cx| {
                view.read_with(cx, |view, _| view.offers())
            });
            assert_eq!(
                view.read_with(&cx, |view, cx| view.ready(cx)),
                distributable
            );
        }
    }

    #[gpui::test]
    fn a_result_that_does_not_suit_the_target_opens_its_install_page(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, sodium) = with_sodium(dir.path(), cx);
        page.update_in(&mut cx, |page, window, cx| {
            page.filters.loader = Some(ModLoader::Forge);
            let download = CardPress::Primary(Primary::Download);
            page.press(download, &sodium, Bounds::default(), window, cx);
            assert!(!card_downloads(page, cx));
            assert!(page.details().is_some());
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
        let search = |page: &mut SearchPage, target: &str| {
            page.filters.target = Some(target.into());
            let lists = vec![vec![shader.clone()]];
            page.results = Loadable::Ready(found(lists));
        };
        let offered = |page: &SearchPage, cx: &App| {
            let Loadable::Ready(results) = &page.results else {
                unreachable!()
            };
            !page
                .card_status(&results.shown[0].project, results, cx)
                .finished
        };
        page.update_in(&mut cx, |page, window, cx| {
            search(page, "Alpha");
            assert!(offered(page, cx));
            page.retire(&request("Alpha", None));
            assert!(!offered(page, cx));

            let mut pick = |page: &SearchPage, location: Option<&str>, cx: &mut Context<_>| {
                let locations = ["minecraft", "prism:survival"].map(|id| ContentLocation {
                    id: id.into(),
                    kind: ContentLocationKind::Minecraft,
                    name: id.into(),
                    path: String::new(),
                    sections: Vec::new(),
                });
                let location = location.map(str::to_string);
                page.install_to.update(cx, |picker, cx| {
                    picker.set_locations(
                        locations.into(),
                        Some("Automatic".into()),
                        location,
                        window,
                        cx,
                    )
                });
            };
            pick(page, Some("prism:survival"), cx);
            assert!(offered(page, cx));
            page.retire(&request("Alpha", Some("prism:survival")));
            assert!(!offered(page, cx));
            pick(page, None, cx);
            assert!(!offered(page, cx));

            search(page, "Beta");
            assert!(offered(page, cx));
            // An install into Alpha that ends only now.
            page.retire(&request("Alpha", None));
            assert!(offered(page, cx));
        });
    }

    #[gpui::test]
    fn a_modpack_made_elsewhere_can_be_picked(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, SearchPage::new);
        test_app::wait_for(&mut cx, "the filters", |cx| {
            page.read_with(cx, |page, _| page.booted)
        });
        let pick = |cx: &mut gpui::VisualTestContext| {
            page.update_in(cx, |page, window, cx| {
                page.pick_target(Some("Beta".into()), window, cx);
                page.filters.target.clone()
            })
        };
        assert_eq!(pick(&mut cx), None);
        let host = cx.update(|_, cx| Backend::global(cx).host());
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(host.create_modpack("Beta".into(), "1.20.1".into(), ModLoader::Forge))
            .unwrap();
        test_app::wait_for(&mut cx, "the new modpack", |cx| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(50));
            pick(cx).is_some()
        });
    }

    #[gpui::test]
    fn a_changed_modpack_leaves_what_is_typed_into_a_picker(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        page.update_in(&mut cx, |page, window, cx| {
            page.watch = None;
            page.version_picker.update(cx, |picker, cx| {
                let versions = ["1.21.1", "1.20.1"].map(|v| Choice::new(v, Some(v.to_string())));
                picker.set_items(SearchableVec::new(versions.to_vec()), window, cx);
                picker.focus(window, cx);
            });
        });
        cx.simulate_keystrokes("enter");
        cx.simulate_input("1.20");
        cx.update(|_, cx| {
            LocalPacks::global(cx).update(cx, |packs, cx| {
                let alpha = modpack("Alpha", "1.21.1", ModLoader::Quilt);
                packs.found(Ok(vec![alpha]), cx)
            });
        });
        cx.simulate_keystrokes("down enter");
        let picked = page.read_with(&cx, |page, _| page.filters.version.clone());
        assert_eq!(picked.as_deref(), Some("1.20.1"));
    }

    /// Search with Sodium found for the modpack Alpha.
    fn with_sodium(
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
        test_app::wait_for(&mut cx, "the filters", |cx| {
            page.read_with(cx, |page, _| page.booted)
        });
        page.update(&mut cx, |page, _| {
            let alpha = modpack("Alpha", "1.21.1", ModLoader::Fabric);
            page.filters.select_target(Some(&alpha));
            page.searching = Task::ready(());
            let lists = vec![vec![sodium.clone()]];
            page.results = Loadable::Ready(found(lists));
        });
        (page, cx, sodium.into())
    }

    /// Whether the card of the only result says its mod is downloading.
    fn card_downloads(page: &SearchPage, cx: &App) -> bool {
        let Loadable::Ready(results) = &page.results else {
            unreachable!()
        };
        let status = page.card_status(&results.shown[0].project, results, cx);
        matches!(status.running, Some(Running::Download(_)))
    }

    #[gpui::test]
    fn an_install_page_left_while_it_installs_shows_on_the_card(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, sodium) = with_sodium(dir.path(), cx);
        let view = page.update_in(&mut cx, |page, window, cx| {
            page.press(CardPress::Open, &sodium, Bounds::default(), window, cx);
            page.details().expect("the install page opens").clone()
        });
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
            assert!(page.details().is_none(), "back on the results");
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
        page.update_in(&mut cx, |page, window, cx| {
            let download = CardPress::Primary(Primary::Download);
            page.press(download, &sodium, Bounds::default(), window, cx);
            assert!(card_downloads(page, cx));
            page.press(CardPress::Open, &sodium, Bounds::default(), window, cx);
            let view = page.details().expect("the install page opens").read(cx);
            assert!(view.installing(cx), "a second install can't be started");
        });
    }

    #[test]
    fn coming_back_from_an_install_page_plays_no_entrance() {
        let mut pages = InstallPages::new();
        pages.open("card", true);
        pages.open("dependency", true);
        assert_eq!(pages.under(), Some(&"card"));
        pages.close();
        assert_eq!((pages.top(), pages.under()), (Some(&"card"), None));
        pages.close();
        assert!(pages.is_empty());
        assert_eq!(pages.entrances, 0, "grown out of cards");

        pages.open("deep link", false);
        assert_eq!(pages.entrances, 1, "enters as a page switch does");
        pages.close();
        assert_eq!(pages.entrances, 1, "the results don't enter again");
    }

    #[test]
    fn filters_survive_a_save_and_restore() {
        let mut filters = Filters {
            content: ContentType::Shaders,
            sort: SortBy::Updated,
            version: Some("1.21.1".into()),
            open_source: true,
            target: Some("Alpha".into()),
            ..Filters::default()
        };
        filters.toggle_category("categories:worldgen");
        let saved = save_filters(&filters, false);
        assert_eq!(saved["contentType"], "ShaderPack");
        assert_eq!(saved["loader"], "");
        let (restored, open) = restore_filters(Some(&saved), true, true);
        assert_eq!(restored, filters);
        assert!(!open);
    }

    #[test]
    fn restoring_reads_the_desktop_apps_legacy_values() {
        let saved = json!({ "contentType": "Shader", "version": "any", "loader": "Fabric" });
        let (filters, open) = restore_filters(Some(&saved), true, false);
        assert_eq!(filters.content, ContentType::Shaders);
        assert_eq!(filters.version, None);
        assert_eq!(filters.loader, Some(ModLoader::Fabric));
        assert!(!filters.modrinth);
        assert!(open);
        let (defaults, open) = restore_filters(None, true, true);
        assert_eq!(defaults, Filters::default());
        assert!(open);
    }

    /// Searches the real Modrinth API the way the page does.
    #[test]
    #[ignore = "needs the network"]
    fn searches_modrinth() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let filters = Filters {
            content: ContentType::Shaders,
            ..Filters::default()
        };
        let requests = filters.requests("complementary", &[], &[]);
        let answers = runtime.block_on(search_all(requests));
        let results = Results::new(answers, SortBy::Relevance).unwrap();
        let names: Vec<_> = results
            .shown
            .iter()
            .map(|card| &card.project.name)
            .collect();
        assert!(
            names.iter().any(|name| name.contains("Complementary")),
            "{names:?}"
        );
    }
}
