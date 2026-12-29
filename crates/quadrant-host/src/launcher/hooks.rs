//! The commands that the user has run before the game starts and after it ended.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
};

use anyhow::Context as _;
use quadrant_core::{
    Result,
    launcher::{instance::Instance, options::StartOptions},
    models::LogLevel,
};
use tokio::process::Command;

use super::{output::Lines, process::on_its_own};

/// What the commands learn of the instance, under the names that other
/// launchers have for it, so that the same scripts work.
pub(super) struct Hooks {
    variables: Vec<(&'static str, String)>,
    folder: PathBuf,
}

impl Hooks {
    /// `folder` is the instance's, and `java` the program that runs its game.
    pub(super) fn new(instance: &Instance, folder: &Path, game_folder: &Path, java: &Path) -> Self {
        let text = |path: &Path| path.to_string_lossy().into_owned();
        Self {
            variables: vec![
                ("INST_NAME", instance.name.clone()),
                ("INST_ID", instance.id().to_string()),
                ("INST_DIR", text(folder)),
                ("INST_MC_DIR", text(game_folder)),
                ("INST_JAVA", text(java)),
            ],
            folder: game_folder.to_path_buf(),
        }
    }

    /// Runs `line` in the game's folder and waits for it. Returns its exit
    /// code, or `None` when a signal ended it. Dropping the future ends it.
    pub(super) async fn run(
        &self,
        line: &[String],
        options: &StartOptions,
        lines: &Lines,
    ) -> Result<Option<i32>> {
        let Some((program, arguments)) = line.split_first() else {
            return Ok(Some(0));
        };
        lines
            .note(LogLevel::Info, format!("Running {program}"))
            .await;
        let mut command = Command::new(program);
        on_its_own(&mut command);
        command
            .args(arguments)
            .envs(self.variables.iter().map(|(name, value)| (name, value)))
            .envs(
                options
                    .env
                    .iter()
                    .map(|variable| (&variable.name, &variable.value)),
            )
            .current_dir(&self.folder)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .with_context(|| format!("{program} can't be run"))?;
        // It may leave something behind that keeps the pipes open, so only the
        // command itself is waited for.
        if let Some(pipe) = child.stdout.take() {
            tokio::spawn(lines.clone().read(pipe, None));
        }
        if let Some(pipe) = child.stderr.take() {
            tokio::spawn(lines.clone().read(pipe, None));
        }
        Ok(child.wait().await?.code())
    }
}
