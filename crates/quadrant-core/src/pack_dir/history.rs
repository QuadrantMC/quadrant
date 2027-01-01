//! What a modpack was before each change, so that every change can be undone.
//!
//! Whatever changes a modpack's files or its manifest passes [`PackDir::change`]
//! first, which keeps a point: the manifest, the files, and what else Quadrant
//! knows of the modpack. A change in several steps does them through one
//! [`PackDir::as_one`], and so makes one point. A change whose point can't be
//! kept, such as on a full drive, happens all the same.
//!
//! It is all in `.quadrantHistory` in the modpack's folder, where it is renamed,
//! deleted and brought back with the modpack. A point is `<number>.json`, and the
//! files are in `files`, each content once and under no name that a game loads.
//! They are hard links to the modpack's own, so they take space only once those
//! are gone. Nothing is hashed for it, and only files of the same size are
//! compared. Quadrant never writes into a file that is there but puts another in
//! its place. When somebody else did, [`back`] notices.

use std::{io::ErrorKind, marker::PhantomData, path::PathBuf};

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

use super::{PackDir, PacksLock};
use crate::{
    Result,
    error::ErrorCode,
    fs::{folders::free_space, write_file_atomically},
};

mod back;
mod files;
mod one;
mod state;
mod swap;

pub use back::{finish, go_back, is_unfinished, undo};
pub(super) use one::{Leaves, OneChange};
use state::{KeptFile, State};
pub(crate) use state::{Seen, SeenFile};

pub(crate) const FOLDER: &str = ".quadrantHistory";

pub const POINTS_KEPT: usize = 30;
pub const DAYS_KEPT: i64 = 30;
/// With less space than this on the drive, only the last points stay.
const NEARLY_FULL: u64 = 2 << 30;
const POINTS_KEPT_THEN: usize = 5;
/// For how long turning mods on and off goes on being one change.
const SWITCHING: TimeDelta = TimeDelta::minutes(5);

/// What a change was.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    Installed,
    Updated,
    Deleted,
    TurnedOn,
    TurnedOff,
    /// Some on and some off, one soon after the other.
    Switched,
    /// Another Minecraft version or mod loader.
    Edited,
    /// Files from this computer came in.
    AddedFiles,
    /// A file that was there got its entry.
    Listed,
    /// It became what its cloud copy is.
    Synced,
    /// Another modpack was installed over it.
    Replaced,
    /// Its game crashed.
    Repaired,
    WentBack,
    /// Something a later Quadrant did.
    #[serde(other)]
    Unknown,
}

impl Reason {
    fn is_switch(self) -> bool {
        matches!(self, Self::TurnedOn | Self::TurnedOff | Self::Switched)
    }
}

/// Shows that the modpack was kept as it was, as far as that was possible.
pub(crate) struct Changing<'a>(PhantomData<&'a PacksLock>);

impl<'a> Changing<'a> {
    /// For a write that nobody would want to go back from.
    pub(crate) fn nothing(_lock: &'a PacksLock) -> Self {
        Self(PhantomData)
    }
}

/// One point, as its file has it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    made: DateTime<Utc>,
    reason: Reason,
    /// Whether the change made another modpack of it, with another cloud copy.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    other_pack: bool,
    state: State,
}

impl Record {
    /// Whether a change for `reason` of what is `now` is more of the turning on
    /// and off that this was made for, and nothing else happened.
    fn goes_on_with(&self, reason: Reason, now: &State) -> bool {
        let as_if_on = |state: &State| {
            let mut seen = state.seen();
            seen.files.iter_mut().for_each(|file| file.is_on = true);
            seen
        };
        let since = Utc::now() - self.made;
        reason.is_switch()
            && self.reason.is_switch()
            && (TimeDelta::zero()..SWITCHING).contains(&since)
            && as_if_on(&self.state).is_same(&as_if_on(now))
    }
}

/// What a modpack was before a change.
pub(crate) struct Point {
    pub number: u32,
    pub made: DateTime<Utc>,
    pub reason: Reason,
    pub seen: Seen,
}

