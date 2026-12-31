//! The install pages opened over Search's results.

use gpui::{
    AnyView, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window, div,
};
use quadrant_core::models::ModType;

use crate::pages::mod_install::{InstallViewEvent, ModInstallView, OpenInstall, PackInstallView};

/// The install page of one project.
#[derive(Clone)]
enum Page {
    Mod(Entity<ModInstallView>),
    Modpack(Entity<PackInstallView>),
}

impl Page {
    fn closing(&self, cx: &App) -> bool {
        match self {
            Self::Mod(page) => page.read(cx).closing(),
            Self::Modpack(page) => page.read(cx).closing(),
        }
    }

    fn growing(&self, cx: &App) -> bool {
        match self {
            Self::Mod(page) => page.read(cx).growing(),
            Self::Modpack(page) => page.read(cx).growing(),
        }
    }

    /// How opaque what it lies over is.
    fn beneath(&self, cx: &mut App) -> f32 {
        match self {
            Self::Mod(page) => page.update(cx, |page, cx| page.beneath(cx)),
            Self::Modpack(page) => page.update(cx, |page, cx| page.beneath(cx)),
        }
    }

    fn name(&self, cx: &App) -> SharedString {
        let item = match self {
            Self::Mod(page) => page.read(cx).item(),
            Self::Modpack(page) => page.read(cx).item(),
        };
        item.name.clone().into()
    }

    fn reopen(&self, what: &OpenInstall, cx: &mut App) -> bool {
        match self {
            Self::Mod(page) => page.update(cx, |page, cx| page.reopen(what, cx)),
            Self::Modpack(page) => page.update(cx, |page, cx| page.reopen(what, cx)),
        }
    }

    fn close(&self, cx: &mut App) {
        match self {
            Self::Mod(page) => page.update(cx, |page, cx| page.close(cx)),
            Self::Modpack(page) => page.update(cx, |page, cx| page.close(cx)),
        }
    }

    fn view(&self) -> AnyView {
        match self {
            Self::Mod(page) => page.clone().into(),
            Self::Modpack(page) => page.clone().into(),
        }
    }
}

/// Each page lies over the one it was opened from, and the first over the
/// results. Closing one changes nothing beneath it: what it returns to comes
/// back as it was, scrolled where it was and without an entrance. One that
/// still closes lies over what it returns to and is no longer in the way of
/// anything.
#[derive(Default)]
pub struct InstallStack {
    /// The newest last, those that close after all others.
    pages: Vec<(Page, Subscription)>,
}

impl InstallStack {
    /// Opens a page for `what`, or turns the one around that still closes into
    /// the same card.
    pub fn open(&mut self, what: OpenInstall, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let mut pages = self.pages.iter();
        if pages.any(|(page, _)| page.reopen(&what, cx)) {
            return;
        }
        self.drop_closing(cx);
        let opened = if what.item.mod_type == ModType::Modpack {
            let page = cx.new(|cx| PackInstallView::new(what, window, cx));
            let events = cx.subscribe_in(&page, window, Self::page_asked);
            (Page::Modpack(page), events)
        } else {
            let page = cx.new(|cx| ModInstallView::new(what, window, cx));
            let events = cx.subscribe_in(&page, window, Self::page_asked);
            (Page::Mod(page), events)
        };
        self.pages.push(opened);
    }

