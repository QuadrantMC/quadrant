//! The game's log: the configuration it is written with, and reading what the
//! game prints because of it.
//!
//! Log4j from 1.7 up to 1.18 runs what a chat message tells it to
//! (CVE-2021-44228). Mojang's answer is the log configuration in its version
//! files, which every start passes on. [`command`](super::command) also turns
//! the lookups off where Log4j knows how.

use super::{
    files::Download,
    library::Library,
    version::{LogConfig, LogConfigFile},
};
use crate::models::{LogLevel, LogLine};

/// The configuration for a version with an affected Log4j whose file names
/// none, which are two snapshots of 1.8.
pub(super) fn fix_for(libraries: &[Library]) -> Option<LogConfig> {
    let is_affected = libraries.iter().any(|library| {
        library.name.artifact == "log4j-core" && library.name.version.starts_with("2.0-")
    });
    is_affected.then(|| LogConfig {
        argument: "-Dlog4j.configurationFile=${path}".to_string(),
        file: LogConfigFile {
            id: "client-1.7.xml".to_string(),
            file: Download {
                sha1: "50c9cc4af6d853d9fc137c84bcd153e2bd3a9a82".to_string(),
                size: Some(966),
                url: "https://launcher.mojang.com/v1/objects/50c9cc4af6d853d9fc137c84bcd153e2bd3a9a82/client-1.7.xml".to_string(),
            },
        },
    })
}

/// Turns what the game prints into the lines of its log. With Mojang's
/// configuration it prints every message as XML over several lines; what isn't
/// XML stays as it is.
#[derive(Debug, Default)]
pub struct LogReader {
    /// The start of a message whose end is still to come.
    event: String,
}

/// Longer than any message. What never ends is no message.
const MAX_EVENT: usize = 1024 * 1024;

impl LogReader {
    /// The lines that `line` completes.
    pub fn read(&mut self, line: &str) -> Vec<LogLine> {
        let line = line.trim_end_matches(['\r', '\n']);
        if self.event.is_empty() && !line.trim_start().starts_with("<log4j:Event ") {
            return if line.is_empty() {
                Vec::new()
            } else {
                vec![printed(line)]
            };
        }
        self.event.push_str(line);
        self.event.push('\n');
        if line.trim_end().ends_with("</log4j:Event>") {
            let event = std::mem::take(&mut self.event);
            read_event(&event).unwrap_or_else(|| event.lines().map(printed).collect())
        } else if self.event.len() > MAX_EVENT {
            self.finish()
        } else {
            Vec::new()
        }
    }

    /// What is left when the game has ended.
    pub fn finish(&mut self) -> Vec<LogLine> {
        let event = std::mem::take(&mut self.event);
        event.lines().map(printed).collect()
    }
}

/// A line that [`LogReader`] made earlier, read from where it was kept. Only the
/// first line of a message says what level it has.
pub fn kept(line: &str) -> LogLine {
    let level = || {
        let (thread, _) = line.strip_prefix('[')?.split_once("]: ")?;
        let (_, level) = thread.split_once("] [")?.1.rsplit_once('/')?;
        Some(LogLevel::parse(level))
    };
    LogLine {
        level: level(),
        text: line.to_string(),
    }
}

fn printed(line: &str) -> LogLine {
    LogLine {
        level: None,
        text: line.to_string(),
    }
}

fn read_event(event: &str) -> Option<Vec<LogLine>> {
    let (head, body) = event.split_once('>')?;
    let level = LogLevel::parse(&attribute(head, "level")?);
    let time = attribute(head, "timestamp")?.parse().ok()?;
    let time = chrono::DateTime::from_timestamp_millis(time)?.with_timezone(&chrono::Local);
    let start = format!(
        "[{}] [{}/{}]: ",
        time.format("%H:%M:%S"),
        attribute(head, "thread")?,
        attribute(head, "level")?
    );
    let message = element(body, "Message")?;
    let thrown = element(body, "Throwable").unwrap_or_default();
    let text = format!("{start}{}\n{}", message.trim_end(), thrown.trim_end());
    let lines = text.trim_end().lines().map(|line| LogLine {
        level: Some(level),
        text: line.to_string(),
    });
    Some(lines.collect())
}

