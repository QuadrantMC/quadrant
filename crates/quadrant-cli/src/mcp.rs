//! `quadrantmc mcp`: Quadrant for AI assistants, and which of them use it.

mod server;
mod tools;

use anyhow::{Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use quadrant_host::assistants::{Access, Assistant, Assistants};
use serde::Serialize;

use crate::{
    GlobalArgs, i18n,
    look::{Paint, table},
    output::{Output, Report},
};

#[derive(Debug, Subcommand)]
pub enum McpCommand {
    /// Show which AI assistants can use Quadrant.
    Status,
    /// Let AI assistants use Quadrant. They start it themselves from then on.
    Enable(Which),
    /// Take Quadrant away from AI assistants again.
    Disable(Which),
    /// Speak MCP on stdin and stdout, for the assistant that started this.
    Serve,
}

#[derive(Debug, Args)]
#[group(required = true)]
pub struct Which {
    #[arg(value_name = "ASSISTANT")]
    assistants: Vec<Named>,
    /// All that are on this computer.
    #[arg(long, conflicts_with = "assistants")]
    all: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Named {
    Claude,
    Codex,
    Opencode,
}

impl From<Named> for Assistant {
    fn from(named: Named) -> Self {
        match named {
            Named::Claude => Self::Claude,
            Named::Codex => Self::Codex,
            Named::Opencode => Self::OpenCode,
        }
    }
}

pub async fn run(command: McpCommand, global: GlobalArgs, out: &Output) -> Result<Report> {
    match command {
        McpCommand::Serve => {
            server::serve(global).await?;
            Ok(Report::streamed())
        }
        McpCommand::Status => status(&of_user(&global)?),
        McpCommand::Enable(which) => change(&of_user(&global)?, &which, true, out),
        McpCommand::Disable(which) => change(&of_user(&global)?, &which, false, out),
    }
}

/// The assistants of the user, which get a Quadrant with the options that this
/// command has.
fn of_user(global: &GlobalArgs) -> Result<Assistants> {
    let mut options = Vec::new();
    if let Some(folder) = &global.data_dir {
        let folder = std::path::absolute(folder)?;
        let folder = folder
            .to_str()
            .ok_or_else(|| anyhow!("--data-dir can't be written down"))?;
        options.extend(["--data-dir".to_string(), folder.to_string()]);
    }
    for (name, value) in [
        ("--api-url", &global.api_url),
        ("--keyring-service", &global.keyring_service),
    ] {
        if let Some(value) = value {
            options.extend([name.to_string(), value.clone()]);
        }
    }
    Assistants::of_user(&options)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Shown {
    assistant: &'static str,
    name: &'static str,
    is_found: bool,
    is_enabled: bool,
    file: std::path::PathBuf,
    command: Option<Vec<String>>,
    /// Why nobody can tell whether it is on.
    error: Option<String>,
}

fn status(assistants: &Assistants) -> Result<Report> {
    let shown = Assistant::ALL.map(|assistant| {
        let access = assistants.access(assistant);
        let (access, error) = match access {
            Ok(access) => (Some(access), None),
            Err(error) => (None, Some(i18n::describe(error))),
        };
        Shown {
            assistant: assistant.id(),
            name: assistant.title(),
            is_found: access != Some(Access::NotFound),
            is_enabled: matches!(access, Some(Access::On(_))),
            file: assistants.file(assistant),
            command: match access {
                Some(Access::On(command)) => Some(command),
                _ => None,
            },
            error,
        }
    });
    Report::new(&shown, |shown| {
        let rows: Vec<_> = shown
            .iter()
            .map(|it| {
                let state = match (it.is_found, it.is_enabled) {
                    _ if it.error.is_some() => Paint::Bad.on("unknown"),
                    (false, _) => Paint::Faint.on("not on this computer"),
                    (true, true) => Paint::Good.on("on"),
                    (true, false) => "off".to_string(),
                };
                let command = it.command.as_deref().unwrap_or_default().join(" ");
                [
                    it.assistant.to_string(),
                    it.name.to_string(),
                    state,
                    it.error.clone().unwrap_or(command),
                ]
            })
            .collect();
        table(["ID", "Assistant", "Quadrant", "Started with"], &rows)
    })
}

fn change(assistants: &Assistants, which: &Which, on: bool, out: &Output) -> Result<Report> {
    let asked: Vec<Assistant> = if which.all {
        let mut found = Vec::new();
        for assistant in Assistant::ALL {
            // One with a file that makes no sense is there, and `set` says so.
            if !matches!(assistants.access(assistant), Ok(Access::NotFound)) {
                found.push(assistant);
            }
        }
        found
    } else {
        which.assistants.iter().copied().map(Into::into).collect()
    };
    if asked.is_empty() {
        bail!("there is no Claude Code, Codex or opencode on this computer");
    }
    let mut changed = Vec::new();
    let mut failed = Vec::new();
    for assistant in asked {
        match assistants.set(assistant, on) {
            Ok(()) => changed.push(assistant.title()),
            Err(error) => {
                out.warn(i18n::describe(error));
                failed.push(assistant.title());
            }
        }
    }
    let failure = (!failed.is_empty()).then(|| anyhow!("couldn't change {}", failed.join(", ")));
    let names = changed.join(", ");
    let text = match (changed.is_empty(), on) {
        (true, _) => String::new(),
        (false, true) => format!("{names} can use Quadrant after a restart."),
        (false, false) => format!("{names} can't use Quadrant anymore after a restart."),
    };
    Ok(Report::message(text).failing_with(failure))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_are_those_on_this_computer() {
        let home = tempfile::tempdir().unwrap();
        let server = ["/opt/quadrantmc", "mcp", "serve"].map(str::to_string);
        let assistants = Assistants::in_home(home.path(), server.into());
        let all = Which {
            assistants: Vec::new(),
            all: true,
        };
        let out = Output::default();
        assert!(change(&assistants, &all, true, &out).is_err());

        std::fs::create_dir(home.path().join(".codex")).unwrap();
        let report = change(&assistants, &all, true, &out).unwrap();
        assert_eq!(
            report.rendered(false).unwrap().unwrap(),
            "Codex can use Quadrant after a restart."
        );
        let shown = status(&assistants).unwrap().rendered(false).unwrap();
        assert_eq!(
            shown.unwrap(),
            "claude\tClaude Code\tnot on this computer\t\n\
             codex\tCodex\ton\t/opt/quadrantmc mcp serve\n\
             opencode\topencode\tnot on this computer\t"
        );
    }
}
