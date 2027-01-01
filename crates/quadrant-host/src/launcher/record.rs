//! The file `run/game.json` of an instance, which says that its game runs. It
//! is what lets another Quadrant, or the next one, know of it.

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use quadrant_core::{Result, events::RunningGame, fs::write_file_atomically};
use serde::{Deserialize, Serialize};

use super::{Launcher, output, process::Process, run::crash_report, slot::try_lock};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub(super) struct Record {
    pub(super) process: Process,
    pub(super) game: RunningGame,
}

impl Record {
    fn path(folder: &Path) -> PathBuf {
        folder.join("game.json")
    }

    /// The one in an instance's run folder.
    pub(super) fn read(folder: &Path) -> Option<Self> {
        let text = std::fs::read(Self::path(folder)).ok()?;
        serde_json::from_slice(&text).ok()
    }

    pub(super) fn write(&self, folder: &Path) -> Result<()> {
        let text = serde_json::to_vec_pretty(self)?;
        Ok(write_file_atomically(Self::path(folder), text)?)
    }

    pub(super) fn delete(folder: &Path) {
        if let Err(error) = std::fs::remove_file(Self::path(folder)) {
            log::warn!("Couldn't delete the record of a game: {error}");
        }
    }

    pub(super) fn is_running(&self) -> bool {
        self.process.is_running()
    }

    fn stopped_path(folder: &Path) -> PathBuf {
        folder.join("stopped.json")
    }

    /// Lets the Quadrant that watches this game know that its end is no crash.
    /// The file stays, since it names the one game it is about.
    pub(super) fn mark_stopped(&self, folder: &Path) {
        let marked = serde_json::to_vec(&self.process)
            .map_err(anyhow::Error::from)
            .and_then(|text| Ok(write_file_atomically(Self::stopped_path(folder), text)?));
        if let Err(error) = marked {
            log::warn!("Couldn't note that a game was stopped: {error:#}");
        }
    }

    /// Whether another process stopped this game.
    pub(super) fn was_stopped(&self, folder: &Path) -> bool {
        std::fs::read(Self::stopped_path(folder))
            .ok()
            .and_then(|text| serde_json::from_slice::<Process>(&text).ok())
            .is_some_and(|stopped| stopped == self.process)
    }
}

impl Launcher {
    /// Counts the time of a game that another process started. `end` is when
    /// it ended, if that was seen. Whoever calls this holds the instance's lock.
    pub(super) fn settle(&self, id: &str, record: &Record, end: Option<SystemTime>) {
        let settled = (|| {
            let game_folder = self.game_folder(id)?;
            let run_folder = self.inner.instances.run_folder(id)?;
            let started = record.game.started;
            // It wrote its log until the end, more or less.
            let last = last_sign(&game_folder, &run_folder).max(end);
            let last = last.map(chrono::DateTime::<chrono::Utc>::from);
            if let Some(last) = last.filter(|last| *last > started) {
                self.note_end(id, last);
            }
            let seconds = last.map_or(0, |last| {
                u64::try_from((last - started).num_seconds()).unwrap_or(0)
            });
            self.edit(id, |instance| instance.played(started, seconds))?;
            let has_crashed = !record.was_stopped(&run_folder)
                && crash_report(&game_folder, started.into()).is_some();
            self.round_ended(id, started, has_crashed);
            Record::delete(&run_folder);
            Result::<()>::Ok(())
        })();
        if let Err(error) = settled {
            log::warn!("Couldn't count the last game of {id:?}: {error:#}");
        }
    }

    /// [`Self::settle`], unless another process has the instance and does it.
    pub(super) fn settle_unless_locked(&self, id: &str, end: Option<SystemTime>) -> Result<()> {
        let folder = self.inner.instances.run_folder(id)?;
        let Some(_lock) = try_lock(&folder)? else {
            return Ok(());
        };
        // Read again under the lock, since another one can have been faster.
        match Record::read(&folder) {
            Some(record) if !record.is_running() => self.settle(id, &record, end),
            _ => {}
        }
        Ok(())
    }
}

/// When a game last wrote into its log, or Quadrant into its copy.
fn last_sign(game_folder: &Path, run_folder: &Path) -> Option<SystemTime> {
    [
        game_folder.join("logs").join("latest.log"),
        output::path(run_folder),
    ]
    .iter()
    .filter_map(|log| log.metadata().and_then(|file| file.modified()).ok())
    .max()
}