fn attribute(head: &str, name: &str) -> Option<String> {
    let (_, value) = head.split_once(&format!(" {name}=\""))?;
    let (value, _) = value.split_once('"')?;
    Some(unescape(value))
}

/// The text of an element, which Log4j wraps into CDATA. A `]]>` in the text
/// ends one such part and starts the next.
fn element(body: &str, name: &str) -> Option<String> {
    let (_, body) = body.split_once(&format!("<log4j:{name}>"))?;
    let (text, _) = body.rsplit_once(&format!("</log4j:{name}>"))?;
    let Some(text) = text.trim_start().strip_prefix("<![CDATA[") else {
        return Some(unescape(text));
    };
    let text = text.trim_end();
    let text = text.strip_suffix("]]>").unwrap_or(text);
    Some(
        text.replace("]]>]]&gt;<![CDATA[", "]]>")
            .replace("]]]]><![CDATA[>", "]]>"),
    )
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(printed: &str) -> Vec<(Option<LogLevel>, String)> {
        let mut reader = LogReader::default();
        let mut lines: Vec<_> = printed.lines().flat_map(|line| reader.read(line)).collect();
        lines.extend(reader.finish());
        lines
            .into_iter()
            .map(|line| (line.level, line.text))
            .collect()
    }

    #[test]
    fn messages_are_read_out_of_their_xml() {
        let printed = r#"Picked up JAVA_TOOL_OPTIONS
  <log4j:Event logger="net.minecraft.class_310" timestamp="1700000000000" level="INFO" thread="Render thread">
    <log4j:Message><![CDATA[Setting user: <Player> & co]]></log4j:Message>
  </log4j:Event>
<log4j:Event logger="a" timestamp="1700000000000" level="ERROR" thread="IO &lt;1&gt;">
<log4j:Message><![CDATA[It broke
in two]]></log4j:Message>
<log4j:Throwable><![CDATA[java.lang.Error: no
	at a.b(C.java:1)
]]></log4j:Throwable>
</log4j:Event>
"#;
        let lines = read(printed);
        assert_eq!(lines[0], (None, "Picked up JAVA_TOOL_OPTIONS".to_string()));
        assert_eq!(lines[1].0, Some(LogLevel::Info));
        let start = lines[1].1.find("] [Render thread/INFO]: ").unwrap();
        assert_eq!(start, "[00:00:00".len());
        assert!(lines[1].1.ends_with("Setting user: <Player> & co"));
        assert!(lines[2].1.ends_with("[IO <1>/ERROR]: It broke"));
        let rest: Vec<_> = lines[3..].iter().map(|line| line.1.as_str()).collect();
        assert_eq!(
            rest,
            ["in two", "java.lang.Error: no", "\tat a.b(C.java:1)"]
        );
        assert!(
            lines[3..]
                .iter()
                .all(|line| line.0 == Some(LogLevel::Error))
        );
    }

    #[test]
    fn a_kept_line_still_has_its_level() {
        let level = |line| kept(line).level;
        assert_eq!(level("[00:00:00] [main/WARN]: a"), Some(LogLevel::Warning));
        assert_eq!(level("[00:00:00] [IO/1/ERROR]: a"), Some(LogLevel::Error));
        for line in ["", "\tat a.b(C.java:1)", "[main] a: b", "[a]: [b/WARN]"] {
            assert_eq!(level(line), None, "{line}");
        }
    }

    #[test]
    fn what_is_no_message_is_shown_as_it_is() {
        let cut = "<log4j:Event logger=\"a\">\n<log4j:Message>half";
        assert_eq!(
            read(cut).into_iter().map(|line| line.1).collect::<Vec<_>>(),
            ["<log4j:Event logger=\"a\">", "<log4j:Message>half"]
        );
        let odd = "<log4j:Event >\nx</log4j:Event>";
        assert_eq!(read(odd).len(), 2);
    }

    #[test]
    fn only_an_affected_version_without_a_configuration_gets_one() {
        let libraries = |version: &str| -> Vec<Library> {
            let name = format!("org.apache.logging.log4j:log4j-core:{version}");
            serde_json::from_value(json!([{ "name": name }])).unwrap()
        };
        assert!(fix_for(&libraries("2.0-rc2")).is_some());
        assert!(fix_for(&libraries("2.16.0")).is_none());
        assert!(fix_for(&[]).is_none());
    }
}
