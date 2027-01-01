//! Writing a modpack's export.

use std::{path::PathBuf, sync::Arc};

use gpui::{App, SharedString};
use quadrant_core::{
    modpacks::export::Extras,
    pack_export::{ExportOptions, ExportPlan},
};
use quadrant_host::QuadrantHost;
use tokio::sync::Notify;

use crate::{
    i18n::t,
    ops::Op,
    snackbar::{self, SnackbarKind},
    taskbar::{self, Job},
};

#[derive(Clone)]
pub enum What {
    /// For Modrinth or CurseForge.
    Planned(Box<ExportPlan>, ExportOptions),
    /// Every file of the modpack.
    Whole { modpack: String, extras: Extras },
}

/// Exports for Prism Launcher are the instances' own
/// [`Op`](crate::instances::Op).
#[derive(Clone)]
pub struct Export {
    pub what: What,
    pub to: PathBuf,
    stop: Arc<Notify>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Done,
    Cancelled,
}

impl Export {
    pub fn new(what: What, to: PathBuf) -> Self {
        Self {
            what,
            to,
            stop: Arc::default(),
        }
    }

    /// Leaves what was where it writes to.
    pub fn stop(&self) {
        self.stop.notify_one();
    }
}

impl Op for Export {
    type Done = Outcome;

    /// There is one snackbar and one taskbar entry for how far it is.
    fn waits_for(&self, _: &Self) -> bool {
        true
    }

    #[cfg(feature = "launcher")]
    fn blocked(&self, cx: &App) -> bool {
        super::prism::running(cx).is_some()
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Outcome> {
        let stop = self.stop.clone();
        let export = async {
            match self.what {
                What::Planned(plan, options) => host.write_export(*plan, options, self.to).await,
                What::Whole { modpack, extras } => {
                    host.export_modpack_with(modpack, self.to, extras).await
                }
            }
        };
        tokio::select! {
            biased;
            () = stop.notified() => Ok(Outcome::Cancelled),
            result = export => result.map(|()| Outcome::Done),
        }
    }

    fn ended(&self, result: &Result<Outcome, SharedString>, cx: &mut App) {
        taskbar::clear(cx, Job::Export);
        match result {
            // How far it is says so itself.
            Ok(Outcome::Done) => {}
            Ok(Outcome::Cancelled) => {
                snackbar::show(cx, SnackbarKind::Neutral, t("exportCancelled"));
            }
            Err(error) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
        }
    }
}
