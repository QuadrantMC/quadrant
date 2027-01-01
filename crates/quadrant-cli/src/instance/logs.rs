//! The logs of an instance's games, why one crashed, and sharing a log.

use std::fmt::Write as _;

use anyhow::{Result, bail};
use clap::Args;
use quadrant_core::{
    error::{ErrorCode, user_facing},
    launcher::{
        crash::{Cause, CauseKind, Evidence, Explanation, NextStep, Suspect},
        logs::{Run, RunKind, Search},
        share::Preview,
    },
};
use quadrant_host::launcher::{LAST_RUN, Launcher, SharedLog};
use serde_json::json;

use super::{
    find,
    show::{duration, indented},
};
use crate::{
    Ctx,
    look::table,
    output::{Report, confirm, date},
};

#[derive(Debug, Args)]
pub struct LogsArgs {
    instance: String,
    /// List the logs and crash reports there are instead.
    #[arg(long, conflicts_with_all = ["run", "lines", "errors", "search", "folder"])]
    list: bool,
    /// Print this one, by its name in --list.
    #[arg(long, value_name = "NAME", default_value = LAST_RUN)]
    run: String,
    /// Only errors and their stack traces.
    #[arg(long)]
    errors: bool,
    /// Only lines with this text, in any letter case.
    #[arg(long, value_name = "TEXT")]
    search: Option<String>,
    /// Only this many lines from the end.
    #[arg(long, short = 'n', value_name = "N")]
    lines: Option<usize>,
    /// Print the instance's folder instead, where the game's own logs are
    /// in `logs` and `crash-reports`.
    #[arg(long, conflicts_with_all = ["run", "lines", "errors", "search"])]
    folder: bool,
}

#[derive(Debug, Args)]
pub struct ShareArgs {
    instance: String,
    /// Share this log or crash report, by its name in `instance logs --list`.
    #[arg(long, value_name = "NAME", default_value = LAST_RUN)]
    run: String,
    /// Leave out the crash report that belongs to the log.
    #[arg(long)]
    no_report: bool,
    /// Print what would be sent, and send nothing.
    #[arg(long, conflicts_with = "yes")]
    preview: bool,
    /// Don't ask for confirmation.
    #[arg(long, short)]
    yes: bool,
}

pub async fn print(args: LogsArgs, launcher: &Launcher) -> Result<Report> {
    let id = find(launcher, &args.instance)?;
    if args.folder {
        let folder = launcher.game_folder(&id)?;
        return Report::new(&folder, |folder| folder.display().to_string());
    }
    if args.list {
        let runs = launcher.runs(&id).await?;
        return Report::new(&runs, |runs| list(runs));
    }
    let mut log = match launcher.read_run(&id, &args.run).await {
        // It wasn't played yet.
        Err(error) if args.run == LAST_RUN && is_missing(&error) => Vec::new(),
        log => log?,
    };
    let search = Search::new(args.search.as_deref().unwrap_or_default(), args.errors);
    log.retain(|line| search.passes(line));
    let extra = log.len().saturating_sub(args.lines.unwrap_or(usize::MAX));
    log.drain(..extra);
    Report::new(&log, |log| {
        let lines: Vec<_> = log.iter().map(indented).collect();
        lines.join("\n")
    })
}

fn is_missing(error: &anyhow::Error) -> bool {
    error.downcast_ref::<ErrorCode>() == Some(&ErrorCode::LogMissing)
}

fn list(runs: &[Run]) -> String {
    if runs.is_empty() {
        return "No logs yet.".to_string();
    }
    let rows: Vec<_> = runs
        .iter()
        .map(|run| {
            let kind = match run.kind {
                RunKind::Last => "last game",
                RunKind::Log => "game",
                RunKind::Debug => "debug log",
                RunKind::CrashReport => "crash report",
                RunKind::JavaCrash => "Java's crash report",
            };
            let length = run.begun.map(|begun| run.ended - begun);
            let length = length.and_then(|length| u64::try_from(length.num_seconds()).ok());
            let kind = match run.report {
                Some(_) => format!("{kind}, crashed"),
                None => kind.to_string(),
            };
            [
                run.name.clone(),
                kind,
                date(run.begun.unwrap_or(run.ended)),
                length.map(duration).unwrap_or_default(),
            ]
        })
        .collect();
    table(["Run", "Kind", "Begun", "Length"], &rows)
}

