//! What a game prints: read from its pipes, freed of the player's access token,
//! and kept in memory and in the file `run/output.log`.

use std::{
    collections::VecDeque,
    fs::{File, Metadata},
    io::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use chrono::{DateTime, Utc};
use quadrant_core::{
    Result,
    events::InstanceChange,
    launcher::{command::GameCommand, log_config, logs},
    models::{LogLevel, LogLine},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt as _},
    sync::mpsc,
    task::JoinHandle,
};

use super::{Launcher, lock};

/// How many lines are kept in memory, and read back from the file.
const KEPT: usize = 5000;
/// How big the file gets before it becomes the old one, of which there is one.
const MAX_FILE: u64 = 8 * 1024 * 1024;
/// How often the lines since the last time are told of.
const EVERY: Duration = Duration::from_millis(100);
/// More of a line than anybody reads.
const MAX_LINE: usize = 64 * 1024;
/// Longer than any access token. This much of a line that is cut goes too,
/// since a part of the token could be at the cut, which nothing would find.
const MARGIN: usize = 8 * 1024;

pub(super) fn path(run_folder: &Path) -> PathBuf {
    run_folder.join("output.log")
}

fn old_path(run_folder: &Path) -> PathBuf {
    run_folder.join("output.old.log")
}

/// What one start of an instance printed.
pub(super) struct Output {
    folder: PathBuf,
    kept: Mutex<Kept>,
}

struct Kept {
    lines: VecDeque<LogLine>,
    file: Option<File>,
    written: u64,
}

impl Output {
    /// Replaces what an earlier start left.
    pub(super) fn create(run_folder: &Path) -> Result<Self> {
        std::fs::create_dir_all(run_folder)?;
        // The new file's age says when this start began.
        for old in [old_path(run_folder), path(run_folder)] {
            let _ = std::fs::remove_file(old);
        }
        Ok(Self {
            kept: Mutex::new(Kept {
                lines: VecDeque::new(),
                file: Some(File::create(path(run_folder))?),
                written: 0,
            }),
            folder: run_folder.to_path_buf(),
        })
    }

    pub(super) fn lines(&self) -> Vec<LogLine> {
        lock(&self.kept).lines.iter().cloned().collect()
    }

    fn add(&self, lines: &[LogLine]) {
        let mut kept = lock(&self.kept);
        kept.lines.extend(lines.iter().cloned());
        let extra = kept.lines.len().saturating_sub(KEPT);
        kept.lines.drain(..extra);

        let text: String = lines
            .iter()
            .flat_map(|line| [line.text.as_str(), "\n"])
            .collect();
        kept.written += text.len() as u64;
        // The file is only for later, so the game goes on without it.
        if let Some(file) = &mut kept.file
            && let Err(error) = file.write_all(text.as_bytes())
        {
            log::warn!("Couldn't write the game's output: {error}");
            kept.file = None;
        }
        if kept.written > MAX_FILE && kept.file.take().is_some() {
            kept.written = 0;
            kept.file = std::fs::rename(path(&self.folder), old_path(&self.folder))
                .and_then(|()| File::create(path(&self.folder)))
                .inspect_err(|error| log::warn!("Couldn't start another file: {error}"))
                .ok();
        }
    }
}

/// All of what the last start left in its files.
pub(super) fn read_all(run_folder: &Path) -> Result<Vec<LogLine>> {
    // This one is only there after 8 MB.
    let mut lines = logs::read(&old_path(run_folder)).unwrap_or_default();
    lines.extend(logs::read(&path(run_folder))?);
    Ok(lines)
}

/// When the last start began to print, where the file system knows it, and how
/// much it printed.
pub(super) fn begun_and_size(run_folder: &Path) -> (Option<DateTime<Utc>>, u64) {
    let files = [old_path(run_folder), path(run_folder)].map(|path| path.metadata().ok());
    let created = |file: &Metadata| file.created().ok().map(DateTime::from);
    let begun = files.iter().flatten().next().and_then(created);
    let size = files.iter().flatten().map(Metadata::len).sum();
    (begun, size)
}

/// The end of what the last start left in its files.
pub(super) fn read_kept(run_folder: &Path) -> Vec<LogLine> {
    let mut lines = read_all(run_folder).unwrap_or_default();
    let extra = lines.len().saturating_sub(KEPT);
    lines.drain(..extra);
    lines
}

/// Hands lines on to the [`Output`] and to whoever listens. When it can't keep
/// up, the game waits for it, as it would for a slow terminal.
#[derive(Clone)]
pub(super) struct Lines(mpsc::Sender<LogLine>);

