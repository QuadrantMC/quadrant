//! The searches for a broken mod, each beside the instance that it is for.

use gpui::Context;
use quadrant_host::launcher::SearchInfo;

use super::Instances;

impl Instances {
    /// The search among the mods of the instance `id`.
    pub fn search_of(&self, id: &str) -> Option<&SearchInfo> {
        self.found.searches.iter().find(|search| search.of == id)
    }

    /// The search whose rounds are played in the temporary instance `id`.
    pub fn search_in(&self, id: &str) -> Option<&SearchInfo> {
        let mut searches = self.found.searches.iter();
        searches.find(|search| search.stand_in == id)
    }

    /// The search among the mods of the instance `id` is `now` this one, or is
    /// over.
    pub fn searched(&mut self, id: &str, now: Option<SearchInfo>, cx: &mut Context<Self>) {
        self.found.searches.retain(|search| search.of != id);
        self.found.searches.extend(now);
        // A read that runs may have been too early for it.
        self.refresh(cx);
        cx.notify();
    }

    /// Shows `info` as if the host had answered it.
    #[cfg(feature = "screenshot")]
    pub fn preview_search(&mut self, id: &str, info: SearchInfo, cx: &mut Context<Self>) {
        self.found.searches.retain(|search| search.of != id);
        self.found.searches.push(info);
        cx.notify();
    }
}
