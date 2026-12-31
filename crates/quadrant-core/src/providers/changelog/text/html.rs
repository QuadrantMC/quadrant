//! HTML, as CurseForge has changelogs.

use super::{Blocks, Kind, decoded};

pub(super) fn html(text: &str, blocks: &mut Blocks) {
    let mut rest = text;
    let mut lists = 0_usize;
    while let Some(at) = rest.find('<') {
        push_text(blocks, &rest[..at]);
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.split_once("-->").map_or("", |(_, rest)| rest);
            continue;
        }
        let Some((tag, after)) = rest.split_once('>') else {
            return;
        };
        rest = after;
        let tag = &tag[1..];
        let is_end = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .take(10)
            .collect::<String>()
            .to_ascii_lowercase();
        let in_code = blocks.open == Some(Kind::Code);
        let in_item = matches!(blocks.open, Some(Kind::Item(_)));
        match name.as_str() {
            "script" | "style" | "iframe" | "object" | "template" if !is_end => {
                rest = after_end_of(&name, rest);
            }
            "pre" if is_end => blocks.end(),
            "pre" => blocks.start(Kind::Code),
            "br" if in_code => blocks.text.push('\n'),
            _ if in_code => {}
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if !is_end => blocks.start(Kind::Heading),
            "ul" | "ol" => {
                blocks.end();
                lists = if is_end {
                    lists.saturating_sub(1)
                } else {
                    lists + 1
                };
            }
            "li" if !is_end => blocks.start(Kind::Item(lists.saturating_sub(1))),
            // The paragraphs of one item belong together.
            "br" | "p" | "div" | "td" | "th" if in_item => blocks.text.push(' '),
            "td" | "th" => blocks.text.push(' '),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "br" | "p" | "div" | "tr"
            | "table" | "section" | "blockquote" | "details" | "summary" | "hr" => blocks.end(),
            _ => {}
        }
    }
    push_text(blocks, rest);
}

fn push_text(blocks: &mut Blocks, text: &str) {
    blocks.text.push_str(&decoded(text));
}

/// What follows the end tag called `name`, which is lowercase.
fn after_end_of<'a>(name: &str, text: &'a str) -> &'a str {
    let end = format!("</{name}");
    let bytes = text.as_bytes();
    let found = bytes
        .windows(end.len())
        .position(|window| window.eq_ignore_ascii_case(end.as_bytes()));
    let after = found.and_then(|at| text[at..].split_once('>'));
    after.map_or("", |(_, rest)| rest)
}

#[cfg(test)]
mod tests {
    use super::super::{Markup, tests::shown};

    fn read(text: &str) -> Vec<String> {
        shown(Markup::Html(text.into()))
    }

    #[test]
    fn a_changelog_becomes_headings_lists_and_paragraphs() {
        assert_eq!(
            read(
                "<h2>1.2 &amp; more</h2><p>Some <b>bold</b>\n text<br>- by hand<br/>- again</p>\
                 <ul><li><p>First</p><p>still</p></li><li>Second<ul><li>Inner</li></ul></li></ul>\
                 after<pre><code>a &lt; b\n  c</code></pre>"
            ),
            [
                "# 1.2 & more",
                "Some bold text",
                "- by hand",
                "- again",
                "- First still",
                "- Second",
                "  - Inner",
                "after",
                "`a < b\n  c`"
            ]
        );
    }

    #[test]
    fn nothing_that_runs_or_loads_is_left() {
        assert_eq!(
            read(
                "a<script>alert(1)</SCRIPT >b<style>p{}</style><!-- <p>hidden</p> -->\
                 <img src=x onerror=alert(1)><a href=\"javascript:alert(1)\">link</a><p"
            ),
            ["ablink"]
        );
        assert!(read("<script>never ends").is_empty());
    }
}
