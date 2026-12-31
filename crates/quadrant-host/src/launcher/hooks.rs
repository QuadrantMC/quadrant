//! The commands that the user has run before the game starts and after it ended.

use std::{path::PathBuf, process::Stdio};

use anyhow::Context as _;
use quadrant_core::{
    Result,
    launcher::command::{GameCommand, Variables},
    models::{EnvVar, LogLevel},
};
use tokio::process::Command;

use super::{output::Lines, process::on_its_own};

/// What the commands learn of the game, which is what it learns itself.
pub(super) struct Hooks {
    variables: Variables,
    /// What the user set for the game.
    env: Vec<EnvVar>,
    folder: PathBuf,
}

impl Hooks {
    pub(super) fn new(command: &GameCommand, env: &[EnvVar]) -> Self {
        Self {
            variables: command.variables.clone(),
            env: env.to_vec(),
            folder: command.folder.clone(),
        }
    }

    /// Runs `line` in the game's folder and waits for it. It gets `more`
    /// besides what all commands do. Returns its exit code, or `None` when a
    /// signal ended it. Dropping the future ends it.
    pub(super) async fn run(
        &self,
        line: &[String],
        more: Vec<(&str, String)>,
        lines: &Lines,
    ) -> Result<Option<i32>> {
        let variables = self.variables.with(more);
        let line = variables.fill_command(line, &self.env);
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
            .envs(
                variables
                    .all()
                    .iter()
                    .chain(&self.env)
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
