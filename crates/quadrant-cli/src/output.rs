use std::{
    fmt::{self, Display, Formatter},
    io::{IsTerminal, Write},
    sync::{Arc, Mutex, PoisonError},
    thread::JoinHandle,
};

use anyhow::{Error, Result, bail};
use chrono::{DateTime, Utc};
use quadrant_core::events::{HostEvent, ModProgress, ModStage, Progress};
#[cfg(feature = "launcher")]
use quadrant_core::{events::InstanceChange, models::Step};
use quadrant_host::QuadrantHost;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::{
    runtime::Handle,
    sync::{
        broadcast::{self, error::RecvError},
        oneshot,
    },
};

use crate::look::{self, Paint, render};

/// What a command produced: the value `--json` prints and the text a person
/// reads otherwise, plus the failure a command that partly succeeded still
/// exits with once that is printed.
pub struct Report {
    /// `None` for a command that printed its results as they came.
    json: Option<Value>,
    human: String,
    failure: Option<Error>,
}

impl Report {
    pub fn new<T: Serialize>(value: &T, human: impl FnOnce(&T) -> String) -> Result<Self> {
        Ok(Self {
            json: Some(serde_json::to_value(value)?),
            human: human(value),
            failure: None,
        })
    }

    /// Adds to what `--json` prints.
    pub fn with_data(mut self, add: impl FnOnce(&mut Value)) -> Self {
        if let Some(value) = &mut self.json {
            add(value);
        }
        self
    }

    /// A command with no result but what it says, which `--json` prints as
    /// `{"message": ...}`.
    pub fn message(text: impl Into<String>) -> Self {
        let human = text.into();
        Self {
            json: Some(json!({ "message": render(&human, false) })),
            human,
            failure: None,
        }
    }

    /// A command that streamed its output, so nothing is left to print, not
    /// even a message under `--json`.
    pub fn streamed() -> Self {
        Self {
            json: None,
            human: String::new(),
            failure: None,
        }
    }

    /// Prints the result, then fails the command with `failure` if there is one.
    pub fn failing_with(self, failure: Option<Error>) -> Self {
        Self { failure, ..self }
    }

    /// The result for who called the command from within this program, and why
    /// it failed if it did.
    pub fn into_result(self) -> (Value, Option<Error>) {
        (self.json.unwrap_or_default(), self.failure)
    }