impl PackDir {
    /// The same modpack for a change in several steps, which go back together.
    /// Within another change it stays that one.
    pub fn as_one(&self, reason: Reason) -> Self {
        let mut pack = self.clone();
        pack.one
            .get_or_insert_with(|| OneChange::new(reason).into());
        pack
    }

    /// The point from before the change that this belongs to, if it has changed
    /// something, the point could be kept and nobody else changed the modpack
    /// meanwhile.
    pub fn point(&self) -> Option<u32> {
        let number = self.one.as_ref()?.point()?;
        let history = History::of(self);
        let before = history.read(number).ok()?.state;
        let now = history.now(std::iter::once(&before));
        let is_same = now.is_ok_and(|now| now.is_same(&before.seen()));
        (!is_same).then_some(number)
    }

    /// Keeps the modpack as it is, for going back to. To be called when nothing
    /// speaks against the change any more, and before its first write.
    pub(crate) fn change<'a>(&self, lock: &'a PacksLock, reason: Reason) -> Changing<'a> {
        let history = History::of(self);
        let keep = |reason| {
            let other_pack = reason == Reason::Replaced;
            history.keep(reason, other_pack).unwrap_or_else(|error| {
                let name = self.name();
                log::warn!("There is no way back from this change to \"{name}\": {error:#}");
                None
            })
        };
        match &self.one {
            Some(one) => one.step(&history, keep),
            None => {
                keep(reason);
            }
        }
        Changing::nothing(lock)
    }

    /// What the modpack was before each of its changes, the latest first, and
    /// what it is now.
    pub(crate) fn past(&self) -> Result<(Vec<Point>, Seen)> {
        let history = History::of(self);
        let mut points = Vec::new();
        for number in history.numbers()?.into_iter().rev() {
            match history.read(number) {
                Ok(record) => points.push((number, record)),
                Err(error) => log::warn!(
                    "Can't read point {number} of \"{}\": {error:#}",
                    self.name()
                ),
            }
        }
        let now = history.now(points.iter().map(|(_, record)| &record.state))?;
        let points = points.into_iter().map(|(number, record)| Point {
            number,
            made: record.made,
            reason: record.reason,
            seen: record.state.seen(),
        });
        Ok((points.collect(), now))
    }
}

/// Finishes what a crash cut short in the histories of all modpacks, and deletes
/// the points that were kept long enough. What `is_played` stays as it is.
pub fn tidy_histories(mc_folder: &std::path::Path, is_played: impl Fn(&str) -> bool) -> Result<()> {
    for pack in PackDir::all(mc_folder)? {
        let history = History::of(&pack);
        if !history.folder().is_dir() {
            continue;
        }
        if is_played(pack.name()) {
            continue;
        }
        let tidied = finish(&pack).and_then(|()| {
            let _lock = pack.lock()?;
            history.prune_now()?;
            history.sweep()
        });
        if let Err(error) = tidied {
            log::warn!("Can't tidy the history of \"{}\": {error:#}", pack.name());
        }
    }
    Ok(())
}

/// The folder with a modpack's history. Whoever changes it holds the lock of the
/// modpacks.
struct History<'a> {
    pack: &'a PackDir,
}

impl<'a> History<'a> {
    fn of(pack: &'a PackDir) -> Self {
        Self { pack }
    }

    fn folder(&self) -> PathBuf {
        self.pack.path().join(FOLDER)
    }

    fn point_path(&self, number: u32) -> PathBuf {
        self.folder().join(format!("{number}.json"))
    }

