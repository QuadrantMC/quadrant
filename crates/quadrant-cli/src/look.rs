//! How text looks: on a terminal with colors, and tables with a heading over
//! each column; anywhere else with neither and a tab between the cells, for
//! `cut`, `awk` and the like.
//!
//! A color is a private character in the text until [`render`] writes it. What
//! other people wrote can therefore at most be colored, and every escape
//! sequence of theirs is dropped.

use std::{
    borrow::Cow,
    io::{IsTerminal as _, stderr, stdout},
    sync::OnceLock,
};

use clap::{
    ValueEnum,
    builder::styling::{AnsiColor, Style, Styles},
};
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

pub const HELP: Styles = Styles::styled()
    .header(AnsiColor::Green.on_default().bold())
    .usage(AnsiColor::Green.on_default().bold())
    .literal(AnsiColor::Cyan.on_default().bold())
    .placeholder(AnsiColor::Cyan.on_default());

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum ColorChoice {
    /// On a terminal, unless `NO_COLOR` is set.
    #[default]
    Auto,
    Always,
    Never,
}

/// How one of the two streams shows text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Look {
    pub color: bool,
    /// How many columns the terminal has, or `None` where it isn't one.
    pub width: Option<usize>,
}

static STDOUT: OnceLock<Look> = OnceLock::new();
static STDERR: OnceLock<Look> = OnceLock::new();

/// Decides both looks. Until then, and so in tests, they are those of a pipe.
pub fn choose(color: ColorChoice) {
    let wants_color = |is_terminal: bool| match color {
        ColorChoice::Always => true,
        ColorChoice::Never => false,
        ColorChoice::Auto => {
            let is_set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
            let is_dumb = std::env::var_os("TERM").is_some_and(|term| term == "dumb");
            is_terminal && !is_set("NO_COLOR") && !is_dumb
        }
    };
    let look = |is_terminal: bool, size: Option<(terminal_size::Width, terminal_size::Height)>| {
        // One that doesn't say how wide it is gets no cell shortened.
        let width = size.map_or(usize::MAX, |(width, _)| width.0.into());
        Look {
            color: wants_color(is_terminal),
            width: is_terminal.then_some(width),
        }
    };
    let _ = STDOUT.set(look(
        stdout().is_terminal(),
        terminal_size::terminal_size_of(stdout()),
    ));
    let _ = STDERR.set(look(
        stderr().is_terminal(),
        terminal_size::terminal_size_of(stderr()),
    ));
}

pub fn on_stdout() -> Look {
    STDOUT.get().copied().unwrap_or_default()
}

pub fn on_stderr() -> Look {
    STDERR.get().copied().unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    Strong,
    Faint,
    Good,
    Careful,
    Bad,
    Accent,
}

const END: char = '\u{10ff00}';

impl Paint {
    const ALL: [Self; 6] = [
        Self::Strong,
        Self::Faint,
        Self::Good,
        Self::Careful,
        Self::Bad,
        Self::Accent,
    ];

    const fn mark(self) -> char {
        match self {
            Self::Strong => '\u{10ff01}',
            Self::Faint => '\u{10ff02}',
            Self::Good => '\u{10ff03}',
            Self::Careful => '\u{10ff04}',
            Self::Bad => '\u{10ff05}',
            Self::Accent => '\u{10ff06}',
        }
    }

    fn style(self) -> Style {
        match self {
            Self::Strong => Style::new().bold(),
            Self::Faint => Style::new().dimmed(),
            Self::Good => AnsiColor::Green.on_default(),
            Self::Careful => AnsiColor::Yellow.on_default().bold(),
            Self::Bad => AnsiColor::Red.on_default().bold(),
            Self::Accent => AnsiColor::Cyan.on_default(),
        }
    }

    pub fn on(self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        format!("{}{text}{END}", self.mark())
    }
}

fn is_mark(ch: char) -> bool {
    ch == END || Paint::ALL.iter().any(|paint| paint.mark() == ch)
}

/// Text for a terminal. Mod titles, pack names and notification text come
/// from other people, and a raw escape sequence in one could rewrite what
/// the terminal shows, such as the line a confirmation asks about. Line
/// breaks and tabs stay; every other control character goes.
pub fn render(text: &str, color: bool) -> String {
    let mut rendered = String::with_capacity(text.len());
    let mut is_painted = false;
    for ch in text.chars() {
        if is_mark(ch) {
            if !color {
                continue;
            }
            match Paint::ALL.into_iter().find(|paint| paint.mark() == ch) {
                Some(paint) => rendered.push_str(&paint.style().render().to_string()),
                None => rendered.push_str(&Style::new().bold().render_reset().to_string()),
            }
            is_painted = ch != END;
        } else if matches!(ch, '\n' | '\t') || !ch.is_control() {
            rendered.push(ch);
        }
    }
    if is_painted {
        rendered.push_str(&Style::new().bold().render_reset().to_string());
    }
    rendered
}