/// Says why the game `run`, or without one the last thing there is to read,
/// crashed.
pub async fn crash(instance: &str, run: Option<String>, launcher: &Launcher) -> Result<Report> {
    let id = find(launcher, instance)?;
    let run = match run {
        Some(run) => run,
        None => match launcher.runs(&id).await?.into_iter().next() {
            Some(run) => run.name,
            None => bail!("{id} has no logs yet"),
        },
    };
    let found = launcher.explain_crash(&id, &run).await?;
    let mut json = json!(found);
    json["run"] = json!(run);
    Report::new(&json, |_| explain(&found, &id))
}

fn explain(found: &Explanation, id: &str) -> String {
    if found.is_empty() {
        return "There is no crash in it that Quadrant knows how to read.".to_string();
    }
    let mut text = String::new();
    for line in [&found.description, &found.exception].into_iter().flatten() {
        let _ = writeln!(text, "{line}");
    }
    if !found.causes.is_empty() {
        text.push_str("\nWhat is wrong:\n");
        for cause in &found.causes {
            let _ = writeln!(
                text,
                "- {} {}",
                what(found, cause),
                step(&cause.next_step, id)
            );
        }
    }
    if !found.suspects.is_empty() {
        text.push_str("\nNamed in the crash, which often is the cause but not always:\n");
        for suspect in &found.suspects {
            let _ = writeln!(text, "- {}", named(suspect));
        }
    }
    text.trim_start().to_string()
}

fn what(found: &Explanation, cause: &Cause) -> String {
    let names = |ids: &[String]| {
        let names: Vec<_> = ids.iter().map(|id| found.name_of(id)).collect();
        names.join(", ")
    };
    let wants = |wanted: &Option<String>| match wanted {
        Some(wanted) => format!(" ({wanted})"),
        None => String::new(),
    };
    match &cause.kind {
        CauseKind::WrongJava { needed, used } => match (needed, used) {
            (Some(needed), Some(used)) => {
                format!("The game needs Java {needed} and ran with Java {used}.")
            }
            (Some(needed), None) => format!("The game needs Java {needed}."),
            (None, Some(used)) => format!("Java {used} is too new for the game."),
            (None, None) => "The game ran with the wrong Java.".to_string(),
        },
        CauseKind::MissingMod {
            name,
            needed_by,
            wanted,
            ..
        } => format!(
            "{name}{} is missing, and {} can't do without it.",
            wants(wanted),
            names(needed_by)
        ),
        CauseKind::WrongVersion {
            name,
            needed_by,
            wanted,
            installed,
            ..
        } => format!(
            "{} can't use {name} {installed} and wants another version{}.",
            names(needed_by),
            wants(wanted)
        ),
        CauseKind::IncompatibleMods { name, with, .. } => {
            format!("{name} doesn't work together with {}.", found.name_of(with))
        }
        CauseKind::DuplicateMod { name, .. } => format!("{name} is there more than once."),
        CauseKind::OutOfMemory => "The game ran out of memory.".to_string(),
        CauseKind::ComputerOutOfMemory => "The computer ran out of memory.".to_string(),
        CauseKind::GraphicsDriver {
            library: Some(library),
        } => {
            format!("The graphics driver crashed ({library}).")
        }
        CauseKind::GraphicsDriver { library: None } => {
            "The graphics driver doesn't offer what the game needs.".to_string()
        }
    }
}