impl Lines {
    /// They are followed until every copy of this is gone.
    pub(super) fn follow(
        launcher: Launcher,
        id: String,
        output: Arc<Output>,
    ) -> (Self, JoinHandle<()>) {
        let (send, mut lines) = mpsc::channel(4096);
        let following = tokio::spawn(async move {
            let mut new = Vec::new();
            while lines.recv_many(&mut new, 4096).await > 0 {
                output.add(&new);
                let printed = std::mem::take(&mut new).into();
                launcher.tell(&id, InstanceChange::Printed(printed));
                tokio::time::sleep(EVERY).await;
            }
            // Windows doesn't let the next start replace an open file.
            lock(&output.kept).file = None;
        });
        (Self(send), following)
    }

    async fn send(&self, line: LogLine) {
        // It only fails after nobody follows them anymore.
        let _ = self.0.send(line).await;
    }

    /// Something that Quadrant says between the game's own lines.
    pub(super) async fn note(&self, level: LogLevel, text: impl std::fmt::Display) {
        let text = format!("[Quadrant] {text}");
        self.send(LogLine {
            level: Some(level),
            text,
        })
        .await;
    }

    /// Reads what a program prints until it closes the pipe. With `game` it is
    /// the game, whose log has to be read out of it.
    pub(super) async fn read(self, pipe: impl AsyncRead + Unpin, game: Option<Arc<GameCommand>>) {
        let mut reader = log_config::LogReader::default();
        let mut pipe = Splitter::new(pipe);
        while let Some(line) = pipe.next().await {
            let Some(game) = &game else {
                let text = line.trim_end_matches('\r').to_string();
                self.send(LogLine { level: None, text }).await;
                continue;
            };
            // Before the reader, which keeps the start of a message.
            for line in reader.read(&game.redact(&line)) {
                self.send(line).await;
            }
        }
        for line in reader.finish() {
            self.send(line).await;
        }
    }
}

/// The lines in a pipe, however long they are.
struct Splitter<P> {
    pipe: P,
    line: Vec<u8>,
    buffer: Vec<u8>,
    at: usize,
}

impl<P: AsyncRead + Unpin> Splitter<P> {
    fn new(pipe: P) -> Self {
        Self {
            pipe,
            line: Vec::new(),
            buffer: Vec::new(),
            at: 0,
        }
    }

    async fn next(&mut self) -> Option<String> {
        loop {
            let rest = &self.buffer[self.at..];
            let end = rest.iter().position(|byte| *byte == b'\n');
            let part = &rest[..end.unwrap_or(rest.len())];
            let room = MAX_LINE.saturating_sub(self.line.len());
            self.line.extend_from_slice(&part[..part.len().min(room)]);
            self.at += part.len();
            if end.is_some() {
                self.at += 1;
                return Some(self.take());
            }
            self.buffer.resize(16 * 1024, 0);
            let read = self.pipe.read(&mut self.buffer).await.unwrap_or(0);
            self.buffer.truncate(read);
            self.at = 0;
            if read == 0 {
                return (!self.line.is_empty()).then(|| self.take());
            }
        }
    }

    fn take(&mut self) -> String {
        let mut line = std::mem::take(&mut self.line);
        if line.len() == MAX_LINE {
            line.truncate(MAX_LINE - MARGIN);
            line.extend_from_slice("…".as_bytes());
        }
        String::from_utf8_lossy(&line).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> LogLine {
        LogLine {
            level: None,
            text: text.to_string(),
        }
    }

    #[tokio::test]
    async fn lines_are_split_and_long_ones_lose_their_end() {
        let long = "x".repeat(MAX_LINE * 2);
        let printed = format!("one\r\n\ntwo {long}\nthree");
        let mut lines = Splitter::new(printed.as_bytes());
        assert_eq!(lines.next().await.as_deref(), Some("one\r"));
        assert_eq!(lines.next().await.as_deref(), Some(""));
        let cut = lines.next().await.unwrap();
        assert!(cut.starts_with("two xx") && cut.ends_with("x…"));
        assert!(cut.len() < MAX_LINE - MARGIN + 4);
        assert_eq!(lines.next().await.as_deref(), Some("three"));
        assert_eq!(lines.next().await, None);
    }

    #[test]
    fn the_files_have_the_last_lines_and_dont_grow_forever() {
        let dir = tempfile::tempdir().unwrap();
        let output = Output::create(dir.path()).unwrap();
        let text = "y".repeat(100);
        for number in 0..100 {
            let lines: Vec<_> = (0..2000)
                .map(|at| line(&format!("{} {text}", number * 2000 + at)))
                .collect();
            output.add(&lines);
        }
        let kept = read_kept(dir.path());
        assert_eq!(kept.len(), KEPT);
        assert_eq!(kept, output.lines());
        assert!(kept[KEPT - 1].text.starts_with("199999 "));
        for path in [path(dir.path()), old_path(dir.path())] {
            assert!(path.metadata().unwrap().len() < MAX_FILE * 2);
        }
        Output::create(dir.path()).unwrap();
        assert!(read_kept(dir.path()).is_empty());
    }
}
