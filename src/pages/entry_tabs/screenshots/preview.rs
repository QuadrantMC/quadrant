use gpui::{Context, Window};

use super::{Screenshots, Viewer};

impl Screenshots {
    /// Opens the picture at this place large.
    pub fn preview_open(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let picture = self.all().nth(at).map(|picture| picture.file_name.clone());
        if let Some(picture) = picture {
            let page = cx.entity();
            // The dialog reads this view.
            window.defer(cx, move |window, cx| {
                Viewer::open(&page, picture, window, cx);
            });
        }
    }
}
