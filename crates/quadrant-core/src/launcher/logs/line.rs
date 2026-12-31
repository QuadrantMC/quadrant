//! The lines of a log that was written into a file.

use std::sync::LazyLock;

use chrono::NaiveTime;
use regex::Regex;

use crate::models::{LogLevel, LogLine};

/// How a message starts. Forge puts the day before the time, in the language of
/// the system, and 1.6 had the level alone after both:
/// `[12:01:07] [Render thread/INFO]: `, `[31Dec2026 12:01:07.123] [main/WARN] [forge/]: `
/// and `2013-07-01 12:01:07 [SEVERE] `.
static HEAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:\[(?:[^\]\s]+ )?(\d{2}:\d{2}:\d{2})(?:[.,]\d+)?\] \[[^\]]*/([A-Z]+)\]",
        r"|\d{4}-\d{2}-\d{2} (\d{2}:\d{2}:\d{2}) \[([A-Z]+)\] )"
    ))
    .expect("a valid pattern")
});

/// What Java prints below a message that comes with an exception.
static EXCEPTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:Caused by: |Suppressed: |(?:[\w$]+\.)+[\w$]*(?:Exception|Error|Throwable)\b)")
        .expect("a valid pattern")
});

/// When a message was logged and how bad it is, if `line` starts one.
pub(super) fn head(line: &str) -> Option<(NaiveTime, LogLevel)> {
    let head = HEAD.captures(line)?;
    let time = head.get(1).or(head.get(3))?.as_str();
    let level = match head.get(2).or(head.get(4))?.as_str() {
        "SEVERE" => LogLevel::Error,
        "WARNING" => LogLevel::Warning,
        level => LogLevel::parse(level),
    };
    Some((time.parse().ok()?, level))
}

/// The lines of `text` with the level of the message each belongs to. An
/// access token in one is hidden.
pub fn lines(text: &str) -> Vec<LogLine> {
    let mut current = None;
    text.lines()
        .map(|line| {
            let line = line.trim_end_matches('\r');
            if let Some((_, level)) = head(line) {
                current = Some(level);
            } else if line.starts_with("[Quadrant] ") {
                // What Quadrant says between the game's lines are warnings.
                current = Some(LogLevel::Warning);
            } else if !line.starts_with(char::is_whitespace) && !EXCEPTION.is_match(line) {
                current = None;
            }
            LogLine {
                level: current,
                text: super::without_tokens(line).into_owned(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_games_way_to_start_a_message_is_known() {
        for (line, level) in [
            ("[12:01:07] [main/INFO]: a", LogLevel::Info),
            ("[12:01:07] [main/WARN] [FML]: a", LogLevel::Warning),
            ("[12:01:07] [IO/1/ERROR]: a", LogLevel::Error),
            (
                "[31Dec2026 12:01:07.123] [Render thread/FATAL] [a.b/C]: d",
                LogLevel::Error,
            ),
            (
                "[31груд.2026 12:01:07.123] [main/DEBUG] [a/]: d",
                LogLevel::Debug,
            ),
            ("2013-07-01 12:01:07 [SEVERE] a", LogLevel::Error),
        ] {
            let time = NaiveTime::from_hms_opt(12, 1, 7).unwrap();
            assert_eq!(head(line), Some((time, level)), "{line}");
        }
        for line in [
            "",
            "\tat a.b(C.java:1)",
            "[main] a: b",
            "[a]: [b/WARN]",
            "[Quadrant] a",
        ] {
            assert_eq!(head(line), None, "{line}");
        }
    }

    #[test]
    fn a_stack_trace_has_the_level_of_its_message() {
        let text = "[12:01:07] [main/ERROR]: It broke\r\n\
            java.lang.Error: no\n\tat a.b(C.java:1)\nCaused by: x.y.ZException\n\t... 3 more\n\
            printed past the log\n\tindented\n[Quadrant] odd\n[12:01:08] [main/INFO]: on";
        let levels: Vec<_> = lines(text).into_iter().map(|line| line.level).collect();
        let error = Some(LogLevel::Error);
        assert_eq!(
            levels,
            [
                error,
                error,
                error,
                error,
                error,
                None,
                None,
                Some(LogLevel::Warning),
                Some(LogLevel::Info)
            ]
        );
        assert_eq!(lines(text)[0].text, "[12:01:07] [main/ERROR]: It broke");
    }
}