    fn page_asked<P: 'static>(
        &mut self,
        page: &Entity<P>,
        event: &InstallViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InstallViewEvent::Close => {
                self.pages
                    .retain(|(open, _)| open.view().entity_id() != page.entity_id());
                cx.notify();
            }
            InstallViewEvent::Open(what) => self.open(what.clone(), window, cx),
        }
    }

    /// Takes the pages away that still close, once nobody sees them.
    pub fn drop_closing(&mut self, cx: &App) {
        self.pages.retain(|(page, _)| !page.closing(cx));
    }

    /// Where the page on top is in `pages`.
    fn open_one(&self, cx: &App) -> Option<usize> {
        self.pages.iter().rposition(|(page, _)| !page.closing(cx))
    }

    fn top_page(&self, cx: &App) -> Option<&Page> {
        self.open_one(cx).map(|index| &self.pages[index].0)
    }

    /// The page on top, if it is one of a mod or a pack.
    #[cfg(any(test, feature = "screenshot"))]
    pub(super) fn top(&self, cx: &App) -> Option<&Entity<ModInstallView>> {
        match self.top_page(cx)? {
            Page::Mod(page) => Some(page),
            Page::Modpack(_) => None,
        }
    }

    /// The mod the page on top is about.
    pub fn title(&self, cx: &App) -> Option<SharedString> {
        self.top_page(cx).map(|page| page.name(cx))
    }

    /// Closes the page on top, which may first shrink back into its card;
    /// false when none is open.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(page) = self.top_page(cx).cloned() else {
            return false;
        };
        page.close(cx);
        true
    }

    /// Closes every page as [`Self::back`] closes one. A page that leaves at once
    /// is still there until this is done, so going back until none is left
    /// would never end.
    pub fn close_all(&mut self, cx: &mut Context<Self>) {
        for (page, _) in self.pages.iter().rev() {
            page.close(cx);
        }
    }

    /// Whether the first page still grows out of its card, which the results
    /// draw.
    pub fn grows(&self, cx: &App) -> bool {
        self.open_one(cx) == Some(0) && self.pages[0].0.growing(cx)
    }

    /// How opaque the results are under the pages that move.
    pub fn beneath(&self, cx: &mut App) -> f32 {
        let pages = self.pages.iter();
        pages.map(|(page, _)| page.beneath(cx)).product()
    }

    /// The pages to draw, each with how opaque those over it leave it.
    fn layers(&self, cx: &mut App) -> Vec<(AnyView, f32)> {
        let mut covered = self.open_one(cx).unwrap_or(0);
        // One that still grows out of its card lies over the page with that.
        if self
            .pages
            .get(covered)
            .is_some_and(|(page, _)| page.growing(cx))
        {
            covered = covered.saturating_sub(1);
        }
        let mut opacity = 1.;
        let mut layers = Vec::new();
        for (page, _) in self.pages[covered..].iter().rev() {
            layers.push((page.view(), opacity));
            opacity *= page.beneath(cx);
        }
        layers.reverse();
        layers
    }

    /// Whether the results show: no page is open but what still closes.
    pub fn uncovers(&self, cx: &App) -> bool {
        self.open_one(cx).is_none()
    }
}

impl Render for InstallStack {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layer = |(page, opacity)| div().absolute().inset_0().opacity(opacity).child(page);
        let layers = self.layers(cx).into_iter().map(layer);
        div().absolute().inset_0().children(layers)
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::ModSource;

    use super::*;
    use crate::{
        pages::{mod_install::OpenedFrom, search::logic::tests::result},
        test_app,
    };

    #[gpui::test]
    fn a_page_uncovers_only_what_it_was_opened_from(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (stack, mut cx) = test_app::open(dir.path(), cx, |_, _| InstallStack::default());
        let open = |name: &str| OpenInstall {
            item: result(name, ModSource::Online, 0, "").into(),
            twin: None,
            keeps_source: true,
            target: None,
            location: None,
            wanted: Default::default(),
            from: OpenedFrom::Card(Default::default()),
        };
        stack.update_in(&mut cx, |stack, window, cx| {
            stack.open(open("Iris"), window, cx);
            stack.open(open("Sodium"), window, cx);
        });
        test_app::at_rest(&mut cx);
        for (title, uncovers) in [("Sodium", false), ("Iris", true)] {
            stack.update(&mut cx, |stack, cx| {
                assert_eq!(stack.title(cx), Some(title.into()));
                assert!(!stack.uncovers(cx));
                let open = stack.pages.len();
                assert!(stack.back(cx));
                assert_eq!(stack.pages.len(), open, "it still shrinks");
                assert_eq!(stack.uncovers(cx), uncovers);
            });
            // The second goes back while the first is still on its way.
            test_app::frame(&mut cx, std::time::Duration::from_millis(40));
        }
        test_app::at_rest(&mut cx);
        stack.update(&mut cx, |stack, cx| {
            assert!(stack.pages.is_empty());
            assert!(!stack.back(cx), "nothing is open");
        });
    }

