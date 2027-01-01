//! The Search page: a query, the filters sidebar, and a paged grid of results
//! from every enabled provider. This is what holds its parts together: the
//! sidebar (`filters.rs`), the results (`results.rs`) and the install pages
//! open over both (`install_stack.rs`).

pub mod controls;
mod favorites;
mod filters;
pub(super) mod found;
mod install_stack;
pub mod logic;
mod results;

use gpui::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{
    links::ModLink,
    models::ModType,
    providers::{FileQuery, Project},
};

use self::{
    favorites::{FavoritesView, Left},
    filters::FiltersPanel,
    install_stack::InstallStack,
    logic::ContentType,
    results::{CardOpened, SearchResults},
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    favorites::FavoriteStore,
    i18n::{describe, t},
    local_packs::{LocalPacks, Watch},
    motion::{self, FADE, Ramp},
    pages::{
        mod_install::{OpenInstall, OpenedFrom},
        mod_ui::{ModCard, Offer},
    },
    snackbar::{self, SnackbarKind},
    theme::Tone,
    widgets::{self, Button, Round},
};

pub struct SearchPage {
    filters: Entity<FiltersPanel>,
    results: Entity<SearchResults>,
    favorites: Entity<FavoritesView>,
    shows_favorites: bool,
    install_pages: Entity<InstallStack>,
    /// How much of the results shows, which fade out under an install page.
    uncovered: Ramp,
    /// Held while the page is shown.
    watch: Option<Watch>,
    _subscriptions: Vec<Subscription>,
}

impl SearchPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filters = cx.new(|cx| FiltersPanel::new(window, cx));
        let results = cx.new(|cx| SearchResults::new(filters.clone(), window, cx));
        let favorites = cx.new(|cx| FavoritesView::new(window, cx));
        let subscriptions = vec![
            cx.subscribe_in(
                &results,
                window,
                |this, _, card: &CardOpened, window, cx| {
                    this.open_card(card, window, cx);
                },
            ),
            cx.subscribe_in(
                &favorites,
                window,
                |this, _, card: &CardOpened, window, cx| {
                    this.open_card(card, window, cx);
                },
            ),
            cx.subscribe(&favorites, |this, _, _: &Left, cx| {
                this.show_favorites(false, cx);
            }),
        ];
        Self {
            filters,
            results,
            favorites,
            shows_favorites: false,
            install_pages: cx.new(|_| InstallStack::default()),
            uncovered: Ramp::resting(true),
            watch: Some(LocalPacks::watch(cx)),
            _subscriptions: subscriptions,
        }
    }

    /// Re-reads what may have changed while the page was hidden.
    pub fn revalidate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.watch = Some(LocalPacks::watch(cx));
        FavoriteStore::refresh(cx);
        if !self.filters.read(cx).booted() {
            return;
        }
        // The cards enter again each time the page is shown. Under an install
        // page they wait: coming back from it plays nothing.
        if self.install_pages.read(cx).uncovers(cx) {
            self.results
                .update(cx, |results, _| results.replay_entrance());
        }
        self.results
            .update(cx, |results, cx| results.revalidate(cx));
        self.filters
            .update(cx, |filters, cx| filters.revalidate(window, cx));
    }

    /// Shows the favorites in place of the search and its results, or those
    /// again.
    pub fn show_favorites(&mut self, shown: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.shows_favorites, shown) == shown {
            return;
        }
        match shown {
            true => FavoriteStore::refresh(cx),
            false => self
                .results
                .update(cx, |results, _| results.replay_entrance()),
        }
        cx.notify();
    }

    /// Shows the favorites, to choose some for `modpack`.
    pub fn favorites_into(&mut self, modpack: String, cx: &mut Context<Self>) {
        self.close_install_pages(cx);
        self.show_favorites(true, cx);
        self.favorites
            .update(cx, |favorites, cx| favorites.choose_for(modpack, cx));
    }

    fn open_card(&mut self, opened: &CardOpened, window: &mut Window, cx: &mut Context<Self>) {
        let CardOpened { card, id } = opened;
        self.open_details(card.clone(), OpenedFrom::Card(id.clone()), window, cx);
    }

    /// Shows the results, for content of this kind from now on.
    pub fn select_content(
        &mut self,
        content: ContentType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_install_pages(cx);
        self.show_favorites(false, cx);
        self.filters.update(cx, |filters, cx| {
            filters.select_content(content, window, cx)
        });
    }

    /// Once the page is hidden the folders needn't be watched for it, and an
    /// install page that was closing is gone.
    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        self.watch = None;
        self.install_pages
            .update(cx, |pages, cx| pages.drop_closing(cx));
    }

    /// Shows what `content` there is for the modpack `target`, with no install
    /// page open.
    pub fn search_into(
        &mut self,
        target: String,
        content: ContentType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_install_pages(cx);
        self.show_favorites(false, cx);
        self.filters.update(cx, |filters, cx| {
            filters.search_into(target, content, window, cx)
        });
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
            wanted: match from {
                OpenedFrom::Link { .. } => FileQuery::default(),
                OpenedFrom::Card(_) => filters.filters().wanted_files(),
            },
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

    /// Searches for the mod `name`, to install it into the modpack `pack`.
    #[cfg(feature = "launcher")]
    pub fn find_for(
        &mut self,
        pack: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_install_pages(cx);
        self.show_favorites(false, cx);
        self.filters
            .update(cx, |filters, cx| filters.aim_at(pack, window, cx));
        self.results
            .update(cx, |results, cx| results.look_for(name, window, cx));
    }

    /// [`Self::open_link`] to install the mod into the modpack `pack`.
    #[cfg(feature = "launcher")]
    pub fn open_link_for(
        &mut self,
        pack: String,
        link: ModLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.filters
            .update(cx, |filters, cx| filters.aim_at(pack, window, cx));
        self.open_link(link, window, cx);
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

    /// The open install page's mod or the favorites, which the title bar names.
    pub fn title(&self, cx: &App) -> Option<SharedString> {
        let page = self.install_pages.read(cx).title(cx);
        page.or_else(|| self.shows_favorites.then(|| t("favorites")))
    }

    fn close_install_pages(&mut self, cx: &mut Context<Self>) {
        self.install_pages
            .update(cx, |pages, cx| pages.close_all(cx));
    }

    /// See [`InstallStack::back`]. Under the install pages it leaves the
    /// favorites.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if self.install_pages.update(cx, |pages, cx| pages.back(cx)) {
            return true;
        }
        let shown = self.shows_favorites;
        if shown && !self.favorites.update(cx, |view, cx| view.back(cx)) {
            self.show_favorites(false, cx);
        }
        shown
    }

    #[cfg(feature = "screenshot")]
    pub fn favorites(&self) -> Entity<FavoritesView> {
        self.favorites.clone()
    }

    fn favorites_button(&self, cx: &mut Context<Self>) -> Button {
        let size = Round::Toolbar;
        widgets::round_button("favorites", Tone::Control, MdIcon::Favorite, size, cx)
            .debug_selector(|| "open-favorites".into())
            .accessibility_label(t("favorites"))
            .tooltip(t("favorites"))
            .on_click(cx.listener(|this, _, _, cx| this.show_favorites(true, cx)))
    }

    /// The query over the filters and the results.
    fn render_search(&self, cx: &mut Context<Self>) -> Div {
        let search_bar = self
            .results
            .update(cx, |results, cx| results.search_bar(cx));
        // The sidebar comes first because the results ask it whether it
        // still folds in this frame.
        v_flex()
            .size_full()
            .min_h_0()
            .child(search_bar.child(self.favorites_button(cx)))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .px_6()
                    .pb_6()
                    .child(self.filters.clone())
                    .child(self.results.clone()),
            )
    }
}