/// Columns whose cells are copied into another command or opened, and so are
/// never shortened to make a table fit.
const WHOLE: [&str; 9] = [
    "ID", "FILE ID", "NUMBER", "ADDRESS", "LINK", "PATH", "PAGE", "FOLDER", "BACKUP",
];
/// What is left at least of a cell that is shortened.
const SHORTEST: usize = 12;

/// Rows under headings.
pub fn table<const N: usize>(
    headings: [&str; N],
    rows: impl IntoIterator<Item = [String; N]>,
) -> String {
    let rows: Vec<_> = rows.into_iter().collect();
    draw_table(headings, &rows, on_stdout().width)
}

/// [`table`], or `empty` where there is no row.
pub fn table_or<const N: usize>(
    empty: &str,
    headings: [&str; N],
    rows: impl IntoIterator<Item = [String; N]>,
) -> String {
    let mut rows = rows.into_iter().peekable();
    match rows.peek() {
        Some(_) => table(headings, rows),
        None => empty.to_string(),
    }
}

fn draw_table<const N: usize>(
    headings: [&str; N],
    rows: &[[String; N]],
    terminal: Option<usize>,
) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let rows: Vec<[Cow<str>; N]> = rows
        .iter()
        .map(|row| row.each_ref().map(|cell| one_line(cell)))
        .collect();
    let Some(terminal) = terminal else {
        return tabbed(&rows);
    };
    // A column nobody has anything in says nothing.
    let is_shown: [bool; N] =
        std::array::from_fn(|at| rows.iter().any(|row| !row[at].trim().is_empty()));
    let headings = headings.map(str::to_uppercase);
    let mut widths: [usize; N] = std::array::from_fn(|at| {
        let cells = rows.iter().map(|row| width(&row[at]));
        cells.max().unwrap_or(0).max(width(&headings[at]))
    });
    let taken = |widths: &[usize; N]| {
        let shown = widths
            .iter()
            .zip(is_shown)
            .filter(|(_, is_shown)| *is_shown);
        shown
            .map(|(width, _)| width + 2)
            .sum::<usize>()
            .saturating_sub(2)
    };
    while taken(&widths) > terminal {
        let widest = (0..N)
            .filter(|at| is_shown[*at] && !WHOLE.contains(&headings[*at].as_str()))
            .filter(|at| widths[*at] > SHORTEST.max(width(&headings[*at])))
            .max_by_key(|at| widths[*at]);
        let Some(widest) = widest else { break };
        widths[widest] -= 1;
    }
    let line = |cells: [String; N]| {
        let cells = cells.iter().zip(widths).zip(is_shown);
        let cells = cells.filter(|(_, is_shown)| *is_shown);
        let cells: Vec<_> = cells
            .map(|((cell, width), _)| padded(&shortened(cell, width), width))
            .collect();
        cells.join("  ").trim_end().to_string()
    };
    let heading = line(headings.each_ref().map(|heading| Paint::Faint.on(heading)));
    let rows = rows.into_iter().map(|row| line(row.map(Cow::into_owned)));
    std::iter::once(heading)
        .chain(rows)
        .collect::<Vec<_>>()
        .join("\n")
}

/// What is known of one thing, a name before each value.
pub fn facts(rows: &[[String; 2]]) -> String {
    draw_facts(rows, on_stdout().width.is_some())
}