    #[gpui::test]
    fn a_page_is_gone_before_the_one_over_it_shows(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (stack, mut cx) = test_app::open(dir.path(), cx, |_, _| InstallStack::default());
        let open = |name: &str, cx: &mut gpui::VisualTestContext| {
            stack.update_in(cx, |stack, window, cx| {
                let what = OpenInstall {
                    item: result(name, ModSource::Online, 0, "").into(),
                    twin: None,
                    keeps_source: true,
                    target: None,
                    location: None,
                    wanted: Default::default(),
                    from: OpenedFrom::Card(Default::default()),
                };
                stack.open(what, window, cx);
            });
        };
        // What each frame shows of the lower page, while there are two.
        let play = |cx: &mut gpui::VisualTestContext| {
            let mut shows = Vec::new();
            loop {
                let moves = test_app::frame(cx, std::time::Duration::from_millis(10));
                let layers = stack.update(cx, |stack, cx| stack.layers(cx));
                if let [(_, lower), (_, upper)] = layers[..] {
                    assert_eq!(upper, 1.);
                    shows.push(lower);
                }
                if !moves {
                    return shows;
                }
            }
        };
        open("Iris", &mut cx);
        test_app::at_rest(&mut cx);
        open("Sodium", &mut cx);
        let grows = play(&mut cx);
        assert!(grows[0] > 0.8, "{grows:?}");
        assert!(grows.is_sorted_by(|a, b| a >= b), "{grows:?}");
        assert!(
            grows.iter().filter(|shows| **shows == 0.).count() > 5,
            "{grows:?}"
        );

        stack.update(&mut cx, |stack, cx| assert!(stack.back(cx)));
        let first = stack.update(&mut cx, |stack, cx| stack.layers(cx)[0].1);
        assert_eq!(first, 0., "it doesn't flash up under the page that leaves");
        let shrinks = play(&mut cx);
        assert!(shrinks.is_sorted(), "{shrinks:?}");
        assert!(shrinks.last().unwrap() > &0.8, "{shrinks:?}");
    }

    #[gpui::test]
    fn a_page_that_closes_leaves_the_one_opened_meanwhile(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (stack, mut cx) = test_app::open(dir.path(), cx, |_, _| InstallStack::default());
        let left = stack.update_in(&mut cx, |stack, window, cx| {
            let open = |name: &str| OpenInstall {
                item: result(name, ModSource::Online, 0, "").into(),
                twin: None,
                keeps_source: true,
                target: None,
                location: None,
                wanted: Default::default(),
                from: OpenedFrom::Link { file_id: None },
            };
            stack.open(open("Sodium"), window, cx);
            let left = stack.top(cx).unwrap().clone();
            stack.open(open("Iris"), window, cx);
            left
        });
        left.update(&mut cx, |_, cx| cx.emit(InstallViewEvent::Close));
        let title = stack.read_with(&cx, |stack, cx| stack.title(cx));
        assert_eq!(title, Some("Iris".into()));
        stack.update(&mut cx, |stack, cx| assert!(stack.back(cx)));
        let empty = stack.read_with(&cx, |stack, _| stack.pages.is_empty());
        assert!(empty, "a page without a card to shrink into leaves at once");
    }

    #[gpui::test]
    fn a_modpack_has_a_page_of_its_own(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (stack, mut cx) = test_app::open(dir.path(), cx, |_, _| InstallStack::default());
        let mut pack = result("Big Pack", ModSource::Modrinth, 0, "");
        pack.mod_type = ModType::Modpack;
        stack.update_in(&mut cx, |stack, window, cx| {
            let what = OpenInstall {
                item: pack.into(),
                twin: None,
                keeps_source: true,
                target: None,
                location: None,
                wanted: Default::default(),
                from: OpenedFrom::Link { file_id: None },
            };
            stack.open(what, window, cx);
            assert_eq!(stack.title(cx), Some("Big Pack".into()));
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("pack-install").is_some());
        assert!(stack.update(&mut cx, |stack, cx| stack.back(cx)));
        assert!(stack.read_with(&cx, |stack, cx| stack.uncovers(cx)));
    }
}
