//! What goes for good without being asked for: what is old, what is in the way
//! on a full drive, and what a crash has left.

use chrono::{DateTime, TimeDelta, Utc};
use uuid::Uuid;

use super::{GONE, RecentlyDeleted};
use crate::{
    Result,
    fs::folders::{free_space, remove_partial},
};

/// With less space than this on its drive, the oldest things go early.
pub(crate) const NEARLY_FULL: u64 = 2 << 30;
/// How long something stays even then, so that Undo works.
const HOURS_KEPT: i64 = 1;

impl RecentlyDeleted {
    /// Deletes for good what was kept long enough, and more when the drive is
    /// nearly full. This can take a while.
    pub fn empty_old(&self) -> Result<()> {
        if !self.folder().is_dir() {
            return Ok(());
        }
        self.empty(Utc::now(), &|| free_space(&self.folder()).ok())
    }

    pub(super) fn empty(&self, now: DateTime<Utc>, free: &dyn Fn() -> Option<u64>) -> Result<()> {
        let mut records = self.records();
        records.sort_by_key(|(_, record)| record.deleted);
        let latest_early = now - TimeDelta::hours(HOURS_KEPT);
        for (id, record) in records {
            let is_old = now >= record.kept_until();
            let is_in_the_way =
                || record.deleted <= latest_early && free().is_some_and(|free| free < NEARLY_FULL);
            if is_old || is_in_the_way() {
                match self.delete(&id) {
                    Err(error) if self.find(&id).is_some() => {
                        log::warn!("Couldn't delete {:?} for good: {error:#}", record.name);
                    }
                    _ => log::info!("Deleted {:?} for good", record.name),
                }
            }
        }
        self.sweep()
    }

    /// Deletes what a crash has left.
    fn sweep(&self) -> Result<()> {
        let mut gone = Vec::new();
        let lock = self.lock()?;
        for entry in std::fs::read_dir(self.folder())?.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let is_ours = |id: &str| Uuid::try_parse(id).is_ok();
            if name.strip_suffix(GONE).is_some_and(is_ours) {
                gone.push(entry.path());
            } else if let Some(id) = name.strip_suffix(".json").filter(|id| is_ours(id))
                && self.item(id).is_none()
            {
                // A copy from another drive, of what is still there.
                remove_partial(&self.folder().join(id));
                self.forget(id);
            } else if is_ours(&name) && !self.record_path(&name).exists() {
                // Only if it is empty: what it has would be the user's.
                let _ = std::fs::remove_dir(entry.path());
            }
        }
        drop(lock);
        for path in gone {
            if let Err(error) = std::fs::remove_dir_all(&path) {
                log::warn!("Couldn't delete all of {}: {error}", path.display());
            }
        }
        Ok(())
    }
}
