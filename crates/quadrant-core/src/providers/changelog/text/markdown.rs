//! Markdown, as far as changelogs use it.

use super::{Blocks, Kind, entity};

/// How far the end of a link or a tag is looked for.
const MAX_SPAN: usize = 2048;
/// Links and pictures inside the text of a link.
const MAX_NESTING: usize = 3;

pub(super) fn markdown(text: &str, blocks: &mut Blocks) {
    let mut fence: Option<&str> = None;
    // How far the lists that are open are indented.
    let mut indents: Vec<usize> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(mark) = fence {
            if trimmed.starts_with(mark) {
                fence = None;
                blocks.end();
            } else {
                blocks.text.push_str(line);
                blocks.text.push('\n');
            }
            continue;
        }
        if let Some(mark) = ["```", "~~~"]
            .into_iter()
            .find(|mark| trimmed.starts_with(mark))
        {
            fence = Some(mark);
            blocks.start(Kind::Code);
            continue;
        }
        let line = without_quote_marks(line);
        let trimmed = line.trim();
        if trimmed.is_empty() || is_rule(trimmed) {
            blocks.end();
        } else if let Some(text) = heading(trimmed) {
            indents.clear();
            blocks.start(Kind::Heading);
            blocks.text = inline(text, 0);
            blocks.end();
        } else if let Some(text) = item(trimmed) {
            let indent = indent_of(line);
            while indents.last().is_some_and(|open| *open > indent) {
                indents.pop();
            }
            if indents.last().is_none_or(|open| *open < indent) {
                indents.push(indent);
            }
            blocks.start(Kind::Item(indents.len() - 1));
            blocks.text = inline(text, 0);
        } else {
            if blocks.open.is_none() && blocks.text.is_empty() {
                indents.clear();
            }
            blocks.text.push(' ');
            blocks.text.push_str(&inline(trimmed, 0));
        }
    }
}

fn without_quote_marks(line: &str) -> &str {
    let mut line = line;
    while let Some(quoted) = line.trim_start().strip_prefix('>') {
        line = quoted.strip_prefix(' ').unwrap_or(quoted);
    }
    line
}

fn indent_of(line: &str) -> usize {
    line.chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// A line across the page, or under a heading or the head of a table.
fn is_rule(line: &str) -> bool {
    line.len() >= 3
        && line
            .chars()
            .all(|c| matches!(c, '-' | '*' | '_' | '=' | '|' | ':' | ' '))
}

fn heading(line: &str) -> Option<&str> {
    let text = line.trim_start_matches('#');
    let level = line.len() - text.len();
    let is_heading = (1..=6).contains(&level) && text.starts_with([' ', '\t']);
    is_heading.then(|| text.trim().trim_end_matches('#').trim_end())
}

fn item(line: &str) -> Option<&str> {
    let text = match line.strip_prefix(['-', '*', '+', '\u{2022}']) {
        Some(text) => text,
        None => {
            let text = line.trim_start_matches(|c: char| c.is_ascii_digit());
            let digits = line.len() - text.len();
            text.strip_prefix(['.', ')'])
                .filter(|_| (1..=4).contains(&digits))?
        }
    };
    text.starts_with([' ', '\t']).then(|| text.trim_start())
}

/// The text of a line, without what formats it.
fn inline(line: &str, nesting: usize) -> String {
    let mut shown = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        let before = shown.chars().next_back();
        rest = match c {
            '\\' if after.starts_with(|c: char| c.is_ascii_punctuation()) => {
                shown.push_str(&after[..1]);
                &after[1..]
            }
            '!' if after.starts_with('[') => match link(after) {
                Some((_, after)) => after,
                None => push(&mut shown, c, after),
            },
            '[' => match link(rest) {
                Some((text, after)) if nesting < MAX_NESTING => {
                    shown.push_str(&inline(text, nesting + 1));
                    after
                }
                Some((_, after)) => after,
                None => push(&mut shown, c, after),
            },
            '<' => match tag(rest) {
                Some((tag, after)) => {
                    if tag.starts_with("http") {
                        shown.push_str(tag);
                    } else if tag.starts_with("br") {
                        shown.push(' ');
                    }
                    after
                }
                None => push(&mut shown, c, after),
            },
            '`' => match code(rest) {
                Some((code, after)) => {
                    shown.push_str(code);
                    after
                }
                None => after.trim_start_matches('`'),
            },
            '*' | '_' | '~' => {
                let marks = rest.len() - rest.trim_start_matches(c).len();
                let after = &rest[marks..];
                let next = after.chars().next();
                let is_edge = |c: Option<char>| c.is_none_or(char::is_whitespace);
                let is_word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
                // `2 * 3`, `snake_case` and `~5` are meant as they are.
                let is_meant = is_edge(before) && is_edge(next)
                    || c == '_' && is_word(before) && is_word(next)
                    || c == '~' && marks == 1;
                if is_meant {
                    shown.push_str(&rest[..marks]);
                }
                after
            }
            '&' => match entity(rest) {
                Some((c, length)) => push(&mut shown, c, &rest[length..]),
                None => push(&mut shown, c, after),
            },
            _ => push(&mut shown, c, after),
        };
    }
    shown
}

