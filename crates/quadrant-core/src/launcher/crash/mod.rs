//! What a crash most likely came from, read out of its report and its log.
//!
//! There are two kinds of answers. A [`Cause`] is something the game or Java
//! says in so many words, and it comes with what to do about it. A [`Suspect`]
//! is a mod that is named somewhere in the crash. That often is the reason but
//! never a proof, and whoever shows one has to say so.
//!
//! The texts are what mods and the game wrote. What comes out of them is only
//! shown, and a file to turn off is always one that is in the mods folder.

mod causes;
mod find;
mod jars;
mod signs;
mod suspects;
mod trace;

use std::{collections::BTreeMap, path::Path};

use regex::Regex;
use serde::Serialize;

use crate::models::LogLine;

pub use causes::{Cause, CauseKind, NextStep};
pub use suspects::{Evidence, Suspect};

/// The most suspects that are named. With more, none says anything.
const MAX_SUSPECTS: usize = 4;

/// What is known of a crash.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Explanation {
    /// What the game did, as its report says it: `Rendering overlay`.
    pub description: Option<String>,
    /// The exception that ended the game, with its message.
    pub exception: Option<String>,
    /// Those that explain the most first.
    pub causes: Vec<Cause>,
    /// The likeliest first.
    pub suspects: Vec<Suspect>,
    /// What the mods that the causes have by their ids are called, of those
    /// that are in the mods folder.
    pub names: BTreeMap<String, String>,
    /// Which jars there they are in.
    pub files: BTreeMap<String, String>,
}

impl Explanation {
    /// What the mod `id` is called, or the id when that isn't known.
    pub fn name_of<'a>(&'a self, id: &'a str) -> &'a str {
        self.names.get(id).map_or(id, String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Reads why a game crashed out of the report's lines, if there is a report,
/// and the lines of its log. `mods` is the folder the game loads its mods from.
/// This opens every jar in it, so it can take a moment.
pub fn explain(report: Option<&[LogLine]>, log: &[LogLine], mods: &Path) -> Explanation {
    let report: Option<Vec<&str>> = report.map(texts);
    let log = texts(log);
    let trace = trace::Trace::find(report.as_deref(), &log);
    let mut wanted: Vec<_> = trace
        .frames
        .iter()
        .filter_map(|frame| frame.file())
        .collect();
    wanted.dedup();
    let jars = jars::scan(mods, &wanted);

    let lines = report.iter().flatten().chain(&log).copied();
    let causes = find::causes(lines, &jars, trace.is_crash);
    let mut suspects = suspects::find(&trace, &jars);
    // A cause that names a mod says more about it than that it is named.
    suspects.retain(|suspect| {
        let is_explained = |cause: &Cause| cause.kind.mods().contains(&suspect.id.as_str());
        !causes.iter().any(is_explained)
    });
    suspects.truncate(MAX_SUSPECTS);
    let named = causes.iter().flat_map(|cause| cause.kind.mods());
    let (mut names, mut files) = (BTreeMap::new(), BTreeMap::new());
    for id in named {
        let mut in_jars = jars.iter();
        if let Some((jar, name)) = in_jars.find_map(|jar| Some((jar, jar.name_of(id)?))) {
            names.insert(id.to_string(), name.to_string());
            files.insert(id.to_string(), jar.file.clone());
        }
    }
    Explanation {
        names,
        files,
        description: trace.description,
        exception: trace.exception,
        causes,
        suspects,
    }
}

fn texts(lines: &[LogLine]) -> Vec<&str> {
    lines.iter().map(|line| line.text.as_str()).collect()
}

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

/// `text` as a line to quote.
fn quoted(text: &str) -> String {
    const MAX: usize = 300;
    let text = text.trim();
    match text.char_indices().nth(MAX) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests;
