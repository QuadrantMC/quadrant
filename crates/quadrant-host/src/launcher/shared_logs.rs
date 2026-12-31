//! The file `shared-logs.json` in the data folder: which logs were put on
//! mclo.gs, with the tokens that alone can delete them. So it outlives the
//! instances, and one that can't be read is left as it is.

use std::{
    io::ErrorKind,
    path::PathBuf,
    sync::{Mutex, PoisonError},
};

use anyhow::Context as _;
use chrono::{DateTime, Utc};
use quadrant_core::{
    Result,
    error::ErrorCode,
    fs::{lock_file, write_file_atomically},
    launcher::{instance::Instance, share::Shared},
};
use serde::{Deserialize, Serialize};

use super::Launcher;

/// A log that was shared from this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedLog {
    pub id: String,
    /// Where anyone can read it.
    pub url: String,
    /// The instance it is of, which may be gone.
    pub instance: String,
    pub instance_name: String,
    /// The name of the run or the report, as it was called then.
    pub run: String,
    pub created: DateTime<Utc>,
    /// When the site deletes it by itself, unless somebody reads it until then.
    pub expires: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Kept {
    #[serde(flatten)]
    shared: Shared,
    instance: String,
    instance_name: String,
    run: String,
}

impl From<Kept> for SharedLog {
    fn from(kept: Kept) -> Self {
        let Kept {
            shared,
            instance,
            instance_name,
            run,
        } = kept;
        Self {
            id: shared.id,
            url: shared.url,
            instance,
            instance_name,
            run,
            created: shared.created,
            expires: shared.expires,
        }
    }
}

pub(super) struct SharedLogs {
    path: PathBuf,
}

impl Launcher {
    pub(super) fn shared_logs_file(&self) -> SharedLogs {
        SharedLogs {
            path: self.inner.config.folder().join("shared-logs.json"),
        }
    }
}

impl SharedLogs {
    pub(super) fn read(&self) -> Result<Vec<Kept>> {
        let text = match std::fs::read(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        serde_json::from_slice(&text)
            .with_context(|| format!("{} can't be read", self.path.display()))
    }

    fn change(&self, change: impl FnOnce(&mut Vec<Kept>)) -> Result<()> {
        static CHANGES: Mutex<()> = Mutex::new(());
        let _guard = CHANGES.lock().unwrap_or_else(PoisonError::into_inner);
        let _lock = lock_file(&self.path.with_file_name(".shared-logs.lock"))?;
        let mut logs = self.read()?;
        change(&mut logs);
        Ok(write_file_atomically(
            &self.path,
            serde_json::to_vec_pretty(&logs)?,
        )?)
    }

    pub(super) fn add(&self, instance: &Instance, run: &str, shared: &Shared) -> Result<SharedLog> {
        let kept = Kept {
            shared: shared.clone(),
            instance: instance.id().to_string(),
            instance_name: instance.name.clone(),
            run: run.to_string(),
        };
        let added = kept.clone();
        self.change(|logs| logs.push(added))?;
        Ok(kept.into())
    }

    pub(super) fn list(&self) -> Result<Vec<SharedLog>> {
        let mut logs: Vec<SharedLog> = self.read()?.into_iter().map(SharedLog::from).collect();
        logs.sort_by_key(|log| std::cmp::Reverse(log.created));
        Ok(logs)
    }

    /// The log with this id or address.
    pub(super) fn find(&self, log: &str) -> Result<Shared> {
        let log = log.trim().trim_end_matches('/');
        let id = log.rsplit('/').next().unwrap_or(log);
        let mut logs = self.read()?.into_iter();
        let found = logs.find(|kept| kept.shared.id == id);
        Ok(found.ok_or(ErrorCode::LogMissing)?.shared)
    }

    pub(super) fn remove(&self, id: &str) -> Result<()> {
        self.change(|logs| logs.retain(|kept| kept.shared.id != id))
    }
}