fn push<'a>(shown: &mut String, c: char, after: &'a str) -> &'a str {
    shown.push(c);
    after
}

/// The text of the `[text](address)` that `rest` starts with, and what follows.
fn link(rest: &str) -> Option<(&str, &str)> {
    let close = closing(rest, b'[', b']')?;
    let address = &rest[close + 1..];
    let end = address
        .starts_with('(')
        .then(|| closing(address, b'(', b')'))??;
    Some((&rest[1..close], &address[end + 1..]))
}

/// Where the bracket that `rest` starts with is closed.
fn closing(rest: &str, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0;
    for (at, byte) in rest.bytes().enumerate().take(MAX_SPAN) {
        if byte == open {
            depth += 1;
        } else if byte == close {
            depth -= 1;
            if depth == 0 {
                return Some(at);
            }
        }
    }
    None
}

/// What the tag or the address between `<` and `>` says, and what follows.
fn tag(rest: &str) -> Option<(&str, &str)> {
    let is_tag = rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!'));
    let end = rest.bytes().take(MAX_SPAN).position(|byte| byte == b'>');
    let end = end.filter(|_| is_tag)?;
    Some((&rest[1..end], &rest[end + 1..]))
}

/// What is between as many backticks as `rest` starts with, and what follows.
fn code(rest: &str) -> Option<(&str, &str)> {
    let marks = rest.len() - rest.trim_start_matches('`').len();
    let (mark, inner) = rest.split_at(marks);
    let end = inner.find(mark)?;
    Some((&inner[..end], &inner[end + marks..]))
}

#[cfg(test)]
mod tests {
    use super::super::{Markup, tests::shown};

    fn read(text: &str) -> Vec<String> {
        shown(Markup::Markdown(text.into()))
    }

    #[test]
    fn a_changelog_becomes_headings_lists_and_paragraphs() {
        let read = read(
            "# Sodium 0.6 #\n\nSome text\nover two lines.\n---\n## Fixes\n\
             - **Fixed** a _crash_ with `snake_case` in snake_case\n  * nested\n    1. deeper\n\
             - second\n  continued\n\n> Note: quoted\n\n```java\nint  a;\n\n  b();\n```\nend",
        );
        assert_eq!(
            read,
            [
                "# Sodium 0.6",
                "Some text over two lines.",
                "# Fixes",
                "- Fixed a crash with snake_case in snake_case",
                "  - nested",
                "    - deeper",
                "- second continued",
                "Note: quoted",
                "`int  a;\n\n  b();`",
                "end"
            ]
        );
    }

    #[test]
    fn links_are_their_text_and_pictures_nothing() {
        assert_eq!(
            read(
                "See [the **docs**](https://example.invalid/(a)) and <https://example.invalid>\n\n\
                 ![shot](https://example.invalid/a.png)\n\n\
                 [![badge](https://example.invalid/b.svg)](https://example.invalid)\n\n\
                 <img src=\"https://example.invalid/c.png\"><b>bold</b><br>next\n\n\
                 [x] \\*done\\* 2 * 3 ~5 ~~gone~~ [not a link"
            ),
            [
                "See the docs and https://example.invalid",
                "bold next",
                "[x] *done* 2 * 3 ~5 gone [not a link",
            ]
        );
    }
}
