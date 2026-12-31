//! What only a harness asks of the page.

use gpui::{App, Context, Window};

use crate::{
    loadable::Loadable,
    pages::{SearchPage, mod_ui::ModCard},
};

impl SearchPage {
    /// The results shown, none for a failed search, or `None` until the page
    /// has booted and its search has answered.
    pub fn answer<'a>(&self, cx: &'a App) -> Option<&'a [ModCard]> {
        match &self.results.read(cx).found {
            _ if !self.filters.read(cx).booted() => None,
            Loadable::Loading => None,
            Loadable::Ready(found) => Some(&found.shown),
            Loadable::Idle | Loadable::Failed(_) => Some(&[]),
        }
    }

    pub fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.results.update(cx, |results, cx| {
            results.query.update(cx, |input, cx| {
                input.set_value(query.to_string(), window, cx)
            });
            results.search(cx);
        });
    }
}

#[cfg(feature = "screenshot")]
impl SearchPage {
    pub fn select_content(
        &mut self,
        content: crate::pages::search::logic::ContentType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.filters.update(cx, |filters, cx| {
            filters.select_content(content, window, cx)
        });
    }

    pub fn pick_target(
        &mut self,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.filters
            .update(cx, |filters, cx| filters.pick_target(name, window, cx));
    }

    pub fn set_filters_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.filters
            .update(cx, |filters, cx| filters.set_open(open, cx));
    }

    /// Lists the files on the install page on top.
    pub fn show_files(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.install_pages.read(cx).top(cx).cloned() {
            page.update(cx, |page, cx| page.show_files(cx));
        }
    }

    /// See [`ModInstallView::open_first_dependency`], for the page on top.
    ///
    /// [`ModInstallView::open_first_dependency`]: crate::pages::mod_install::ModInstallView::open_first_dependency
    pub fn open_first_dependency(&mut self, cx: &mut Context<Self>) -> bool {
        let top = self.install_pages.read(cx).top(cx).cloned();
        top.is_some_and(|page| page.update(cx, |page, cx| page.open_first_dependency(cx)))
    }

    /// Shows the first result as installing at `progress` percent, or no
    /// install with `None`. Nothing is installed.
    pub fn preview_installing(&mut self, progress: Option<i32>, cx: &mut Context<Self>) {
        let first = self.answer(cx).and_then(|shown| shown.first());
        let running = first.map(|card| card.project.clone()).zip(progress);
        self.results
            .read(cx)
            .installs
            .clone()
            .update(cx, |installs, cx| {
                let running = running
                    .as_ref()
                    .map(|(project, progress)| (&**project, *progress));
                installs.preview(running, cx)
            });
    }

    /// Shows the results as loading. Nothing is asked.
    pub fn preview_searching(&mut self, cx: &mut Context<Self>) {
        self.results.update(cx, |results, cx| {
            results.searching = gpui::Task::ready(());
            results.found = Loadable::Loading;
            cx.notify();
        });
    }
}