fn draw_facts(rows: &[[String; 2]], is_terminal: bool) -> String {
    if !is_terminal {
        let rows: Vec<_> = rows
            .iter()
            .map(|row| row.each_ref().map(|cell| one_line(cell)))
            .collect();
        return tabbed(&rows);
    }
    let widest = rows.iter().map(|[name, _]| width(name)).max().unwrap_or(0);
    let lines = rows.iter().map(|[name, value]| {
        let name = padded(&Paint::Faint.on(name), widest);
        format!("{name}  {}", one_line(value))
            .trim_end()
            .to_string()
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// A heading over a part of the output.
pub fn heading(text: &str) -> String {
    Paint::Strong.on(text)
}

/// A cell with a line break or a tab in it would look like another one.
fn one_line(cell: &str) -> Cow<'_, str> {
    if cell.contains(['\n', '\t']) {
        Cow::Owned(cell.replace(['\n', '\t'], " "))
    } else {
        Cow::Borrowed(cell)
    }
}

fn tabbed<const N: usize>(rows: &[[Cow<str>; N]]) -> String {
    let rows = rows
        .iter()
        .map(|row| row.each_ref().map(|cell| cell.trim()).join("\t"));
    rows.collect::<Vec<_>>().join("\n")
}

/// How many columns of a terminal `text` takes. Marks and control characters
/// take none.
fn width(text: &str) -> usize {
    if text.is_ascii() && !text.contains(|ch: char| ch.is_ascii_control()) {
        return text.len();
    }
    render(text, false).width()
}

fn padded(text: &str, to: usize) -> String {
    format!("{text}{}", " ".repeat(to.saturating_sub(width(text))))
}

fn shortened(text: &str, to: usize) -> String {
    if width(text) <= to {
        return text.to_string();
    }
    let mut short = String::new();
    let mut taken = 0;
    for ch in text.chars() {
        if !is_mark(ch) {
            taken += ch.width().unwrap_or(0);
            if taken + 1 > to {
                break;
            }
        }
        short.push(ch);
    }
    let end = if text.contains(is_mark) {
        Some(END)
    } else {
        None
    };
    short.push('…');
    short.extend(end);
    short
}

/// How far something is, as a bar for a terminal.
pub fn bar(percent: u8) -> String {
    const LENGTH: usize = 24;
    let done = LENGTH * usize::from(percent.min(100)) / 100;
    format!(
        "{}{}",
        Paint::Accent.on(&"━".repeat(done)),
        Paint::Faint.on(&"─".repeat(LENGTH - done))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows<const N: usize, const M: usize>(rows: [[&str; N]; M]) -> Vec<[String; N]> {
        rows.map(|row| row.map(str::to_string)).into()
    }

    fn drawn<const N: usize>(headings: [&str; N], rows: &[[String; N]], width: usize) -> String {
        render(&draw_table(headings, rows, Some(width)), false)
    }

    #[test]
    fn a_terminal_gets_headings_over_aligned_columns() {
        let rows = rows([["a", "long", "x"], ["日本", "s", ""]]);
        assert_eq!(
            drawn(["Name", "Kind", "State"], &rows, 80),
            "NAME  KIND  STATE\na     long  x\n日本  s"
        );
    }

    #[test]
    fn a_column_without_a_value_is_left_out_on_a_terminal_alone() {
        let rows = rows([["a", "", "x"], ["b", "", "y"]]);
        let headings = ["Name", "Note", "State"];
        assert_eq!(drawn(headings, &rows, 80), "NAME  STATE\na     x\nb     y");
        assert_eq!(draw_table(headings, &rows, None), "a\t\tx\nb\t\ty");
    }

    #[test]
    fn a_pipe_gets_one_line_per_row_and_a_tab_between_cells() {
        let rows = rows([["  two\nlines", "a\tb"]]);
        assert_eq!(draw_table(["A", "B"], &rows, None), "two lines\ta b");
        assert_eq!(draw_table::<1>(["A"], &[], Some(80)), "");
    }

    #[test]
    fn a_narrow_terminal_shortens_names_and_never_ids() {
        let id = "an-id-that-somebody-copies";
        let rows = rows([["A name that is far too long for it", id]]);
        assert_eq!(
            drawn(["Name", "ID"], &rows, 42),
            format!("NAME            ID\nA name that i…  {id}")
        );
        assert!(drawn(["Name", "ID"], &rows, 5).contains(id));
    }

    #[test]
    fn a_list_without_rows_says_so_instead() {
        assert_eq!(table_or::<1>("No rows yet.", ["A"], []), "No rows yet.");
        assert_eq!(
            table_or("No rows yet.", ["A"], rows([["a"]])),
            table(["A"], rows([["a"]]))
        );
    }

    #[test]
    fn facts_name_each_value() {
        let rows = rows([["id", "x"], ["license", "MIT"]]);
        let on_terminal = render(&draw_facts(&rows, true), false);
        assert_eq!(on_terminal, "id       x\nlicense  MIT");
        assert_eq!(draw_facts(&rows, false), "id\tx\nlicense\tMIT");
    }

    #[test]
    fn only_marks_become_escape_sequences() {
        let text = format!("{} \x1b[31mevil\x1b[0m\r", Paint::Good.on("ok"));
        assert_eq!(render(&text, false), "ok [31mevil[0m");
        assert_eq!(render(&text, true), "\x1b[32mok\x1b[0m [31mevil[0m");
        let unfinished = Paint::Bad.mark().to_string() + "x";
        assert!(render(&unfinished, true).ends_with("\x1b[0m"));
    }
}
