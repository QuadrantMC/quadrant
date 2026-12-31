//! Finding out what a game does with its time: the recordings that Java makes
//! of a start, and other people's programs opened on a game that runs.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use anyhow::anyhow;
use quadrant_core::{
    Result,
    error::ErrorCode,
    launcher::{
        command::GameCommand,
        java,
        recording::{self, Recorded, Recording, recordings},
    },
    models::LogLevel,
    ports::SettingsStore as _,
    settings::{LAUNCHER_JPROFILER, LAUNCHER_VISUALVM, Setting},
};
use serde::Serialize;
use tokio::process::Command;

use super::{Launcher, output::Lines, process::on_its_own, record::Record};

/// Where JProfiler's window finds the game.
const PORT: u16 = 42042;

/// A program that looks into a running Java. The user says where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Profiler {
    VisualVm,
    JProfiler,
}

impl Profiler {
    pub const ALL: [Self; 2] = [Self::VisualVm, Self::JProfiler];

    /// The program's own name.
    pub fn name(self) -> &'static str {
        match self {
            Self::VisualVm => "VisualVM",
            Self::JProfiler => "JProfiler",
        }
    }

    /// Which setting says where it is.
    pub fn setting(self) -> &'static Setting<Option<String>> {
        match self {
            Self::VisualVm => &LAUNCHER_VISUALVM,
            Self::JProfiler => &LAUNCHER_JPROFILER,
        }
    }

    /// Whether it can be opened from what the user chose.
    pub fn is_at(self, chosen: &Path) -> bool {
        self.program(chosen).is_some()
    }

    /// The program to run, from what the user chose: itself, its folder, or an
    /// app on macOS.
    fn program(self, chosen: &Path) -> Option<PathBuf> {
        let names: &[&str] = match (self, cfg!(windows)) {
            (Self::VisualVm, true) => &["bin/visualvm.exe"],
            (Self::VisualVm, false) => &["bin/visualvm", "Contents/MacOS/visualvm"],
            (Self::JProfiler, true) => &["bin/jpenable.exe"],
            (Self::JProfiler, false) => &["bin/jpenable", "Contents/Resources/app/bin/jpenable"],
        };
        if self == Self::VisualVm && chosen.is_file() {
            return Some(chosen.to_path_buf());
        }
        let programs = names.iter().map(|name| chosen.join(name));
        programs.into_iter().find(|program| program.is_file())
    }

    fn arguments(self, process: u32) -> Vec<String> {
        let process = process.to_string();
        match self {
            Self::VisualVm => vec!["--openpid".to_string(), process],
            Self::JProfiler => ["-d", &process, "--gui", "-p", &PORT.to_string()]
                .map(ToString::to_string)
                .to_vec(),
        }
    }

    /// How long a failure can take to show. VisualVM stays open itself.
    fn patience(self) -> Duration {
        match self {
            Self::VisualVm => Duration::from_secs(3),
            Self::JProfiler => Duration::from_secs(30),
        }
    }
}

impl Launcher {
    /// The recordings of the instance's starts, the newest first.
    pub fn recordings(&self, id: &str) -> Result<Vec<Recorded>> {
        Ok(recordings(&self.inner.instances.run_folder(id)?))
    }

    /// Deletes one of [`Self::recordings`] for good.
    pub fn delete_recording(&self, id: &str, recording: &Path) -> Result<()> {
        recording::delete_recording(&self.inner.instances.run_folder(id)?, recording)
    }

    /// The programs that the user has said where to find.
    pub fn profilers(&self) -> Result<Vec<Profiler>> {
        let mut known = Vec::new();
        for profiler in Profiler::ALL {
            if self.chosen_profiler(profiler)?.is_some() {
                known.push(profiler);
            }
        }
        Ok(known)
    }

    fn chosen_profiler(&self, profiler: Profiler) -> Result<Option<PathBuf>> {
        let chosen = profiler.setting().read(&self.inner.config.entries()?);
        Ok(chosen.filter(|path| !path.is_empty()).map(PathBuf::from))
    }

    /// Opens `profiler` on the instance's running game. Returns the port that
    /// the user has to connect the window of JProfiler to.
    pub async fn profile(&self, id: &str, profiler: Profiler) -> Result<Option<u16>> {
        let missing = || anyhow!("{} isn't there", profiler.name());
        let chosen = self.chosen_profiler(profiler)?;
        let program = chosen
            .and_then(|chosen| profiler.program(&chosen))
            .ok_or_else(|| missing().context(ErrorCode::ProfilerMissing))?;
        let record = Record::read(&self.inner.instances.run_folder(id)?);
        let java = record
            .filter(Record::is_running)
            .and_then(|record| record.process.java())
            .ok_or(ErrorCode::GameNotRunning)?;

        let failed = |why: String| anyhow!(why).context(ErrorCode::ProfilerFailed);
        let mut command = Command::new(&program);
        on_its_own(&mut command);
        java::forget_leftovers(command.as_std_mut());
        let mut child = command
            .args(profiler.arguments(java))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| failed(format!("{}: {error}", program.display())))?;
        match tokio::time::timeout(profiler.patience(), child.wait()).await {
            Ok(status) if !status.as_ref().is_ok_and(|status| status.success()) => Err(failed(
                format!("{} ended with {status:?}", program.display()),
            )),
            _ => Ok((profiler == Profiler::JProfiler).then_some(PORT)),
        }
    }
}

/// Takes the access token out of what Java recorded, and says where it is.
pub(super) async fn finish(recording: Recording, command: Arc<GameCommand>, lines: &Lines) {
    let path = recording.path.clone();
    let hidden = tokio::task::spawn_blocking(move || command.hide_token_in(&recording)).await;
    let (level, text) = match hidden.map_err(Into::into).flatten() {
        Ok(true) => (
            LogLevel::Info,
            format!("The recording is {}", path.display()),
        ),
        Ok(false) => (LogLevel::Warning, "Java left no recording".to_string()),
        Err(error) => (
            LogLevel::Error,
            format!(
                "{} may have your access token in it, so don't pass it on: {error:#}",
                path.display()
            ),
        ),
    };
    lines.note(level, text).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profiler_is_found_by_its_folder_or_itself() {
        let dir = tempfile::tempdir().unwrap();
        let end = if cfg!(windows) { ".exe" } else { "" };
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        for profiler in Profiler::ALL {
            assert_eq!(profiler.program(dir.path()), None);
        }
        let visualvm = dir.path().join("bin").join(format!("visualvm{end}"));
        let jpenable = dir.path().join("bin").join(format!("jpenable{end}"));
        std::fs::write(&visualvm, "").unwrap();
        std::fs::write(&jpenable, "").unwrap();
        assert_eq!(
            Profiler::VisualVm.program(dir.path()),
            Some(visualvm.clone())
        );
        assert_eq!(Profiler::VisualVm.program(&visualvm), Some(visualvm));
        assert_eq!(Profiler::JProfiler.program(dir.path()), Some(jpenable));
        assert!(Profiler::JProfiler.is_at(dir.path()));
        assert!(!Profiler::JProfiler.is_at(&dir.path().join("bin")));
    }
}
