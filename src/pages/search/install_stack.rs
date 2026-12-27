//! The install pages opened over Search's results.

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window, div,
};

use crate::pages::mod_install::{InstallViewEvent, ModInstallView, OpenInstall};

/// Each page lies over the one it was opened from, and the first over the
/// results. Closing one changes nothing beneath it: what it returns to comes
/// back as it was, scrolled where it was and without an entrance.
#[derive(Default)]
pub struct InstallStack {
    /// The newest last.
    pages: Vec<(Entity<ModInstallView>, Subscription)>,
}

impl InstallStack {
    pub fn open(&mut self, what: OpenInstall, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.new(|cx| ModInstallView::new(what, window, cx));
        let events = cx.subscribe_in(&page, window, Self::page_asked);
        self.pages.push((page, events));
        cx.notify();
    }

    fn page_asked(
        &mut self,
        page: &Entity<ModInstallView>,
        event: &InstallViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InstallViewEvent::Close => {
                self.pages.retain(|(open, _)| open != page);
                cx.notify();
            }
            InstallViewEvent::Open(what) => self.open(what.clone(), window, cx),
        }
    }

    pub(super) fn top(&self) -> Option<&Entity<ModInstallView>> {
        self.pages.last().map(|(page, _)| page)
    }

    /// The mod the page on top is about.
    pub fn title(&self, cx: &App) -> Option<SharedString> {
        self.top()
            .map(|page| page.read(cx).item().name.clone().into())
    }

    /// Closes the page on top, which may first shrink back into its card;
    /// false when none is open.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(page) = self.top().cloned() else {
            return false;
        };
        page.update(cx, |page, cx| page.close(cx));
        true
    }

    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    /// Whether the results show: no page is open, or the only one shrinks into
    /// its card.
    pub fn uncovers(&self, cx: &App) -> bool {
        match &self.pages[..] {
            [] => true,
            [(page, _)] => page.read(cx).closing(),
            _ => false,
        }
    }
}

impl Render for InstallStack {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let closing = self.top().is_some_and(|page| page.read(cx).closing());
        let hidden = self.pages.len().saturating_sub(if closing { 2 } else { 1 });
        let shown = self.pages[hidden..].iter().map(|(page, _)| page.clone());
        div()
            .absolute()
            .inset_0()
            .children(shown.map(|page| div().absolute().inset_0().child(page)))
    }
}

#[cfg(test)]
mod tests {
    use gpui::Bounds;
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
            from: OpenedFrom::Card(Bounds::default()),
        };
        stack.update_in(&mut cx, |stack, window, cx| {
            stack.open(open("Iris"), window, cx);
            stack.open(open("Sodium"), window, cx);
            for (page, _) in &stack.pages {
                page.update(cx, |page, _| page.finish_entrance());
            }
        });
        for (title, uncovers) in [("Sodium", false), ("Iris", true)] {
            let page = stack.update(&mut cx, |stack, cx| {
                assert_eq!(stack.title(cx), Some(title.into()));
                assert!(!stack.uncovers(cx));
                assert!(stack.back(cx));
                assert!(stack.top().unwrap().read(cx).closing());
                assert_eq!(stack.uncovers(cx), uncovers);
                stack.top().unwrap().clone()
            });
            page.update(&mut cx, |_, cx| cx.emit(InstallViewEvent::Close));
        }
        stack.update(&mut cx, |stack, cx| {
            assert!(stack.uncovers(cx));
            assert!(!stack.back(cx), "nothing is open");
        });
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
                from: OpenedFrom::Link { file_id: None },
            };
            stack.open(open("Sodium"), window, cx);
            let left = stack.top().unwrap().clone();
            stack.open(open("Iris"), window, cx);
            left
        });
        left.update(&mut cx, |_, cx| cx.emit(InstallViewEvent::Close));
        let title = stack.read_with(&cx, |stack, cx| stack.title(cx));
        assert_eq!(title, Some("Iris".into()));
        stack.update(&mut cx, |stack, cx| assert!(stack.back(cx)));
        let empty = stack.read_with(&cx, |stack, _| stack.is_empty());
        assert!(empty, "a page without a card to shrink into leaves at once");
    }
}
