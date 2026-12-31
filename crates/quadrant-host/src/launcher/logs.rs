//! What there is to read of an instance's games, why one crashed, and sharing
//! a log.
//!
//! The last game that Quadrant started is [`LAST_RUN`], as [`output`] kept it.
//! Everything else is a file of the game. Reading them takes a moment, so all
//! of it happens on a thread of its own.
//!
//! [`output`]: super::output

use std::{path::PathBuf, time::Duration};

use chrono::{DateTime, Utc};
use quadrant_core::{
    Result,
    error::ErrorCode,
    launcher::{
        crash::{self, Explanation},
        instance::{Instance, LoaderVersion},
        logs::{self, Run, RunKind},
        share::{self, Fact, Preview, Private},
    },
    models::LogLine,
};

use super::{Launcher, output, record::Record, shared_logs::SharedLog};

/// The name of the last game that Quadrant started. No file of the game's can
/// have it.
pub const LAST_RUN: &str = "last";

/// How long after a log's last line its crash can be written down.
const SOON: Duration = Duration::from_secs(120);

/// How far behind the game's own log Quadrant's copy can be while it is kept.
const LATE: Duration = Duration::from_secs(5);

/// The folders of an instance that have something to read.
struct Folders {
    game: PathBuf,
    run: PathBuf,
    /// When a game began that runs, or last did.
    record: Option<DateTime<Utc>>,
}

impl Folders {
    /// The last game that Quadrant started, if it printed something.
    fn last(&self) -> Option<Run> {
        let path = output::path(&self.run);
        let file = path.metadata().ok()?;
        let (begun, size) = output::begun_and_size(&self.run);
        let mut run = Run {
            name: LAST_RUN.to_string(),
            kind: RunKind::Last,
            begun: self.record.or(begun),
            ended: file.modified().ok()?.into(),
            size,
            path,
        };
        if run.size == 0 {
            return None;
        }
        // A game that outlived the Quadrant that started it goes on writing
        // only its own log.
        if let Some(own) = self.own_log(&run)
            && own.ended > run.ended + LATE
        {
            run = Run {
                path: own.path,
                ended: own.ended,
                size: own.size,
                ..run
            };
        }
        Some(run)
    }

    /// What the game wrote itself during `last`. Before the game started, or
    /// when it never did, there only is the one of the game before.
    fn own_log(&self, last: &Run) -> Option<Run> {
        let own = logs::find(&self.game, logs::LATEST).ok()?;
        last.begun
            .is_none_or(|begun| own.ended >= begun)
            .then_some(own)
    }

    fn runs(&self) -> Vec<Run> {
        let mut runs = logs::runs(&self.game);
        if let Some(last) = self.last() {
            // It has the same lines and those that aren't in the game's log.
            if self.own_log(&last).is_some() {
                runs.retain(|run| run.name != logs::LATEST);
            }
            runs.insert(0, last);
        }
        runs
    }

    /// With its times, which finding it alone wouldn't tell.
    fn find(&self, name: &str) -> Result<Run> {
        let run = self.runs().into_iter().find(|run| run.name == name);
        Ok(run.ok_or(ErrorCode::LogMissing)?)
    }

    fn read(&self, run: &Run) -> Result<Vec<LogLine>> {
        if run.path != output::path(&self.run) {
            return logs::read(&run.path);
        }
        output::read_all(&self.run)
    }

    /// The report of the crash that `run` ended with.
    fn report_of(&self, run: &Run) -> Option<Run> {
        // Not every log says when it began.
        let since = run.begun.unwrap_or(run.ended - SOON);
        let report = logs::newest_report(&self.game, since)?;
        if run.kind == RunKind::Last || report.ended <= run.ended + SOON {
            return Some(report);
        }
        // There are newer ones, of later games.
        let mut reports = logs::runs(&self.game).into_iter();
        reports.find(|report| {
            let time = report.ended;
            report.is_report() && time >= since && time <= run.ended + SOON
        })
    }
}

impl Launcher {
    fn folders(&self, id: &str) -> Result<Folders> {
        let run = self.inner.instances.run_folder(id)?;
        Ok(Folders {
            game: self.game_folder(id)?,
            record: Record::read(&run).map(|record| record.game.started),
            run,
        })
    }

