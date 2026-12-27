//! The Search page: a query, the filters sidebar, and a paged grid of results
//! from every enabled provider. This is what holds its parts together: the
//! sidebar (`filters.rs`), the results (`results.rs`) and the install pages
//! open over both (`install_stack.rs`).

pub mod controls;
mod filters;
mod found;
mod install_stack;
pub mod logic;
mod results;

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{links::ModLink, models::ModType, providers::Project};

use self::{
    filters::FiltersPanel,
    install_stack::InstallStack,
    results::{CardOpened, SearchResults},
};
use crate::{
    backend::Backend,
    i18n::{describe, t},
    local_packs::{LocalPacks, Watch},
    pages::{
        mod_install::{OpenInstall, OpenedFrom},
        mod_ui::{ModCard, Offer},
    },
    snackbar::{self, SnackbarKind},
};

pub struct SearchPage {
    filters: Entity<FiltersPanel>,
    results: Entity<SearchResults>,
    install_pages: Entity<InstallStack>,
    /// Held while the page is shown.
    watch: Option<Watch>,
    _card_opened: Subscription,
}

impl SearchPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filters = cx.new(|cx| FiltersPanel::new(window, cx));
        let results = cx.new(|cx| SearchResults::new(filters.clone(), window, cx));
        let card_opened = cx.subscribe_in(&results, window, |this, _, card, window, cx| {
            let CardOpened { card, bounds } = card;
            this.open_details(card.clone(), OpenedFrom::Card(*bounds), window, cx);
        });
        Self {
            filters,
            results,
            install_pages: cx.new(|_| InstallStack::default()),
            watch: Some(LocalPacks::watch(cx)),
            _card_opened: card_opened,
        }
    }

    /// Re-reads what may have changed while the page was hidden.
    pub fn revalidate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.watch = Some(LocalPacks::watch(cx));
        if !self.filters.read(cx).booted() {
            return;
        }
        // The cards enter again each time the page is shown. Under an install
        // page they wait: coming back from it plays nothing.
        if self.install_pages.read(cx).is_empty() {
            self.results
                .update(cx, |results, _| results.replay_entrance());
        }
        self.results
            .update(cx, |results, cx| results.revalidate(cx));
        self.filters
            .update(cx, |filters, cx| filters.revalidate(window, cx));
    }

    /// Once the page is hidden the folders needn't be watched for it.
    pub fn hidden(&mut self) {
        self.watch = None;
    }

    /// Opens the install page of `card`'s mod, for the picked modpack and
    /// location.
    pub fn open_details(
        &mut self,
        card: ModCard,
        from: OpenedFrom,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let filters = self.filters.read(cx);
        let what = OpenInstall {
            item: card.project,
            twin: card.twin,
            keeps_source: match from {
                // A link names the site as well as the mod.
                OpenedFrom::Link { .. } => true,
                OpenedFrom::Card(_) => filters.keeps_source(),
            },
            target: filters.filters().target.clone(),
            location: filters.install_location(cx),
            from,
        };
        self.install_pages
            .update(cx, |pages, cx| pages.open(what, window, cx));
    }

    /// Opens the install page of the mod a link names. It enters as a page
    /// switch does, with no card to grow out of. A link to a file installs
    /// that file.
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
                let card = ModCard::new(item, Offer::Install);
                self.open_details(card, OpenedFrom::Link { file_id }, window, cx);
            }
            Ok(_) => snackbar::show(cx, SnackbarKind::Error, t("unsupportedDownload")),
            Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
        }
    }

    /// The open install page's mod, which the title bar names.
    pub fn title(&self, cx: &App) -> Option<SharedString> {
        self.install_pages.read(cx).title(cx)
    }

    /// See [`InstallStack::back`].
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        self.install_pages.update(cx, |pages, cx| pages.back(cx))
    }
}

impl Render for SearchPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let uncovered = self.install_pages.read(cx).uncovers(cx);
        let page = uncovered.then(|| {
            let search_bar = self
                .results
                .update(cx, |results, cx| results.search_bar(cx));
            // The gap beside the sidebar follows its state at once, not its
            // fold. The sidebar comes first because the results ask it whether
            // it still folds in this frame.
            v_flex().size_full().min_h_0().child(search_bar).child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .px_6()
                    .pb_6()
                    .when(self.filters.read(cx).is_open(), |this| this.gap_4())
                    .child(self.filters.clone())
                    .child(self.results.clone()),
            )
        });
        div()
            .size_full()
            .relative()
            .children(page)
            .child(self.install_pages.clone())
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::ModSource;

    use super::{
        logic::tests::result,
        results::tests::{details, with_sodium},
        *,
    };
    use crate::test_app;

    #[gpui::test]
    fn a_link_to_a_mod_that_is_not_there_says_so(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, SearchPage::new);
        page.update_in(&mut cx, |page, window, cx| {
            let link = ModLink {
                source: ModSource::Modrinth,
                // No mod can have this id, so nobody is asked.
                id: "..".into(),
                file_id: None,
            };
            page.open_link(link, window, cx);
        });
        test_app::wait_for(&mut cx, "the link's error", |cx| {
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
                details(page, cx).expect("the install page opens")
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
}
