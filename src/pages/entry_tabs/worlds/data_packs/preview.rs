use gpui::{Context, Window};

use super::{DataPacks, Finder};

impl DataPacks {
    /// Opens the search.
    pub fn preview_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let packs = cx.entity();
        // The search reads this view.
        window.defer(cx, move |window, cx| drop(Finder::open(&packs, window, cx)));
    }
}
