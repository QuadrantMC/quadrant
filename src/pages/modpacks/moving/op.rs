//! Making the copy.

use std::sync::Arc;

use gpui::{App, SharedString};
use quadrant_core::install::moving::{MovePlan, Moved, WithoutFile};
use quadrant_host::QuadrantHost;
use tokio::sync::Notify;

use crate::{
    i18n::{t_count, t_with},
    local_packs::LocalPacks,
    ops::Op,
    pages::is_installing,
    snackbar::{self, SnackbarKind},
    taskbar::{self, Job},
};

#[derive(Clone)]
pub struct Move {
    of: String,
    /// What the copy is called.
    pub name: String,
    plan: Arc<MovePlan>,
    without_file: WithoutFile,
    stop: Arc<Notify>,
}

impl Move {
    pub fn new(of: String, name: String, plan: Arc<MovePlan>, without_file: WithoutFile) -> Self {
        Self {
            of,
            name,
            plan,
            without_file,
            stop: Arc::default(),
        }
    }

    pub fn stop(&self) {
        self.stop.notify_one();
    }
}

impl Op for Move {
    /// `None` when it was stopped.
    type Done = Option<Moved>;

    /// There is one taskbar entry for how far it is.
    fn waits_for(&self, _: &Self) -> bool {
        true
    }

    fn blocked(&self, cx: &App) -> bool {
        is_installing(&self.name, cx)
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Option<Moved>> {
        let moves = host.move_modpack(&self.of, &self.plan, &self.name, self.without_file);
        tokio::select! {
            biased;
            () = self.stop.notified() => Ok(None),
            moved = moves => moved.map(Some),
        }
    }

    fn ended(&self, result: &Result<Option<Moved>, SharedString>, cx: &mut App) {
        taskbar::clear(cx, Job::ModpackDownload);
        LocalPacks::changed(cx);
        let moved = match result {
            Ok(Some(moved)) => moved,
            Ok(None) => return,
            Err(error) => return snackbar::show(cx, SnackbarKind::Error, error.clone()),
        };
        let mut says = vec![t_with("instanceCreated", &[("name", &moved.name)])];
        for (key, names) in [("movedOff", &moved.off), ("movedLeftOut", &moved.left_out)] {
            if !names.is_empty() {
                says.push(t_count(key, names.len(), &[]));
            }
        }
        snackbar::show(cx, SnackbarKind::Saved, says.join(". "));
    }
}
