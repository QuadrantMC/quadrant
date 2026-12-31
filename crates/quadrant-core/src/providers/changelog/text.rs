//! Reducing what an author wrote to plain blocks of text. Nothing in it is
//! followed, loaded or run: a link is its text, and a picture is nothing.

use serde::Serialize;

use super::Markup;

mod html;
mod markdown;

use html::html;
use markdown::markdown;

/// A part of a text, for the page to lay out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Block {
    Heading(String),
    Paragraph(String),
    /// A line of a list, `depth` lists deep.
    Item {
        depth: usize,
        text: String,
    },
    /// Lines to show as they are.
    Code(String),
}

const MAX_BYTES: usize = 64 * 1024;
const MAX_BLOCKS: usize = 400;
const MAX_DEPTH: usize = 5;

pub(super) fn blocks(markup: &Markup) -> Vec<Block> {
    let mut blocks = Blocks::default();
    match markup {
        Markup::Markdown(text) => markdown(shortened(text), &mut blocks),
        Markup::Html(text) => html(shortened(text), &mut blocks),
    }
    blocks.end();
    blocks.done.truncate(MAX_BLOCKS);
    blocks.done
}

fn shortened(text: &str) -> &str {
    let end = (0..=MAX_BYTES.min(text.len()))
        .rev()
        .find(|end| text.is_char_boundary(*end));
    &text[..end.unwrap_or(0)]
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Heading,
    Paragraph,
    Item(usize),
    Code,
}

#[derive(Default)]
struct Blocks {
    done: Vec<Block>,
    open: Option<Kind>,
    text: String,
}

impl Blocks {
    /// Ends the open block and starts one of this kind.
    fn start(&mut self, kind: Kind) {
        self.end();
        self.open = Some(kind);
    }

    fn end(&mut self) {
        let kind = self.open.take().unwrap_or(Kind::Paragraph);
        let text = std::mem::take(&mut self.text);
        let text = if kind == Kind::Code {
            let lines: Vec<_> = text.lines().map(|line| cleaned(line, false)).collect();
            lines.join("\n").trim_matches('\n').to_string()
        } else {
            cleaned(&text, true)
        };
        if text.trim().is_empty() {
            return;
        }
        self.done.push(match kind {
            Kind::Heading => Block::Heading(text),
            // Many write lists by hand, with a line break after each line.
            Kind::Paragraph => match ["- ", "* ", "\u{2022} "]
                .iter()
                .find_map(|mark| text.strip_prefix(mark))
            {
                Some(item) => Block::Item {
                    depth: 0,
                    text: item.to_string(),
                },
                None => Block::Paragraph(text),
            },
            Kind::Item(depth) => Block::Item {
                depth: depth.min(MAX_DEPTH),
                text,
            },
            Kind::Code => Block::Code(text),
        });
    }
}

/// Without what a text could use to look like something else than it is:
/// control characters, and those that turn the direction of the text around.
fn cleaned(text: &str, joins_spaces: bool) -> String {
    let is_shown = |c: &char| {
        !matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{feff}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
    };
    let shown: String = text
        .chars()
        .filter(is_shown)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if joins_spaces {
        shown.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        shown.trim_end().to_string()
    }
}

/// The character that `text`, which starts with `&`, writes out, and how long
/// it is.
fn entity(text: &str) -> Option<(char, usize)> {
    let end = text.bytes().take(12).position(|byte| byte == b';')?;
    let name = &text[1..end];
    let c = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "ndash" => '\u{2013}',
        "mdash" => '\u{2014}',
        "hellip" => '\u{2026}',
        "lsquo" => '\u{2018}',
        "rsquo" => '\u{2019}',
        "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}',
        "bull" => '\u{2022}',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            };
            char::from_u32(code.ok()?)?
        }
    };
    Some((c, end + 1))
}

/// `text` with the characters it writes out.
fn decoded(mut text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    while let Some(at) = text.find('&') {
        decoded.push_str(&text[..at]);
        text = &text[at..];
        let (c, length) = entity(text).unwrap_or(('&', 1));
        decoded.push(c);
        text = &text[length..];
    }
    decoded.push_str(text);
    decoded
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn shown(markup: Markup) -> Vec<String> {
        blocks(&markup)
            .into_iter()
            .map(|block| match block {
                Block::Heading(text) => format!("# {text}"),
                Block::Paragraph(text) => text,
                Block::Item { depth, text } => format!("{}- {text}", "  ".repeat(depth)),
                Block::Code(text) => format!("`{text}`"),
            })
            .collect()
    }

    #[test]
    fn a_text_cannot_pass_for_another_one() {
        let text = "safe\u{202e}exe.txt\u{200f}\u{7}\n\n&#x202e;&amp;lt;b&gt;";
        assert_eq!(
            shown(Markup::Markdown(text.into())),
            ["safeexe.txt", "&lt;b>"]
        );
    }

    #[test]
    fn a_huge_text_is_cut_short() {
        let read = shown(Markup::Markdown("- \u{e9}\n".repeat(100_000)));
        assert_eq!(read.len(), MAX_BLOCKS);
        let read = shown(Markup::Markdown("\u{e9}".repeat(100_000)));
        assert!(read[0].len() <= MAX_BYTES);
        // Neither these nor a mark that never ends take long.
        for mark in ["[", "<", "`", "![", "&", "*"] {
            shown(Markup::Markdown(mark.repeat(60_000)));
            shown(Markup::Html(mark.repeat(60_000)));
        }
    }
}
