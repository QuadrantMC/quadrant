//! What a crash does. The desktop app catches a render error and offers to
//! reload (`ErrorBoundary.tsx`). Here a panic on GPUI's main thread ends the
//! process, so the panic hook writes `crash.log` in the data folder and
//! starts the app again, which then says that something went wrong. A crash
//! within a minute of such a restart stops there, with the fatal error
//! report, instead of restarting in a loop.

use std::{
    backtrace::Backtrace,
    ffi::OsString,
    panic,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use quadrant_host::app_paths::Launch;

use crate::console::Console;

/// Set on the restarted process: when the crash that restarted it happened,
/// in seconds since the Unix epoch.
const RESTARTED_AT: &str = "QUADRANT_NATIVE_RESTARTED_AT";
/// A crash this soon after a restart is taken as one the restart can't fix.
const LOOP_WINDOW: Duration = Duration::from_secs(60);
const LOG_NAME: &str = "crash.log";

/// This launch's restart marker: `Some` when a crash started it. Reads and
/// removes it, so processes this app starts don't inherit it. Call it in
/// `main` before any other thread starts.
pub fn take_restart_marker() -> Option<u64> {
    let restarted_at = std::env::var(RESTARTED_AT).ok()?.parse().ok();
    // SAFETY: called before other threads read or write the environment.
    unsafe { std::env::remove_var(RESTARTED_AT) };
    restarted_at
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recovery {
    Restart,
    GiveUp,
}

fn recovery(restarted_at: Option<u64>, now: u64) -> Recovery {
    match restarted_at {
        Some(at) if now.saturating_sub(at) < LOOP_WINDOW.as_secs() => Recovery::GiveUp,
        _ => Recovery::Restart,
    }
}

/// The arguments the restarted app gets: the same folders and switches, but
/// not the links, which this run already followed, nor `--autostart`, which
/// would hide the window the user was using.
fn restart_args(raw_args: &[OsString]) -> Vec<OsString> {
    let mut kept = Vec::new();
    let mut args = raw_args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--data-dir" | "--mc-folder" | "--api-url") => {
                kept.push(arg.clone());
                kept.extend(args.next().cloned());
            }
            Some("--noupdater" | "--debug" | "--log") => kept.push(arg.clone()),
            _ => {}
        }
    }
    kept
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Handles a panic on this thread, which must be the one GPUI runs on.
/// Panics on other threads (a failed tokio task) leave the app running, so
/// they only get the default report.
pub fn install(
    console: Console,
    data_dir: PathBuf,
    raw_args: &[OsString],
    restarted_at: Option<u64>,
) {
    let main_thread = thread::current().id();
    let args = restart_args(raw_args);
    let default = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        default(info);
        if thread::current().id() != main_thread {
            return;
        }
        let log = data_dir.join(LOG_NAME);
        let report = format!(
            "Quadrant-Native {} crashed: {info}\n\n{}",
            env!("CARGO_PKG_VERSION"),
            Backtrace::force_capture()
        );
        if let Err(error) = std::fs::write(&log, report) {
            eprintln!("Couldn't write {}: {error}", log.display());
        }
        let now = unix_now();
        match recovery(restarted_at, now) {
            Recovery::Restart => match restart(&args, now) {
                Ok(()) => std::process::exit(101),
                Err(error) => eprintln!("Couldn't restart after the crash: {error}"),
            },
            Recovery::GiveUp => console.fatal(&give_up_message(&info.to_string(), &log)),
        }
    }));
}

fn give_up_message(panic: &str, log: &Path) -> String {
    format!(
        "Quadrant-Native crashed again right after restarting: {panic}\n\nDetails are in {}",
        log.display()
    )
}

/// Starts this exe again as a handoff, so it takes the single instance
/// socket over once this process is gone instead of handing its launch back.
fn restart(args: &[OsString], now: u64) -> std::io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command.args(args).env(RESTARTED_AT, now.to_string());
    Launch::Handoff.mark(&mut command);
    command.spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_crash_restarts_unless_the_last_restart_was_a_minute_ago_or_less() {
        assert_eq!(recovery(None, 1_000), Recovery::Restart);
        assert_eq!(recovery(Some(1_000), 1_030), Recovery::GiveUp);
        assert_eq!(recovery(Some(1_000), 1_060), Recovery::Restart);
        // A clock that went back counts as soon.
        assert_eq!(recovery(Some(1_000), 900), Recovery::GiveUp);
    }

    #[test]
    fn a_restart_keeps_the_folders_and_switches_but_not_links_or_autostart() {
        let raw = os(&[
            "--autostart",
            "--data-dir",
            "/tmp/sandbox data",
            "quadrantnext://modpack?code=x",
            "--noupdater",
            "--mc-folder",
            "/tmp/mc",
            "--log",
        ]);
        assert_eq!(
            restart_args(&raw),
            os(&[
                "--data-dir",
                "/tmp/sandbox data",
                "--noupdater",
                "--mc-folder",
                "/tmp/mc",
                "--log",
            ])
        );
    }
}