    async fn read_in<T: Send + 'static>(
        &self,
        id: &str,
        read: impl FnOnce(&Folders) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let folders = self.folders(id)?;
        tokio::task::spawn_blocking(move || read(&folders)).await?
    }

    /// The games whose log can be read, and the reports of crashes: the last
    /// game that Quadrant started first, then the newest.
    pub async fn runs(&self, id: &str) -> Result<Vec<Run>> {
        self.read_in(id, |folders| Ok(folders.runs())).await
    }

    /// The lines of the run `name`, which [`Self::runs`] lists. An access token
    /// in it is hidden. More than 25 MB lose their middle.
    pub async fn read_run(&self, id: &str, name: &str) -> Result<Vec<LogLine>> {
        let name = name.to_string();
        self.read_in(id, move |folders| folders.read(&folders.find(&name)?))
            .await
    }

    /// What the crash of the run `name`, or a report of that name, most likely
    /// came from. It is empty when nothing is known, or it wasn't a crash.
    pub async fn explain_crash(&self, id: &str, name: &str) -> Result<Explanation> {
        let name = name.to_string();
        self.read_in(id, move |folders| {
            let run = folders.find(&name)?;
            let lines = folders.read(&run)?;
            let mods = folders.game.join("mods");
            if run.is_report() {
                return Ok(crash::explain(Some(&lines), &[], &mods));
            }
            let report = folders
                .report_of(&run)
                .map(|report| logs::read(&report.path));
            let report = report.transpose()?;
            Ok(crash::explain(report.as_deref(), &lines, &mods))
        })
        .await
    }

    /// The text that [`Self::share`] would make public of the run `name`, which
    /// nobody is asked for. With `with_report`, the report of the crash that the
    /// run ended with is in it, if there is one.
    pub async fn preview_share(&self, id: &str, name: &str, with_report: bool) -> Result<Preview> {
        let players = self.inner.minecraft.known_players();
        let instance = self.inner.instances.get(id)?;
        let name = name.to_string();
        let preview = self.read_in(id, move |folders| {
            let run = folders.find(&name)?;
            let lines = folders.read(&run)?;
            let report = folders
                .report_of(&run)
                .filter(|_| with_report && !run.is_report())
                .map(|report| logs::read(&report.path))
                .transpose()?;
            let facts = facts(&instance, run.kind == RunKind::Last);
            let private = Private::new(players);
            Ok(Preview::new(&lines, report.as_deref(), &private, facts))
        });
        preview.await
    }

    /// Puts what was shown on mclo.gs, where anyone with the link can read it,
    /// and keeps what [`Self::unshare`] needs. Only call this once the user has
    /// agreed. `name` is that of the run.
    pub async fn share(&self, id: &str, name: &str, preview: &Preview) -> Result<SharedLog> {
        let instance = self.inner.instances.get(id)?;
        let logs = self.shared_logs_file();
        // What couldn't be deleted again isn't shared to begin with.
        logs.read()?;
        let shared = share::upload(preview).await?;
        let kept = logs.add(&instance, name, &shared);
        if kept.is_err()
            && let Err(error) = share::delete(&shared).await
        {
            log::warn!("The shared log {} stays: {error:#}", shared.url);
        }
        kept
    }

    /// The logs that were shared from here and not deleted again, the newest
    /// first. Some of them may have expired.
    pub fn shared_logs(&self) -> Result<Vec<SharedLog>> {
        self.shared_logs_file().list()
    }

    /// Deletes a shared log from the site. `log` is its id or its address.
    pub async fn unshare(&self, log: &str) -> Result<()> {
        let logs = self.shared_logs_file();
        let shared = logs.find(log)?;
        share::delete(&shared).await?;
        logs.remove(&shared.id)
    }
}

/// What the site shows beside the log. An older game can have been another
/// version.
fn facts(instance: &Instance, is_current: bool) -> Vec<Fact> {
    let mut facts = Vec::new();
    if is_current {
        facts.push(Fact {
            key: "minecraft",
            label: "Minecraft",
            value: instance.minecraft_version.clone(),
        });
        facts.extend(instance.loader.as_ref().map(|loader| Fact {
            key: "loader",
            label: "Mod loader",
            value: match &loader.version {
                LoaderVersion::Exact { version } => format!("{} {version}", loader.kind),
                _ => loader.kind.to_string(),
            },
        }));
    }
    facts.push(Fact {
        key: "quadrant",
        label: "Quadrant",
        value: env!("CARGO_PKG_VERSION").to_string(),
    });
    facts
}
