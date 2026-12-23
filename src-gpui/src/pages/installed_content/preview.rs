//! What only screenshot mode asks of the page.

use gpui::Context;

use super::{InstalledContentPage, SectionRef, SelectedFile};
use crate::loadable::Loadable;

impl InstalledContentPage {
    /// Opens every section and ticks the first file, so a picture shows the
    /// rows and the selection bar.
    pub fn preview_selection(&mut self, cx: &mut Context<Self>) {
        let Loadable::Ready(locations) = &self.locations else {
            return;
        };
        self.open_sections.clear();
        self.selection.clear();
        for location in locations {
            for section in &location.sections {
                let opened = SectionRef {
                    location: location.id.clone(),
                    mod_type: section.mod_type,
                };
                if let Some(file) = section.files.first()
                    && self.selection.is_empty()
                {
                    self.selection.push(SelectedFile {
                        section: opened.clone(),
                        file_name: file.file_name.clone(),
                    });
                }
                self.open_sections.push(opened);
            }
        }
        cx.notify();
    }
}
