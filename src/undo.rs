//! Undo in the snackbar, for what was moved to the recently deleted.

use gpui::{App, SharedString};
use quadrant_core::recently_deleted::DeletedItem;
use quadrant_host::QuadrantHost;

use crate::{
    i18n::t,
    ops::{InFlight, Op},
    snackbar::{self, SnackbarKind},
};

/// Puts these back, by their ids. A page that shows such things reads them again
/// when it hears that this ended.
#[derive(Clone, Debug, PartialEq)]
pub struct PutBack(Vec<String>);

impl Op for PutBack {
    type Done = ();

    fn waits_for(&self, running: &Self) -> bool {
        self.0.iter().any(|id| running.0.contains(id))
    }

    /// One that can't be put back doesn't keep the others away.
    async fn perform(self, host: QuadrantHost) -> anyhow::Result<()> {
        let mut done = Ok(());
        for id in self.0 {
            if let Err(error) = host.restore_deleted(&id).await {
                done = done.and(Err(error));
            }
        }
        done
    }

    fn ended(&self, result: &Result<(), SharedString>, cx: &mut App) {
        match result {
            Ok(()) => snackbar::show(cx, SnackbarKind::Success, t("putBack")),
            Err(error) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
        }
    }
}

/// Says that `deleted` are gone, with a button that puts them back.
pub fn offer(deleted: &[DeletedItem], said: SharedString, cx: &mut App) {
    let ids: Vec<_> = deleted.iter().map(|item| item.id.clone()).collect();
    snackbar::offer(cx, SnackbarKind::Deleted, said, t("undo"), move |cx| {
        InFlight::start(PutBack(ids.clone()), cx);
    });
}
