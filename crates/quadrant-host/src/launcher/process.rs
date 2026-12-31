//! The game's process, and only that one and what it started: finding it again
//! and ending it.

use std::ffi::OsString;

use quadrant_core::launcher::command::is_quadrants;
use serde::{Deserialize, Serialize};
use sysinfo::{Pid, Process as Sys, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};

use super::Stop;

/// A process that can be told from a later one with the same number.
/// The default is one that never runs.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Process {
    id: u32,
    /// In seconds since 1970.
    started: u64,
}

/// The system works the time of the start out from its clock, which can be
/// set meanwhile.
const TOLERANCE: u64 = 2;

impl Process {
    /// `None` when there is no such process.
    pub(super) fn of(id: u32) -> Option<Self> {
        let pid = Pid::from_u32(id);
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            ProcessRefreshKind::new(),
        );
        let process = system.process(pid)?;
        let has_ended = matches!(
            process.status(),
            ProcessStatus::Zombie | ProcessStatus::Dead
        );
        (!has_ended).then(|| Self {
            id,
            started: process.start_time(),
        })
    }

    pub(super) fn is_running(self) -> bool {
        Self::of(self.id).is_some_and(|now| now.started.abs_diff(self.started) <= TOLERANCE)
    }

    /// The number of the Java in it: itself, or what a wrapper has started.
    pub(super) fn java(self) -> Option<u32> {
        let mut system = System::new();
        system.refresh_processes_specifics(ProcessesToUpdate::All, ProcessRefreshKind::new());
        let is_java = |process: &Sys| {
            let name = process.name().to_string_lossy().to_ascii_lowercase();
            matches!(&*name, "java" | "java.exe" | "javaw.exe")
        };
        let mut looked_at = vec![Pid::from_u32(self.id)];
        let mut next = 0;
        while let Some(pid) = looked_at.get(next).copied() {
            next += 1;
            if system.process(pid).is_some_and(is_java) {
                return Some(pid.as_u32());
            }
            let children = system.processes().iter().filter(|(child, process)| {
                process.parent() == Some(pid) && !looked_at.contains(child)
            });
            let children: Vec<_> = children.map(|(child, _)| *child).collect();
            looked_at.extend(children);
        }
        None
    }

    /// Ends it and what it started. It has to be a process that
    /// [`on_its_own`] was used for.
    pub(super) fn end(self, how: Stop) {
        if !self.is_running() {
            return;
        }
        if let Err(error) = end(self.id, how) {
            log::warn!("Couldn't end the process {}: {error}", self.id);
        }
    }
}

/// The game leads a group of its own, which [`on_its_own`] saw to.
#[cfg(unix)]
fn end(id: u32, how: Stop) -> std::io::Result<()> {
    use rustix::process::{Pid, Signal, kill_process_group};
    let signal = match how {
        Stop::Politely => Signal::TERM,
        Stop::ByForce => Signal::KILL,
    };
    // 1 and 0 would mean everybody.
    let group = i32::try_from(id).ok().filter(|id| *id > 1);
    let group = group.and_then(Pid::from_raw);
    let group = group.ok_or(std::io::ErrorKind::InvalidInput)?;
    Ok(kill_process_group(group, signal)?)
}

/// `taskkill` closes the windows of the process and of its children, and with
/// `/F` ends them all.
#[cfg(windows)]
fn end(id: u32, how: Stop) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt as _;
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let program = std::path::Path::new(&root)
        .join("System32")
        .join("taskkill.exe");
    let mut command = std::process::Command::new(program);
    command.args(["/PID", &id.to_string(), "/T"]);
    if how == Stop::ByForce {
        command.arg("/F");
    }
    command.creation_flags(CREATE_NO_WINDOW);
    command.output().map(drop)
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// Starts `command` so that nothing that ends Quadrant ends it too, such as
/// Ctrl+C in the terminal, without a console window, and without what is only
/// Quadrant's in the environment. Call it before setting variables.
pub(super) fn on_its_own(command: &mut tokio::process::Command) {
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    command.stdin(std::process::Stdio::null());
    let app_image = std::env::var("APPDIR").ok();
    for (name, value) in std::env::vars_os() {
        match for_the_game(&name, &value, app_image.as_deref()) {
            Kept::Same => {}
            Kept::Changed(value) => {
                command.env(&name, value);
            }
            Kept::Not => {
                command.env_remove(&name);
            }
        }
    }
}

/// Lets `command` print when nobody reads that any more, since the pipes break
/// when Quadrant closes. Java copes by itself, but a wrapper around it would be
/// killed by the first line it prints then.
pub(super) fn outlives_its_reader(command: &mut tokio::process::Command) {
    #[cfg(unix)]
    // SAFETY: `signal` is one of the few functions that may be called between
    // `fork` and `exec`. The program inherits that the signal is ignored.
    unsafe {
        command.pre_exec(|| match libc::signal(libc::SIGPIPE, libc::SIG_IGN) {
            libc::SIG_ERR => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    #[cfg(not(unix))]
    let _ = command;
}

#[derive(Debug, PartialEq, Eq)]
enum Kept {
    Same,
    Changed(String),
    Not,
}

/// Mods are other people's programs and don't need Quadrant's own variables,
/// which can have secrets in a developer's terminal. And an AppImage puts its
/// own libraries first, with which the game doesn't start.
fn for_the_game(name: &OsString, value: &OsString, app_image: Option<&str>) -> Kept {
    let name = name.to_string_lossy();
    if is_quadrants(&name) {
        return Kept::Not;
    }
    let Some(app_image) = app_image.filter(|folder| folder.len() > 1) else {
        return Kept::Same;
    };
    if matches!(&*name, "APPDIR" | "APPIMAGE" | "ARGV0" | "OWD") {
        return Kept::Not;
    }
    let Some(value) = value.to_str().filter(|value| value.contains(app_image)) else {
        return Kept::Same;
    };
    let kept: Vec<_> = value
        .split(':')
        .filter(|path| !path.starts_with(app_image))
        .collect();
    if kept.iter().all(|path| path.is_empty()) {
        Kept::Not
    } else {
        Kept::Changed(kept.join(":"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_is_told_from_a_later_one_with_its_number() {
        let own = Process::of(std::process::id()).unwrap();
        assert!(own.is_running());
        let earlier = Process {
            started: own.started - 60,
            ..own
        };
        assert!(!earlier.is_running());
    }

    #[test]
    fn the_game_gets_nothing_that_is_only_quadrants() {
        let kept = |name: &str, value: &str| {
            for_the_game(&name.into(), &value.into(), Some("/tmp/.mount_Q"))
        };
        assert_eq!(kept("QUADRANT_API_KEY", "secret"), Kept::Not);
        assert_eq!(kept("HOME", "/home/alex"), Kept::Same);
        assert_eq!(kept("APPDIR", "/tmp/.mount_Q"), Kept::Not);
        assert_eq!(kept("LD_LIBRARY_PATH", "/tmp/.mount_Q/usr/lib"), Kept::Not);
        assert_eq!(
            kept("PATH", "/tmp/.mount_Q/usr/bin:/usr/bin:/bin"),
            Kept::Changed("/usr/bin:/bin".to_string())
        );
        let outside = for_the_game(&"APPDIR".into(), &"/x".into(), None);
        assert_eq!(outside, Kept::Same);
    }
}
