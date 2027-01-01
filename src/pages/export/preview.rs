//! What only screenshot mode asks of the dialog.

use std::path::PathBuf;

use gpui::{App, Context, Task};
use quadrant_core::pack_export::{ExportFormat, ExportPlan};

use super::{
    ExportForm, Format, Plan,
    op::{Export, What},
};
use crate::{loadable::Loadable, ops::InFlight};

impl ExportForm {
    /// Shows this as what was found out for `format`.
    pub fn preview_plan(
        &mut self,
        format: ExportFormat,
        found: Loadable<ExportPlan>,
        cx: &mut Context<Self>,
    ) {
        self.format = Format::Site(format);
        self.plans = vec![Plan {
            format,
            found,
            _asking: Task::ready(()),
        }];
        cx.notify();
    }
}

/// Shows an export as running, without one.
pub fn preview_running(runs: bool, cx: &mut App) {
    let what = What::Whole {
        modpack: String::new(),
        extras: Default::default(),
    };
    let export = runs.then(|| Export::new(what, PathBuf::new()));
    InFlight::<Export>::global(cx).update(cx, |ops, cx| ops.preview(export, cx));
}
