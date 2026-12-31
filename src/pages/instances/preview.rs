//! What only the screenshots ask of the page: its dialogs and tabs without a
//! press.

use gpui::{Context, Window};
use quadrant_core::launcher::instance::Instance;

use super::{InstancesPage, Tab, create, dialogs, export};

impl InstancesPage {
    pub fn preview_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        create::open(window, cx);
    }

    pub fn preview_delete(
        &mut self,
        instance: &Instance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        dialogs::delete(instance, None, window, cx);
    }

    pub fn preview_export(
        &mut self,
        instance: &Instance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        export::open(instance, window, cx);
    }

    /// Shows a tab of the open instance.
    pub fn preview_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if let Some((details, _)) = &self.open {
            details.update(cx, |details, cx| details.show_tab(tab, cx));
        }
    }
}