    /// Of all points, the earliest first.
    fn numbers(&self) -> std::io::Result<Vec<u32>> {
        let entries = match std::fs::read_dir(self.folder()) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut numbers: Vec<u32> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                name.strip_suffix(".json")?.parse().ok()
            })
            .collect();
        numbers.sort_unstable();
        Ok(numbers)
    }

    fn read(&self, number: u32) -> Result<Record> {
        self.read_as(number)
    }

    fn read_as<T: serde::de::DeserializeOwned>(&self, number: u32) -> Result<T> {
        let raw = match std::fs::read(self.point_path(number)) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Err(ErrorCode::HistoryPointMissing.into());
            }
            raw => raw?,
        };
        Ok(serde_json::from_slice(&raw)?)
    }

    /// Makes a point of what the modpack is now and returns its number. `None`
    /// for one that has nothing yet.
    fn keep(&self, reason: Reason, other_pack: bool) -> Result<Option<u32>> {
        let last = self.numbers()?.pop();
        let before = last.and_then(|number| self.read(number).ok());
        let state = self.capture(before.as_ref().map(|record| &record.state));
        let state = state.inspect_err(|_| {
            // What it had kept of the files already.
            let _ = self.sweep();
        })?;
        if state.is_empty() {
            return Ok(None);
        }
        // The change before this one came to nothing.
        let replaces = before
            .as_ref()
            .is_some_and(|before| before.state.is_same(&state));
        if !replaces
            && let (Some(last), Some(before)) = (last, before)
            && before.goes_on_with(reason, &state)
        {
            if before.reason != reason {
                let record = Record {
                    reason: Reason::Switched,
                    ..before
                };
                write_file_atomically(self.point_path(last), serde_json::to_vec(&record)?)?;
            }
            return Ok(Some(last));
        }
        let number = last.unwrap_or_default() + 1;
        let record = Record {
            made: Utc::now(),
            reason,
            other_pack,
            state,
        };
        std::fs::create_dir_all(self.folder())?;
        write_file_atomically(self.point_path(number), serde_json::to_vec(&record)?)?;
        if let Some(last) = last.filter(|_| replaces) {
            std::fs::remove_file(self.point_path(last))?;
        }
        if reason != Reason::WentBack
            && let Err(error) = self.prune_now()
        {
            log::warn!("Can't delete old points: {error:#}");
        }
        Ok(Some(number))
    }

    fn prune_now(&self) -> Result<()> {
        self.prune(Utc::now(), free_space(&self.folder()).ok())
    }

    /// Deletes the points that are too many or too old, and the files that only
    /// those need. Those that an unfinished way back needs stay.
    fn prune(&self, now: DateTime<Utc>, free: Option<u64>) -> Result<()> {
        #[derive(Deserialize)]
        struct Dated {
            made: DateTime<Utc>,
        }

        let numbers = self.numbers()?;
        let is_full = free.is_some_and(|free| free < NEARLY_FULL);
        let most = if is_full {
            POINTS_KEPT_THEN
        } else {
            POINTS_KEPT
        };
        let too_many = numbers.len().saturating_sub(most);
        let earliest = now - TimeDelta::days(DAYS_KEPT);
        let is_old = |number: &u32| {
            let made = self.read_as::<Dated>(*number).map(|point| point.made);
            // A damaged one doesn't say, and keeps every file until it is gone.
            let made = made.or_else(|_| {
                let about = self.point_path(*number).metadata()?;
                Ok::<_, crate::Error>(about.modified()?.into())
            });
            made.is_ok_and(|made| made < earliest)
        };
        let needed = self.needed_for_going_back();
        let (gone, rest) = numbers.split_at(too_many);
        let gone: Vec<_> = gone
            .iter()
            .chain(rest.iter().filter(|number| is_old(number)))
            .filter(|number| !needed.contains(number))
            .collect();
        for number in &gone {
            std::fs::remove_file(self.point_path(**number))?;
        }
        if gone.is_empty() {
            return Ok(());
        }
        self.sweep()
    }

    /// Deletes the files that no point has.
    fn sweep(&self) -> Result<()> {
        #[derive(Deserialize)]
        struct OnlyFiles {
            state: FilesOf,
        }
        #[derive(Deserialize)]
        struct FilesOf {
            files: Vec<KeptFile>,
        }

        let mut needed = std::collections::HashSet::new();
        for number in self.numbers()? {
            // With one that can't be read nobody knows what it needs.
            let point: OnlyFiles = self.read_as(number)?;
            let files = point.state.files.into_iter();
            needed.extend(files.filter_map(KeptFile::into_id));
        }
        for entry in std::fs::read_dir(self.files())
            .into_iter()
            .flatten()
            .flatten()
        {
            if !needed.contains(&*entry.file_name().to_string_lossy())
                && let Err(error) = std::fs::remove_file(entry.path())
            {
                log::warn!("Can't delete {}: {error}", entry.path().display());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