impl Render for SearchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.install_pages.clone();
        let beneath = pages.update(cx, |pages, cx| pages.beneath(cx));
        let pages = pages.read(cx);
        let (uncovered, grows) = (pages.uncovers(cx), pages.grows(cx));
        let share = self.uncovered.toward(uncovered, FADE, window, cx);
        let page = (share > 0. || grows).then(|| {
            let page = match self.shows_favorites {
                true => div().size_full().child(self.favorites.clone()),
                false => self.render_search(cx),
            };
            let page = match uncovered {
                true => page,
                false => motion::without_keys(page),
            };
            let page = FADE.at(share).apply(page);
            div().size_full().opacity(beneath).child(page)
        });
        div()
            .size_full()
            .relative()
            .children(page)
            // Keeps the pointer off the results. An empty mask would too, but
            // the card that a page grows out of has to know where it shows.
            .when(!uncovered, |this| {
                this.child(div().absolute().inset_0().occlude())
            })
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

    #[cfg(feature = "launcher")]
    #[gpui::test]
    fn a_mod_is_looked_for_into_a_modpack_whatever_was_picked(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("mc/modpacks/Alpha");
        std::fs::create_dir_all(&pack).unwrap();
        let manifest = r#"{"name":"Alpha","version":"1.20.1","modLoader":"Fabric","mods":[]}"#;
        std::fs::write(pack.join("modConfigV2.json"), manifest).unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, SearchPage::new);
        let aims = |cx: &mut gpui::VisualTestContext| {
            page.read_with(cx, |page, cx| {
                let filters = page.filters.read(cx).filters();
                (
                    filters.content,
                    filters.target.clone(),
                    filters.version.clone(),
                )
            })
        };
        let wanted = (
            logic::ContentType::Mods,
            Some("Alpha".to_string()),
            Some("1.20.1".to_string()),
        );
        let find = |cx: &mut gpui::VisualTestContext| {
            page.update_in(cx, |page, window, cx| {
                page.find_for("Alpha".into(), "Sodium".into(), window, cx);
            });
            test_app::wait_for(cx, "the filters", |cx| {
                let searched = page.read_with(cx, |page, cx| page.results.read(cx).searched());
                searched == "Sodium" && aims(cx) == wanted
            });
        };
        // The first time the page isn't ready yet.
        find(&mut cx);
        page.update_in(&mut cx, |page, window, cx| {
            page.filters.update(cx, |filters, cx| {
                filters.select_content(logic::ContentType::Shaders, window, cx);
                filters.pick_target(None, window, cx);
            });
        });
        assert_eq!(aims(&mut cx).0, logic::ContentType::Shaders);
        find(&mut cx);
    }

    #[gpui::test]
    fn the_filters_fold_away_and_turn_back_anywhere(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        let cx = &mut cx;
        test_app::at_rest(cx);
        let ms = std::time::Duration::from_millis;
        let fold = |open: bool, cx: &mut gpui::VisualTestContext| {
            let filters = page.read_with(cx, |page, _| page.filters.clone());
            filters.update(cx, |filters, cx| filters.set_open(open, cx));
            cx.run_until_parked();
        };
        let width = |cx: &mut gpui::VisualTestContext| {
            let filters = cx.debug_bounds("filters");
            filters.map_or(0., |filters| f32::from(filters.size.width))
        };
        let folds = |cx: &gpui::VisualTestContext| {
            page.read_with(cx, |page, cx| page.filters.read(cx).is_folding())
        };
        let open = width(cx);
        assert!(!folds(cx));

        fold(false, cx);
        assert_eq!(width(cx), open, "it starts from where it was");
        assert!(folds(cx) && test_app::frame(cx, ms(60)));
        let midway = width(cx);
        assert!(midway > open * 0.1 && midway < open * 0.9, "{midway}");
        fold(true, cx);
        assert_eq!(width(cx), midway, "it turns without a jump");
        assert!(test_app::frame(cx, ms(60)));
        assert!(width(cx) > midway && width(cx) < open);
        test_app::at_rest(cx);
        assert_eq!((width(cx), folds(cx)), (open, false));

        fold(false, cx);
        test_app::at_rest(cx);
        assert_eq!((width(cx), folds(cx)), (0., false));
        assert!(!test_app::frame(cx, ms(50)), "nothing asks for frames");

        cx.update(|_, cx| cx.set_reduce_motion(true));
        fold(true, cx);
        assert_eq!((width(cx), folds(cx)), (open, false));
        // The results take their columns from the width they now have.
        test_app::frame(cx, ms(1));
        assert!(!test_app::frame(cx, ms(1)));
    }

    #[gpui::test]
    fn the_mods_for_a_modpack_are_under_no_install_page(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        page.update_in(&mut cx, |page, window, cx| {
            for name in ["Iris", "Lithium"] {
                let mod_ = result(name, ModSource::Online, 10, "2026-01-01");
                let from = OpenedFrom::Card(Default::default());
                page.open_details(ModCard::new(mod_, Offer::Install), from, window, cx);
            }
            page.search_into("Alpha".into(), ContentType::Mods, window, cx);
        });
        assert_eq!(page.read_with(&cx, |page, cx| page.title(cx)), None);
    }

    #[gpui::test]
    fn the_results_fade_away_under_an_install_page(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        let cx = &mut cx;
        test_app::at_rest(cx);
        let open = |cx: &mut gpui::VisualTestContext| {
            page.update_in(cx, |page, window, cx| {
                let mod_ = result("Iris", ModSource::Online, 10, "2026-01-01");
                let from = OpenedFrom::Card(Default::default());
                page.open_details(ModCard::new(mod_, Offer::Install), from, window, cx);
            });
            cx.run_until_parked();
        };
        let title =
            |cx: &mut gpui::VisualTestContext| page.read_with(cx, |page, cx| page.title(cx));

        let filters = cx.debug_bounds("filters").expect("the filters");
        open(cx);
        assert_eq!(cx.debug_bounds("filters"), Some(filters), "they still show");
        assert!(page.update(cx, |page, cx| page.back(cx)));
        test_app::at_rest(cx);
        assert_eq!(
            (cx.debug_bounds("filters"), title(cx)),
            (Some(filters), None)
        );

        open(cx);
        test_app::at_rest(cx);
        assert_eq!(cx.debug_bounds("filters"), None);
        assert_eq!(title(cx), Some("Iris".into()));
    }

    #[gpui::test]
    fn the_results_are_gone_under_an_install_page_that_still_loads(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx, _) = with_sodium(dir.path(), cx);
        test_app::at_rest(&mut cx);
        test_app::stand_in().mock(|when, then| {
            when.path_includes("Slow-id");
            then.status(404).delay(std::time::Duration::from_secs(20));
        });
        page.update_in(&mut cx, |page, window, cx| {
            let slow = result("Slow", ModSource::Modrinth, 10, "2026-01-01");
            let from = OpenedFrom::Card(Default::default());
            page.open_details(ModCard::new(slow, Offer::Install), from, window, cx);
        });
        test_app::at_rest(&mut cx);
        assert!(!test_app::has_answers(&mut cx));
        assert_eq!(cx.debug_bounds("filters"), None);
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
