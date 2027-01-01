//! Making the copy.

use std::sync::Arc;

use gpui::{App, SharedString};
use quadrant_core::{
    error::ErrorCode,
    install::moving::{FileFailed, MovePlan, Moved, WithoutFile},
};
use quadrant_host::QuadrantHost;
use tokio::sync::Notify;

use crate::{
    i18n::{describe, t, t_count, t_with},
    local_packs::LocalPacks,
    ops::Op,
    pages::is_installing,
    snackbar::{self, SnackbarKind},
    taskbar::{self, Job},
};

/// What came of it.
pub enum Made {
    Copy(Moved),
    Stopped,
    /// The modpack isn't any more what was planned.
    Changed,
    /// A file couldn't be downloaded, and what is said about that.
    NoFile(SharedString),
}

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
    type Done = Made;

    /// There is one taskbar entry for how far it is.
    fn waits_for(&self, _: &Self) -> bool {
        true
    }

    fn blocked(&self, cx: &App) -> bool {
        is_installing(&self.name, cx)
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Made> {
        let moves = host.move_modpack(&self.of, &self.plan, &self.name, self.without_file);
        let moved = tokio::select! {
            biased;
            () = self.stop.notified() => return Ok(Made::Stopped),
            moved = moves => moved,
        };
        let error = match moved {
            Ok(moved) => return Ok(Made::Copy(moved)),
            Err(error) => error,
        };
        if ErrorCode::classify(&error) == Some(ErrorCode::ModpackChanged) {
            return Ok(Made::Changed);
        }
        let of_file = error.downcast_ref::<FileFailed>();
        let Some(name) = of_file.map(|it| it.name.clone()) else {
            return Err(error);
        };
        let says = [("name", name.as_str()), ("reason", &describe(error))];
        Ok(Made::NoFile(t_with("moveFileFailed", &says)))
    }

    fn ended(&self, result: &Result<Made, SharedString>, cx: &mut App) {
        taskbar::clear(cx, Job::ModpackDownload);
        LocalPacks::changed(cx);
        let moved = match result {
            Ok(Made::Copy(moved)) => moved,
            Ok(Made::Stopped) => return,
            Ok(Made::Changed) => {
                let says = t("errorModpackChanged");
                return snackbar::show(cx, SnackbarKind::Error, says);
            }
            Ok(Made::NoFile(says)) => {
                return snackbar::show(cx, SnackbarKind::Error, says.clone());
            }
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
