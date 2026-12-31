//! The logs a game folder has: the game's own, packed ones of earlier runs, and
//! the reports of crashes.
//!
//! [`runs`] lists them and [`read`] reads one. The files are the game's, and any
//! mod can write there, so a name has to be one that [`runs`] would list, what
//! is read is bounded, and an access token in it never gets out.

mod line;
mod read;
mod search;
mod tokens;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use chrono::{DateTime, Days, Local, NaiveDate, NaiveTime, Utc};
use serde::Serialize;

use crate::{Result, error::ErrorCode};

pub use line::lines;
pub use read::read;
pub use search::Search;
pub use tokens::without_tokens;

/// The game's own log of its last run, whoever started that.
pub const LATEST: &str = "latest.log";

/// What a file tells of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RunKind {
    /// The last run that Quadrant started, as it kept it.
    Last,
    /// The game's own log of one run, or of a part of it, since the game starts
    /// another file at midnight.
    Log,
    /// The longer log that Forge and NeoForge write beside it.
    Debug,
    CrashReport,
    /// Java's own report, from when Java itself crashed.
    JavaCrash,
}

/// A run, or its crash, that can be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    /// The name of its file, which no other run of the game folder has.
    pub name: String,
    pub kind: RunKind,
    /// `None` for a report, and when the log doesn't say.
    pub begun: Option<DateTime<Utc>>,
    /// When it ended or the crash was written down.
    pub ended: DateTime<Utc>,
    /// On the disk, where most are packed.
    pub size: u64,
    /// The name of the report of the crash that it ended with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    #[serde(skip)]
    pub path: PathBuf,
}

/// How long after a log's last line its crash can be written down.
const SOON: Duration = Duration::from_secs(120);

/// The most files that are listed, the newest of them.
const MAX_RUNS: usize = 500;
/// How much is read in all to say from when until when the logs go. The older
/// ones after that only have the time of their file.
const MAX_READ_FOR_TIMES: u64 = 24 * 1024 * 1024;

/// What there is to read in `game_folder`, the newest first. This reads the
/// beginning and the end of the logs, so it can take a moment.
pub fn runs(game_folder: &Path) -> Vec<Run> {
    let mut runs = files(game_folder);
    runs.sort_by(|a, b| (b.ended, &b.name).cmp(&(a.ended, &a.name)));
    runs.truncate(MAX_RUNS);
    let mut left = MAX_READ_FOR_TIMES;
    for run in &mut runs {
        if !matches!(run.kind, RunKind::Log | RunKind::Debug) {
            continue;
        }
        let Some(rest) = left.checked_sub(run.size) else {
            break;
        };
        left = rest;
        run.find_times();
    }
    // The time of a packed log is when it was packed: at the next start.
    runs.sort_by(|a, b| (b.ended, &b.name).cmp(&(a.ended, &a.name)));
    let reports: Vec<_> = runs.iter().filter(|run| run.is_report()).cloned().collect();
    for run in &mut runs {
        run.find_report(&reports);
    }
    runs
}

/// The run called `name`, without its times.
pub fn find(game_folder: &Path, name: &str) -> Result<Run> {
    let run = files(game_folder).into_iter().find(|run| run.name == name);
    Ok(run.ok_or(ErrorCode::LogMissing)?)
}

/// The newest report of a crash that isn't older than `since`.
pub fn newest_report(game_folder: &Path, since: DateTime<Utc>) -> Option<Run> {
    files(game_folder)
        .into_iter()
        .filter(Run::is_report)
        .filter(|run| run.ended >= since)
        .max_by_key(|run| run.ended)
}

fn files(game_folder: &Path) -> Vec<Run> {
    type Kind = fn(&str) -> Option<RunKind>;
    let folders: [(PathBuf, Kind); 3] = [
        (game_folder.join("logs"), |name| {
            let is_log = name.ends_with(".log") || name.ends_with(".log.gz");
            let kind = if name.starts_with("debug") {
                RunKind::Debug
            } else {
                RunKind::Log
            };
            is_log.then_some(kind)
        }),
        (game_folder.join("crash-reports"), |name| {
            name.ends_with(".txt").then_some(RunKind::CrashReport)
        }),
        (game_folder.to_path_buf(), |name| {
            let is_javas = name.starts_with("hs_err_pid") && name.ends_with(".log");
            is_javas.then_some(RunKind::JavaCrash)
        }),
    ];
    let mut runs = Vec::new();
    for (folder, kind_of) in folders {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        runs.extend(entries.filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let kind = kind_of(&name)?;
            // Of the entry itself: a link could lead anywhere, and a pipe would
            // never end.
            let file = entry.metadata().ok().filter(|file| file.is_file())?;
            Some(Run {
                name,
                kind,
                begun: None,
                ended: file.modified().ok()?.into(),
                size: file.len(),
                report: None,
                path: entry.path(),
            })
        }));
    }
    runs
}

impl Run {
    pub fn is_report(&self) -> bool {
        matches!(self.kind, RunKind::CrashReport | RunKind::JavaCrash)
    }

    /// Keeps which of `reports`, all there are, is of the crash it ended with.
    pub fn find_report(&mut self, reports: &[Self]) {
        if self.is_report() {
            return;
        }
        // Not every log says when it began.
        let since = self.begun.unwrap_or(self.ended - SOON);
        // Quadrant started no other game after the last one.
        let is_last = self.kind == RunKind::Last;
        let own = reports.iter().filter(|report| {
            let time = report.ended;
            report.is_report() && time >= since && (is_last || time <= self.ended + SOON)
        });
        let own = own.max_by_key(|report| report.ended);
        self.report = own.map(|report| report.name.clone());
    }

    /// Takes the times out of the log, whose lines have no date.
    fn find_times(&mut self) {
        let Some((first, last)) = read::times(&self.path) else {
            return;
        };
        // A log that is still written, or was until its end, has that as the
        // time of its file, and a packed one has its day in the name.
        let (begun, ended) = match day_in_name(&self.name) {
            Some(day) if last < first => (at(day, first), at(next(day), last)),
            Some(day) => (at(day, first), at(day, last)),
            None => {
                let written = self.ended.with_timezone(&Local);
                let day = written.date_naive();
                let is_from_before = first > written.time();
                let day = if is_from_before {
                    day.pred_opt()
                } else {
                    Some(day)
                };
                (day.and_then(|day| at(day, first)), Some(self.ended))
            }
        };
        self.begun = begun;
        self.ended = ended.unwrap_or(self.ended);
    }
}

/// The day in `2026-12-31-1.log.gz`.
fn day_in_name(name: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(name.get(..10)?, "%Y-%m-%d").ok()
}

fn next(day: NaiveDate) -> NaiveDate {
    day.checked_add_days(Days::new(1)).unwrap_or(day)
}

fn at(day: NaiveDate, time: NaiveTime) -> Option<DateTime<Utc>> {
    let time = day.and_time(time).and_local_timezone(Local).earliest();
    time.map(|time| time.to_utc())
}

#[cfg(test)]
mod tests;
