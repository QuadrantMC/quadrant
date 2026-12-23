//! What only a harness asks of the page.

use std::rc::Rc;

use gpui::{Context, Window};
use quadrant_core::mc_mod::Mod;

use super::SearchPage;
use crate::loadable::Loadable;

impl SearchPage {
    /// The results shown, none for a failed search, or `None` until the page
    /// has booted and its search has answered.
    pub fn answer(&self) -> Option<&[Rc<Mod>]> {
        match &self.results {
            _ if !self.booted => None,
            Loadable::Loading => None,
            Loadable::Ready(results) => Some(&results.shown),
            Loadable::Idle | Loadable::Failed(_) => Some(&[]),
        }
    }

    pub fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.query.update(cx, |input, cx| {
            input.set_value(query.to_string(), window, cx)
        });
        self.search(false, cx);
    }
}

#[cfg(feature = "screenshot")]
impl SearchPage {
    /// Shows the first result not in the target pack as installing at
    /// `progress` percent, or no install with `None`. Nothing is installed.
    pub fn preview_installing(&mut self, progress: Option<i32>, cx: &mut Context<Self>) {
        let target = self.target_modpack(cx);
        let first = match &self.results {
            Loadable::Ready(results) => results
                .shown
                .iter()
                .find(|item| super::installed_in(item, target.as_deref()).is_none()),
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => None,
        };
        let running = first.map(Rc::as_ref).zip(progress);
        self.installs
            .update(cx, |installs, cx| installs.preview(running, cx));
    }

    /// Shows the results as loading. Nothing is asked.
    pub fn preview_searching(&mut self, cx: &mut Context<Self>) {
        self.searching = gpui::Task::ready(());
        self.results = Loadable::Loading;
        cx.notify();
    }
}
