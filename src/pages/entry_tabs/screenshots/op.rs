//! What is done to the pictures of a game.

use gpui::{App, SharedString};
use quadrant_core::recently_deleted::DeletedItem;
use quadrant_host::QuadrantHost;

use crate::{
    i18n::t,
    ops,
    pages::recently_deleted,
    snackbar::{self, SnackbarKind},
};

/// Deletes the picture `file_name` of the instance `of`. The game only writes
/// them, so this also goes while it runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Op {
    pub of: String,
    pub file_name: String,
}

impl ops::Op for Op {
    type Done = Vec<DeletedItem>;

    fn waits_for(&self, running: &Self) -> bool {
        self == running
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Vec<DeletedItem>> {
        let files = vec![self.file_name];
        let launcher = host.launcher();
        launcher.delete_screenshots(&self.of, files).await?.whole()
    }

    fn ended(&self, result: &Result<Vec<DeletedItem>, SharedString>, cx: &mut App) {
        match result {
            // Something else deleted it before.
            Ok(deleted) if deleted.is_empty() => {}
            Ok(deleted) => {
                recently_deleted::offer_undo(t("screenshotDeleted"), deleted.clone(), cx)
            }
            Err(error) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
        }
    }
}
