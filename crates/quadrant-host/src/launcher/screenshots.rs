//! The screenshots of an instance. The game only writes them, so they can be
//! deleted while it runs.

use std::path::PathBuf;

use quadrant_core::{
    Result,
    launcher::screenshots::{self, ScreenshotDay},
    recently_deleted::DeletedFiles,
};

use super::Launcher;

/// How many thumbnails are made at once. Each takes a thread and up to a quarter
/// of a GB for that moment.
pub(super) const THUMBNAILS_AT_ONCE: usize = 2;

impl Launcher {
    /// The newest first.
    pub async fn screenshots(&self, id: &str) -> Result<Vec<ScreenshotDay>> {
        self.read(id, |game| Ok(screenshots::list(game))).await
    }

    /// A small picture of a screenshot, 480 pixels wide or high. The first time
    /// it is made, and any number can be asked for at once. Dropping the future
    /// of one that waits spares the work.
    pub async fn thumbnail(&self, id: &str, file_name: &str) -> Result<PathBuf> {
        let turn = self.inner.thumbnails.clone().acquire_owned().await?;
        let file_name = file_name.to_string();
        self.read(id, move |game| {
            let _turn = turn;
            screenshots::thumbnail(game, &file_name)
        })
        .await
    }

    /// Moves screenshots to what was recently deleted. One that is gone already
    /// is left out, and one that can't go is among the failed.
    pub async fn delete_screenshots(
        &self,
        id: &str,
        file_names: Vec<String>,
    ) -> Result<DeletedFiles> {
        let files = self.files_of(id)?;
        self.read(id, move |game| {
            screenshots::delete(game, &file_names, &files.deleted)
        })
        .await
    }
}