fn step(step: &NextStep, id: &str) -> String {
    match step {
        NextStep::ChangeJava { major: Some(major) } => {
            format!("Try `quadrantmc instance set {id} --java {major}`.")
        }
        NextStep::ChangeJava { major: None } => {
            format!("Try `quadrantmc instance set {id} --java auto`.")
        }
        NextStep::InstallMod { id } => format!("Install {id}."),
        NextStep::ChangeModVersion {
            file: Some(file), ..
        } => format!("Install another version of {file}."),
        NextStep::ChangeModVersion { id, file: None } => {
            format!("Install another version of {id}.")
        }
        NextStep::ChangeLoaderVersion => {
            format!("Try `quadrantmc instance set {id} --loader-version latest`.")
        }
        NextStep::TurnOffOne { files } if files.is_empty() => "Take one of them out.".to_string(),
        NextStep::TurnOffOne { files } => format!("Take one of these out: {}.", files.join(", ")),
        NextStep::MoreMemory => {
            format!("Give it more with `quadrantmc instance set {id} --max-memory MB`.")
        }
        NextStep::LessMemory => format!(
            "Close other programs, or give the game less with `quadrantmc instance set {id} --max-memory MB`."
        ),
        NextStep::UpdateGraphicsDriver => "Update the graphics driver.".to_string(),
    }
}

fn named(suspect: &Suspect) -> String {
    let Suspect {
        name,
        file,
        evidence,
        ..
    } = suspect;
    let file = match file {
        Some(file) => format!(" ({file})"),
        None => String::new(),
    };
    let how = match evidence {
        Evidence::FailedChange => "its change to the game failed",
        Evidence::SuspectedByLoader => "the crash report suspects it",
        Evidence::StackTrace => "its code ran at that moment",
    };
    format!("{name}{file}: {how}")
}

pub async fn share(args: ShareArgs, ctx: &Ctx) -> Result<Report> {
    let launcher = ctx.host.launcher();
    let id = find(launcher, &args.instance)?;
    let preview = launcher
        .preview_share(&id, &args.run, !args.no_report)
        .await?;
    if args.preview {
        return Report::new(&preview, shown);
    }
    if preview.is_empty() {
        bail!("there is nothing in this log");
    }
    let question = format!(
        "Put this log of {id} on mclo.gs? Anyone with the link can read it. Your sign-in, player name, computer user name, IP addresses and e-mail addresses are taken out first, and --preview prints what is sent. The site deletes a log 90 days after it was last read."
    );
    confirm(&question, args.yes)?;
    let shared = launcher.share(&id, &args.run, &preview).await?;
    Report::new(&shared, |shared| {
        format!(
            "{}\n`quadrantmc instance unshare-log {}` deletes it again.",
            shared.url, shared.id
        )
    })
}

fn shown(preview: &Preview) -> String {
    let facts = preview.facts().iter();
    let facts: Vec<_> = facts
        .map(|fact| format!("{}: {}", fact.label, fact.value))
        .collect();
    let text = preview.text().replace('\t', "    ");
    format!("{}\n\n{text}", facts.join("\n"))
}

pub fn shared(launcher: &Launcher) -> Result<Report> {
    Report::new(&launcher.shared_logs()?, |logs: &Vec<SharedLog>| {
        if logs.is_empty() {
            return "No logs were shared from this computer.".to_string();
        }
        let rows: Vec<_> = logs
            .iter()
            .map(|log| {
                let (name, run) = (log.instance_name.clone(), log.run.clone());
                [log.url.clone(), date(log.created), name, run]
            })
            .collect();
        table(["Link", "Shared", "Instance", "Run"], &rows)
    })
}

pub async fn unshare(log: &str, launcher: &Launcher) -> Result<Report> {
    match launcher.unshare(log).await {
        Err(error) if is_missing(&error) => {
            bail!(
                "{log:?} wasn't shared from this computer; `quadrantmc instance shared-logs` shows what was"
            )
        }
        done => done.map_err(user_facing)?,
    }
    Ok(Report::message("The log is deleted from mclo.gs."))
}
