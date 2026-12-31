//! Copying Prism Launcher's instances into Quadrant's.

use gpui::{App, SharedString};
use quadrant_host::{
    QuadrantHost,
    launcher::{GiveUp, Imported},
};

use super::Instances;
use crate::{
    i18n::{describe, t_count},
    ops,
    snackbar::{self, SnackbarKind},
    taskbar::{self, Job},
};

/// How many of those that weren't imported are named.
const NAMED: usize = 5;

/// The instances with these ids. There is one import at a time.
#[derive(Clone, Debug)]
pub struct Import {
    pub ids: Vec<String>,
    pub give_up: GiveUp,
}

impl ops::Op for Import {
    type Done = Imported;

    fn waits_for(&self, _: &Self) -> bool {
        true
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Imported> {
        host.launcher().import_prism(self.ids, self.give_up).await
    }

    fn ended(&self, result: &Result<Imported, SharedString>, cx: &mut App) {
        Instances::changed(cx);
        taskbar::clear(cx, Job::Import);
        let imported = match result {
            Ok(imported) => imported,
            Err(error) => return snackbar::show(cx, SnackbarKind::Error, error.clone()),
        };
        if !imported.failed.is_empty() {
            let failed = imported.failed.iter();
            let names: Vec<_> = failed.clone().map(|(name, _)| name.as_str()).collect();
            let mut named = names[..names.len().min(NAMED)].join(", ");
            if names.len() > NAMED {
                named.push_str(", …");
            }
            let mut reasons: Vec<_> = failed.map(|(_, reason)| reason).collect();
            reasons.sort();
            reasons.dedup();
            let reasons = reasons.into_iter();
            let reasons = reasons.map(|reason| describe(anyhow::Error::msg(reason.clone())));
            let reasons = reasons.collect::<Vec<_>>().join(" ");
            let values = [("names", named.as_str()), ("error", &reasons)];
            let text = t_count("prismImportFailed", names.len(), &values);
            snackbar::show(cx, SnackbarKind::Error, text);
        } else if !imported.made.is_empty() {
            let text = t_count("prismImported", imported.made.len(), &[]);
            snackbar::show(cx, SnackbarKind::Success, text);
        }
    }
}
