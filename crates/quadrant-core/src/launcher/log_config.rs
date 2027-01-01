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

/// Mojang's configuration for a server.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ServerLog {
    pub name: &'static str,
    pub sha1: &'static str,
}

/// For Minecraft 1.7 to 1.11, whose Log4j has no switch for the lookups: a
/// message with one in it isn't logged.
const OLD_SERVERS: ServerLog = ServerLog {
    name: "log4j2_17-111.xml",
    sha1: "4bb89a97a66f350bc9f73b3ca8509632682aea2e",
};
/// For 1.12 to 1.16.
const SERVERS: ServerLog = ServerLog {
    name: "log4j2_112-116.xml",
    sha1: "02937d122c86ce73319ef9975b58896fc1b491d1",
};

/// The configuration for the server of a Minecraft version with `libraries`,
/// unless the switch that [`command`](super::command) uses is enough or there is
/// no Log4j. The libraries tell it of snapshots too.
///
/// It is for every loader and every version of one. Some builds of Forge bring a
/// newer Log4j, but the old one is in Minecraft's server beside it, and the
/// configuration does no harm to either.
pub(super) fn for_server(libraries: &[Library]) -> Option<ServerLog> {
    let log4j = libraries
        .iter()
        .find(|library| library.name.artifact == "log4j-core")?;
    let version = log4j.name.version.as_str();
    if version.starts_with("2.0-") {
        return Some(OLD_SERVERS);
    }
    let mut numbers = version.split('.').map(|number| number.parse::<u32>().ok());
    let numbers = numbers.next().flatten().zip(numbers.next().flatten());
    match numbers {
        Some(numbers) if numbers >= (2, 10) => None,
        _ => Some(SERVERS),
    }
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

    /// The versions of Log4j are those in Mojang's version files.
    #[test]
    fn a_server_gets_the_configuration_for_its_log4j() {
        for (minecraft, log4j, expected) in [
            ("1.7.10", "2.0-beta9", Some(OLD_SERVERS)),
            ("1.11.2", "2.0-beta9", Some(OLD_SERVERS)),
            ("1.12.2", "2.8.1", Some(SERVERS)),
            ("20w14a", "2.8.1", Some(SERVERS)),
            ("1.16.5", "2.8.1", Some(SERVERS)),
            ("what can't be read", "odd", Some(SERVERS)),
            ("1.18.1", "2.14.1", None),
            ("1.21.1", "2.22.1", None),
        ] {
            let name = format!("org.apache.logging.log4j:log4j-core:{log4j}");
            let libraries = serde_json::from_value::<Vec<Library>>(json!([{ "name": name }]));
            assert_eq!(for_server(&libraries.unwrap()), expected, "{minecraft}");
        }
        assert_eq!(for_server(&[]), None, "1.6.4");
    }
}
