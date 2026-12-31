//! Prism's config files: INI as Qt's `QSettings` writes it.

/// Reads `key=value` out of a Prism config file. All of Prism's keys that
/// Quadrant reads are in its one section, so the first match wins and the value
/// is everything after the `=`.
pub(crate) fn ini_value(contents: &str, key: &str) -> Option<String> {
    written(contents, key).map(unescape)
}

/// The value as it stands in the file, without the quotes around it. Somebody
/// who writes a Windows path by hand rarely knows to escape it.
pub(super) fn literal_value(contents: &str, key: &str) -> Option<String> {
    written(contents, key).map(|value| value.trim_matches('"').to_string())
}

fn written<'a>(contents: &'a str, key: &str) -> Option<&'a str> {
    contents.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim() == key).then(|| value.trim())
    })
}

/// Qt quotes a value containing `;`, `=` or `,`, and escapes some characters in
/// any. A backslash before another one is dropped, as Prism did itself before it
/// used Qt for this.
fn unescape(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    let mut characters = value.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '"' => {}
            '\\' => match characters.next() {
                Some('a') => text.push('\x07'),
                Some('b') => text.push('\x08'),
                Some('f') => text.push('\x0c'),
                Some('n') => text.push('\n'),
                Some('r') => text.push('\r'),
                Some('t') => text.push('\t'),
                Some('v') => text.push('\x0b'),
                Some('x') => {
                    let mut code = 0u32;
                    while let Some(digit) = characters.peek().and_then(|next| next.to_digit(16)) {
                        code = code.saturating_mul(16).saturating_add(digit);
                        characters.next();
                    }
                    text.extend(char::from_u32(code));
                }
                Some(escaped) => text.push(escaped),
                None => {}
            },
            character => text.push(character),
        }
    }
    // One in front says that the text isn't one of Qt's own types.
    match text.strip_prefix("@@") {
        Some(rest) => format!("@{rest}"),
        None => text,
    }
}

/// A config file in the format that Prism writes itself.
#[cfg(feature = "launcher")]
pub(crate) struct Config(String);

#[cfg(feature = "launcher")]
impl Config {
    pub fn new() -> Self {
        Self("[General]\nConfigVersion=1.3\n".to_string())
    }

    /// Only for a `key` that isn't set yet.
    pub fn set(&mut self, key: &str, value: &str) {
        self.0.push_str(key);
        self.0.push('=');
        self.0.push_str(&escape(value));
        self.0.push('\n');
    }

    pub fn into_text(self) -> String {
        self.0
    }
}

#[cfg(feature = "launcher")]
fn escape(value: &str) -> String {
    let mut text = String::with_capacity(value.len() + 2);
    if value.starts_with('@') {
        text.push('@');
    }
    let mut was_code = false;
    for character in value.chars() {
        // It would be read as a part of the code before it.
        let continues = was_code && character.is_ascii_hexdigit();
        was_code = false;
        match character {
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            '"' | '\\' => text.extend(['\\', character]),
            _ if character.is_ascii_control() || continues => {
                text.push_str(&format!("\\x{:x}", u32::from(character)));
                was_code = true;
            }
            _ => text.push(character),
        }
    }
    let needs_quotes = value.contains([';', ',', '=']) || value.trim() != value;
    if needs_quotes {
        text = format!("\"{text}\"");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_read_as_prism_means_it() {
        // As Qt 6 writes them.
        for (written, meant) in [
            ("Plain name", "Plain name"),
            ("\"a, b; c=d\"", "a, b; c=d"),
            (r#"The \"best\" one"#, r#"The "best" one"#),
            (r"C:\\Games\\new", r"C:\Games\new"),
            (r"Two\nlines\tand", "Two\nlines\tand"),
            (r"\x1\x42", "\u{1}B"),
            ("\" padded \"", " padded "),
            ("@@home", "@home"),
            ("Наш світ 🌍", "Наш світ 🌍"),
            (r"No\# 1", "No# 1"),
            ("", ""),
        ] {
            let config = format!("[General]\r\nother=1\r\nname={written}\r\n");
            assert_eq!(ini_value(&config, "name").as_deref(), Some(meant));
        }
        assert_eq!(ini_value("names=a\n", "name"), None);
    }

    #[cfg(feature = "launcher")]
    #[test]
    fn what_is_written_reads_the_same() {
        let values = [
            "Plain",
            "a, b; c=d",
            r#"{"A":"b \"c\"","PATH":"C:\\x"}"#,
            " padded ",
            "@home",
            "Two\nlines\tand\r",
            "\u{1}B, \u{7f}x",
            "Наш світ",
            "",
        ];
        for value in values {
            let mut config = Config::new();
            config.set("name", value);
            let text = config.into_text();
            assert_eq!(text.lines().count(), 3, "{value:?}");
            assert_eq!(ini_value(&text, "name").as_deref(), Some(value));
        }
        assert_eq!(escape(r#"{"A":"b=c"}"#), r#""{\"A\":\"b=c\"}""#);
    }
}
