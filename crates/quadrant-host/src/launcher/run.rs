//! A game that this process started, until everything after its end is done.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use quadrant_core::{
    events::{GameEnd, InstanceChange},
    launcher::{command::GameCommand, options::StartOptions, recording::Recording},
    models::LogLevel,
};
use tokio::{process::Child, sync::watch, task::JoinHandle};

use super::{
    Launcher, Stop, hooks::Hooks, output::Lines, performance, process::Process, record::Record,
    slot::Slot,
};

/// How long a game may take to end after it was asked to.
pub(super) const PATIENCE: Duration = Duration::from_secs(20);
/// How long the last lines may take. Something the game left behind can keep
/// its pipes open forever.
const LAST_LINES: Duration = Duration::from_secs(3);

pub(super) struct Running {
    pub(super) child: Child,
    pub(super) record: Record,
    pub(super) started: Instant,
    /// Knows the access token that has to go from what is printed.
    pub(super) command: Arc<GameCommand>,
    pub(super) options: StartOptions,
    pub(super) hooks: Hooks,
    pub(super) recording: Option<Recording>,
    pub(super) lines: Lines,
    pub(super) following: JoinHandle<()>,
}

impl Launcher {
    pub(super) async fn follow(self, mut slot: Slot, running: Running) {
        let Running {
            mut child,
            record,
            started,
            command,
            options,
            hooks,
            recording,
            lines,
            mut following,
        } = running;
        let id = slot.id.clone();
        if let Some(pipe) = child.stdout.take() {
            tokio::spawn(lines.clone().read(pipe, Some(command.clone())));
        }
        if let Some(pipe) = child.stderr.take() {
            tokio::spawn(lines.clone().read(pipe, Some(command.clone())));
        }

        let mut stops = slot.job.stops();
        // The end may have been asked for before this listened.
        stops.mark_changed();
        let exit_code = wait(&mut child, record.process, &mut stops).await;
        let seconds = started.elapsed().as_secs();
        log::info!("{id:?} ended after {seconds} s with {exit_code:?}");

        let mut stopped = stops.borrow().is_some();
        if let Ok(folder) = self.inner.instances.run_folder(&id) {
            stopped |= record.was_stopped(&folder);
            Record::delete(&folder);
        }
        let begun = record.game.started;
        if let Err(error) = self.edit(&id, |instance| instance.played(begun, seconds)) {
            log::warn!("Couldn't count the time {id:?} was played: {error:#}");
        }
        let crash_report = self.game_folder(&id).ok().and_then(|folder| {
            let since = SystemTime::now() - started.elapsed();
            crash_report(&folder, since)
        });

        if let Some(recording) = recording {
            performance::finish(recording, command, &lines).await;
        }

        if !options.post_exit.is_empty() {
            let ended = vec![
                (
                    "INST_EXIT_CODE",
                    exit_code.map_or(String::new(), |code| code.to_string()),
                ),
                ("INST_PLAYED", seconds.to_string()),
            ];
            let after = async {
                match hooks.run(&options.post_exit, ended, &lines).await {
                    Ok(Some(0)) => {}
                    Ok(code) => {
                        let text = format!("The command after the game ended with {code:?}");
                        lines.note(LogLevel::Warning, text).await;
                    }
                    Err(error) => lines.note(LogLevel::Error, format!("{error:#}")).await,
                }
            };
            // Asking again to stop is about this one.
            stops.mark_unchanged();
            tokio::select! {
                () = after => {}
                _ = stops.changed() => {}
            }
        }
        drop(lines);
        if tokio::time::timeout(LAST_LINES, &mut following)
            .await
            .is_err()
        {
            following.abort();
        }
        let launcher = self.clone();
        slot.farewell = Some(InstanceChange::Ended(GameEnd {
            exit_code,
            stopped,
            crash_report,
            seconds_played: seconds,
        }));
        drop(slot);
        let tidied = tokio::task::spawn_blocking(move || launcher.tidy()).await;
        if let Ok(Err(error)) = tidied {
            log::warn!("Couldn't delete what updates have replaced: {error:#}");
        }
    }
}

/// Waits for the game's end, and brings it about when asked to.
async fn wait(
    child: &mut Child,
    process: Process,
    stops: &mut watch::Receiver<Option<Stop>>,
) -> Option<i32> {
    let mut deadline = None;
    loop {
        let late = async {
            match deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };
        let how = tokio::select! {
            status = child.wait() => {
                return status
                    .inspect_err(|error| log::warn!("Lost track of a game: {error}"))
                    .ok()
                    .and_then(|status| status.code());
            }
            _ = stops.changed() => *stops.borrow_and_update(),
            () = late => Some(Stop::ByForce),
        };
        let Some(how) = how else {
            continue;
        };
        deadline = (how == Stop::Politely).then(|| tokio::time::Instant::now() + PATIENCE);
        let ending = tokio::task::spawn_blocking(move || process.end(how));
        // On Windows this takes a program of its own.
        let _ = ending.await;
    }
}

/// The newest report of a crash since `since`: the game's own, or Java's when
/// that itself crashed. Users show these to others, so Java's, which has the
/// whole command line, loses the access token first.
pub(super) fn crash_report(game_folder: &Path, since: SystemTime) -> Option<PathBuf> {
    let files = |folder: PathBuf| std::fs::read_dir(folder).into_iter().flatten().flatten();
    let reports = files(game_folder.join("crash-reports"));
    let of_java = files(game_folder.to_path_buf()).filter(|file| {
        let name = file.file_name();
        let name = name.to_string_lossy();
        name.starts_with("hs_err_pid") && name.ends_with(".log")
    });
    let written = reports.chain(of_java).filter_map(|file| {
        let written = file.metadata().ok()?.modified().ok()?;
        (written >= since).then(|| (written, file.path()))
    });
    let (_, path) = written.max()?;
    let is_javas = path.parent() == Some(game_folder);
    let hidden = if is_javas {
        forget_token(&path)
    } else {
        Ok(())
    };
    match hidden {
        Ok(()) => Some(path),
        Err(error) => {
            log::warn!("Not offering {}: {error}", path.display());
            None
        }
    }
}

/// What the token comes after in a command line: the option since 1.6, and what
/// older versions have in its place.
const BEFORE_TOKEN: [&str; 2] = ["--accessToken ", "token:"];
const HIDDEN: &str = "********";

fn forget_token(report: &Path) -> std::io::Result<()> {
    let written = std::fs::read(report)?;
    let text = String::from_utf8_lossy(&written);
    let without = BEFORE_TOKEN.iter().fold(text.to_string(), |text, before| {
        let mut parts = text.split(before);
        let mut without = parts.next().unwrap_or_default().to_string();
        for part in parts {
            let end = part.find(|c: char| c.is_whitespace() || c == ':');
            without.push_str(before);
            without.push_str(HIDDEN);
            without.push_str(&part[end.unwrap_or(part.len())..]);
        }
        without
    });
    if without == text {
        return Ok(());
    }
    quadrant_core::fs::write_file_atomically(report, without)
}
