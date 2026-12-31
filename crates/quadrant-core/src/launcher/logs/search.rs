//! Finding text and errors in a log.

use std::ops::Range;

use regex::{Regex, RegexBuilder};

use crate::models::{LogLevel, LogLine};

/// Which lines of a log to show, and what to mark in them.
#[derive(Debug, Clone, Default)]
pub struct Search {
    text: Option<Regex>,
    errors_only: bool,
}

impl Search {
    /// Looks for `text` in any letter case. Blank text is in every line.
    pub fn new(text: &str, errors_only: bool) -> Self {
        let text = text.trim();
        let find = || {
            RegexBuilder::new(&regex::escape(text))
                .case_insensitive(true)
                .build()
        };
        Self {
            // Escaped text can only be too long, and then no line has it.
            text: (!text.is_empty()).then(|| find().unwrap_or_else(|_| nothing())),
            errors_only,
        }
    }

    /// Whether every line passes.
    pub fn is_empty(&self) -> bool {
        self.text.is_none() && !self.errors_only
    }

    pub fn has_text(&self) -> bool {
        self.text.is_some()
    }

    /// Whether the line is to be shown. A stack trace counts as the error it
    /// belongs to.
    pub fn passes(&self, line: &LogLine) -> bool {
        let is_error = line.level == Some(LogLevel::Error);
        (is_error || !self.errors_only)
            && self
                .text
                .as_ref()
                .is_none_or(|text| text.is_match(&line.text))
    }

    /// Where the text is in `line`, in bytes.
    pub fn found_in<'a>(&'a self, line: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
        let text = self.text.iter();
        text.flat_map(move |text| text.find_iter(line).map(|found| found.range()))
    }
}

fn nothing() -> Regex {
    Regex::new(r"[^\s\S]").expect("a valid pattern")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(level: Option<LogLevel>, text: &str) -> LogLine {
        LogLine {
            level,
            text: text.to_string(),
        }
    }

    #[test]
    fn text_is_found_in_any_case_and_as_it_was_typed() {
        let search = Search::new(" iris.", false);
        let found: Vec<_> = search.found_in("net.Iris.gl IRIS. irish").collect();
        assert_eq!(found, [4..9, 12..17]);
        assert!(!search.passes(&line(None, "irish")));
        let search = Search::new("ГРА", false);
        assert!(search.passes(&line(None, "Нова гра")));
        assert!(Search::new(" ", false).is_empty());
        assert_eq!(Search::new("", false).found_in("a").count(), 0);
        assert!(!Search::new(&"x".repeat(3_000_000), false).passes(&line(None, "x")));
    }

    #[test]
    fn only_errors_pass_when_only_they_are_wanted() {
        let search = Search::new("a", true);
        assert!(search.passes(&line(Some(LogLevel::Error), "a")));
        assert!(!search.passes(&line(Some(LogLevel::Error), "b")));
        assert!(!search.passes(&line(Some(LogLevel::Warning), "a")));
        assert!(!search.passes(&line(None, "a")));
    }
}
