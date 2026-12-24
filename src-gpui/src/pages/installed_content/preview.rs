//! What only screenshot mode asks of the page.

use gpui::Context;

use super::{
    InstalledContentPage,
    model::{Content, Folds, SectionRef},
};
use crate::loadable::Loadable;

impl InstalledContentPage {
    /// Opens every section and ticks the first file, so a picture shows the
    /// rows and the selection bar.
    pub fn preview_selection(&mut self, cx: &mut Context<Self>) {
        let Content {
            locations,
            selection,
        } = &mut self.content;
        let Loadable::Ready(locations) = locations else {
            return;
        };
        self.folds = Folds::default();
        selection.clear();
        for location in locations {
            for section in &location.sections {
                let opened = SectionRef::new(location, section);
                if let Some(file) = section.files.first()
                    && selection.is_empty()
                {
                    selection.toggle(&opened, &file.file_name);
                }
                self.folds.toggle_section(opened);
            }
        }
        cx.notify();
    }
}
