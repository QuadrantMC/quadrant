//! Finding out from a terminal what a game does with its time.

use anyhow::Result;
use quadrant_host::launcher::{Launcher, Profiler};
use serde_json::json;

use crate::look::table;
use crate::output::{Report, date};

pub fn profiler(raw: &str) -> Result<Profiler, String> {
    let named = |profiler: &Profiler| profiler.name().eq_ignore_ascii_case(raw);
    let found = Profiler::ALL.into_iter().find(named);
    found.ok_or_else(|| "expected visualvm or jprofiler".to_string())
}

pub fn recordings(launcher: &Launcher, id: &str) -> Result<Report> {
    let recordings = launcher.recordings(id)?;
    let json: Vec<_> = recordings
        .iter()
        .map(|recorded| {
            json!({
                "path": recorded.path,
                "made": chrono::DateTime::<chrono::Utc>::from(recorded.made),
                "bytes": recorded.bytes,
            })
        })
        .collect();
    Report::new(&json, |_| {
        let rows = recordings.iter().map(|recorded| {
            [
                date(recorded.made.into()),
                format!("{} MB", recorded.bytes.div_ceil(1_000_000)),
                recorded.path.display().to_string(),
            ]
        });
        match recordings.is_empty() {
            true => "No recordings. `quadrantmc instance play --record` makes one.".to_string(),
            false => table(["Made", "Size", "Path"], &rows.collect::<Vec<_>>()),
        }
    })
}

pub async fn profile(launcher: &Launcher, id: &str, with: Profiler) -> Result<Report> {
    let port = launcher.profile(id, with).await?;
    let name = with.name();
    Report::new(&json!({"port": port}), |_| match port {
        Some(port) => {
            format!("The game waits for {name}: attach its window to localhost, port {port}.")
        }
        None => format!("{name} opens on the game."),
    })
}