    /// The text stdout gets, if any.
    pub fn rendered(&self, json: bool) -> Result<Option<String>> {
        Ok(if json {
            self.json
                .as_ref()
                .map(serde_json::to_string_pretty)
                .transpose()?
        } else {
            Some(for_stdout(self.human.trim_end_matches('\n')))
                .filter(|text| !text.trim().is_empty())
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Output {
    pub json: bool,
    pub quiet: bool,
    /// Keeps what would go to stderr for the one who asked, as `mcp serve` does.
    pub remarks: Option<Arc<Mutex<Vec<String>>>>,
}

impl Output {
    pub fn print(&self, report: Report) -> Result<()> {
        if let Some(text) = report.rendered(self.json)? {
            writeln!(std::io::stdout().lock(), "{text}")?;
        }
        match report.failure {
            Some(failure) => Err(failure),
            None => Ok(()),
        }
    }

    /// A side remark on stderr, so it never mixes into `--json` output.
    pub fn note(&self, text: impl Display) {
        if !self.quiet {
            self.say(&Paint::Faint.on(&text.to_string()));
        }
    }

    /// Something that failed while the command carried on. Unlike a note it
    /// shows under `--quiet`, since it is an error, not chatter.
    pub fn warn(&self, text: impl Display) {
        self.say(&format!("{} {text}", Paint::Careful.on("Warning:")));
    }

    fn say(&self, text: &str) {
        match &self.remarks {
            Some(remarks) => {
                let mut remarks = remarks.lock().unwrap_or_else(PoisonError::into_inner);
                remarks.push(render(text, false));
            }
            None => eprintln!("{}", for_stderr(text)),
        }
    }

    /// Shows the host's progress events on stderr until the returned guard is
    /// dropped, which waits for the ones sent before it.
    pub fn track_progress(&self, host: &QuadrantHost) -> ProgressLine {
        ProgressLine((!self.quiet).then(|| {
            let events = host.subscribe_events();
            let (stop, stopped) = oneshot::channel();
            let runtime = Handle::current();
            // A thread, because dropping the guard waits for it to end and
            // must not hold up the runtime that would run a task.
            let thread = std::thread::spawn(move || {
                let mut stderr = std::io::stderr();
                let interactive = stderr.is_terminal();
                runtime.block_on(show_progress(events, stopped, interactive, &mut stderr))
            });
            (stop, thread)
        }))
    }
}

pub struct ProgressLine(Option<(oneshot::Sender<()>, JoinHandle<()>)>);

impl Drop for ProgressLine {
    fn drop(&mut self) {
        if let Some((stop, thread)) = self.0.take() {
            drop(stop);
            let _ = thread.join();
        }
    }
}

/// Writes a line for each finished step, or on a terminal redraws one line for
/// every step, until `stopped` and nothing is left to show.
async fn show_progress(
    mut events: broadcast::Receiver<HostEvent>,
    mut stopped: oneshot::Receiver<()>,
    interactive: bool,
    out: &mut impl Write,
) {
    let mut drew = false;
    loop {
        let event = tokio::select! {
            // The events first, so the last one isn't lost to the stop that
            // follows it.
            biased;
            event = events.recv() => event,
            _ = &mut stopped => break,
        };
        let (label, progress) = match event.as_ref().map(progress_of) {
            Ok(Some(shown)) => shown,
            Ok(None) | Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => break,
        };
        // Progress that can't be shown is no reason to fail the command.
        if interactive {
            let percent = progress.percent();
            let line = format!("{} {percent:>3}%  {label}", look::bar(percent));
            let _ = write!(out, "\r{}\x1b[K", for_stderr(&line));
            drew = true;
        } else if progress.is_done() {
            let _ = writeln!(out, "{}: 100%", for_stderr(&label));
        }
    }
    // The bar makes room for the result.
    if drew {
        let _ = write!(out, "\r\x1b[K");
    }
}

/// What a progress event is about, and how far that is.
fn progress_of(event: &HostEvent) -> Option<(String, Progress)> {
    Some(match event {
        HostEvent::ModProgress(ModProgress {
            mod_id,
            stage,
            progress,
            ..
        }) => {
            let verb = match stage {
                ModStage::Download => "Downloading",
                ModStage::Install => "Installing",
            };
            (format!("{verb} {mod_id}"), *progress)
        }
        HostEvent::ModpackDownloadProgress { progress, .. } => {
            ("Downloading modpack".to_string(), *progress)
        }
        HostEvent::ExportProgress(progress) => ("Exporting".to_string(), *progress),
        #[cfg(feature = "launcher")]
        HostEvent::GameImport(import) => (format!("Copying {}", import.name), import.progress()),
        #[cfg(feature = "launcher")]
        HostEvent::Instance(event) => return install_progress(&event.change),
        _ => return None,
    })
}

#[cfg(feature = "launcher")]
fn install_progress(change: &InstanceChange) -> Option<(String, Progress)> {
    let InstanceChange::Installing(progress) = change else {
        return None;
    };
    let label = match progress.step {
        Step::Version => "Looking up the version",
        Step::Loader => "Installing the mod loader",
        Step::Game => "Downloading Minecraft",
        Step::Assets => "Downloading sounds and languages",
        Step::Java => "Downloading Java",
        Step::Graphics => "Downloading Zink",
        Step::Backup => "Backing up worlds",
    };
    let transfer = progress.transfer;
    // With no files, nothing is missing, or it isn't known yet what is.
    (transfer.files > 0).then(|| (label.to_string(), transfer.progress()))
}

/// Text as stderr shows it.
pub fn for_stderr(text: &str) -> String {
    render(text, look::on_stderr().color)
}

/// Text as stdout shows it.
pub fn for_stdout(text: &str) -> String {
    render(text, look::on_stdout().color)
}

/// Why a command did nothing: only a person can answer what it asks.
#[derive(Debug)]
pub struct Unconfirmed(pub String);

impl Display for Unconfirmed {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{} Pass --yes to confirm.", self.0)
    }
}

impl std::error::Error for Unconfirmed {}

tokio::task_local! {
    /// Told when whoever asked for a command takes that back.
    pub static TAKEN_BACK: Arc<tokio::sync::Notify>;
}

/// Waits for Ctrl+C, or for an assistant to take a call back.
pub async fn interrupted() -> std::io::Result<()> {
    match TAKEN_BACK.try_with(Arc::clone) {
        Ok(taken_back) => {
            taken_back.notified().await;
            Ok(())
        }
        Err(_) => tokio::signal::ctrl_c().await,
    }
}

pub fn date(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M UTC").to_string()
}

/// Asks before something that cannot be undone. `--yes` answers for the user,
/// and without a terminal to ask on the answer is no.
pub fn confirm(question: &str, yes: bool) -> Result<()> {
    if yes {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        return Err(Unconfirmed(question.to_string()).into());
    }
    let question = format!("{question} {} ", Paint::Faint.on("[y/N]"));
    eprint!("{}", for_stderr(&question));
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    match answer.trim().to_lowercase().as_str() {
        "y" | "yes" => Ok(()),
        _ => bail!("Cancelled."),
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::events::Progress;

    use super::*;

    #[test]
    fn progress_names_the_mod_and_its_stage() {
        let of_mod = |stage, progress| {
            progress_of(&HostEvent::ModProgress(ModProgress {
                mod_id: "sodium".to_string(),
                modpack: Some("Alpha".to_string()),
                stage,
                progress,
            }))
        };
        let shown = |text: &str, progress| Some((text.to_string(), progress));
        let half = Progress::new(0.5);
        assert_eq!(
            of_mod(ModStage::Download, half),
            shown("Downloading sodium", half)
        );
        assert_eq!(
            of_mod(ModStage::Install, Progress::DONE),
            shown("Installing sodium", Progress::DONE)
        );
        assert_eq!(progress_of(&HostEvent::AccountChanged), None);
    }

    #[tokio::test]
    async fn progress_sent_before_the_stop_is_still_shown() {
        let bars = format!(
            "\r{}{}  50%  Exporting\x1b[K\r{} 100%  Exporting\x1b[K\r\x1b[K",
            "━".repeat(12),
            "─".repeat(12),
            "━".repeat(24)
        );
        for (interactive, shown) in [(false, "Exporting: 100%\n"), (true, &bars)] {
            let (events, receiver) = broadcast::channel(4);
            let (stop, stopped) = oneshot::channel();
            for progress in [Progress::new(0.5), Progress::DONE] {
                events.send(HostEvent::ExportProgress(progress)).unwrap();
            }
            drop(stop);
            let mut out = Vec::new();
            show_progress(receiver, stopped, interactive, &mut out).await;
            assert_eq!(String::from_utf8(out).unwrap(), shown);
        }
    }

    #[test]
    fn json_prints_an_object_for_a_message_and_nothing_after_a_stream() {
        let message = Report::message("Done.");
        assert_eq!(
            message.rendered(true).unwrap().as_deref(),
            Some("{\n  \"message\": \"Done.\"\n}")
        );
        assert_eq!(message.rendered(false).unwrap().as_deref(), Some("Done."));
        assert_eq!(Report::streamed().rendered(true).unwrap(), None);
        assert_eq!(Report::streamed().rendered(false).unwrap(), None);
    }

    #[test]
    fn a_report_loses_control_characters() {
        let report = Report::message("Install \x1b[2K\x1b[1AOK?");
        assert_eq!(
            report.rendered(false).unwrap().as_deref(),
            Some("Install [2K[1AOK?")
        );
    }

    #[test]
    fn a_partly_failed_report_prints_then_fails() {
        let out = Output::default();
        let report =
            Report::message("").failing_with(Some(anyhow::anyhow!("couldn't check 1 mod")));
        assert_eq!(
            out.print(report).unwrap_err().to_string(),
            "couldn't check 1 mod"
        );
        assert!(out.print(Report::message("")).is_ok());
    }

    /// Told before anybody waits, it still counts.
    #[tokio::test]
    async fn a_call_that_was_taken_back_stops_what_waits_for_it() {
        let taken_back = Arc::new(tokio::sync::Notify::new());
        taken_back.notify_one();
        TAKEN_BACK.scope(taken_back, interrupted()).await.unwrap();
    }
}
