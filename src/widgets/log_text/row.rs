//! How a line looks.

use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, HighlightStyle, IntoElement, ParentElement as _, Pixels, Styled as _,
    StyledText, TextLayout, div,
};
use quadrant_core::models::LogLevel;

use super::lines::Lines;
use crate::{fonts, theme};

/// How much of a line is drawn. Some mods print a megabyte in one.
const DRAWN: usize = 4096;

/// A line on the screen.
pub(super) struct Drawn {
    pub line: u64,
    pub bounds: Bounds<Pixels>,
    pub layout: TextLayout,
    /// The end of the part of the line that is drawn, if there is more.
    pub cut: Option<usize>,
}

/// Draws the line in a row, which is in `drawn` from then on.
pub(super) fn row(
    lines: &Lines,
    row: usize,
    drawn: &Rc<RefCell<Vec<Drawn>>>,
    cx: &App,
) -> AnyElement {
    let Some((number, line)) = lines.in_row(row) else {
        return div().into_any_element();
    };
    let p = theme::palette();
    let color = match line.level {
        Some(LogLevel::Error) => p.text_danger,
        Some(LogLevel::Warning) => p.warning_text,
        Some(LogLevel::Info) => p.text,
        Some(LogLevel::Debug) | None => p.text_muted,
    };
    let cut = (line.text.len() > DRAWN).then(|| line.text.floor_char_boundary(DRAWN));
    let end = cut.unwrap_or(line.text.len());
    let text = match cut {
        Some(end) => format!("{}…", &line.text[..end]),
        None => line.text.clone(),
    };
    let found = lines.found_in(number);
    let marks = marks(end, &found, lines.selected_in(number));
    let highlights = marks.into_iter().map(|(range, mark)| {
        let (color, background) = match mark {
            Mark::Selected => (p.on_primary, p.primary),
            Mark::Current => (p.surface, p.warning_text),
            Mark::Found => (p.text, theme::mix(p.surface, p.warning_text, 0.25)),
        };
        let style = HighlightStyle {
            color: Some(color.into()),
            background_color: Some(background.into()),
            ..Default::default()
        };
        (range, style)
    });
    let text = StyledText::new(text).with_highlights(highlights);
    let (layout, drawn) = (text.layout().clone(), drawn.clone());
    fonts::in_log_font(div(), cx)
        .w_full()
        .px_4()
        .text_color(color)
        .child(text)
        .on_children_prepainted(move |bounds, _, _| {
            drawn
                .borrow_mut()
                .extend(bounds.first().map(|bounds| Drawn {
                    line: number,
                    bounds: *bounds,
                    layout: layout.clone(),
                    cut,
                }));
        })
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Selected,
    Current,
    Found,
}

/// The parts of the first `end` bytes of a line that look different, in order.
/// A selection covers what was found.
fn marks(
    end: usize,
    found: &[(Range<usize>, bool)],
    selected: Range<usize>,
) -> Vec<(Range<usize>, Mark)> {
    let cut = |range: Range<usize>| range.start.min(end)..range.end.min(end);
    let selected = cut(selected);
    let mut marks = Vec::new();
    for (range, is_current) in found {
        let range = cut(range.clone());
        let mark = if *is_current {
            Mark::Current
        } else {
            Mark::Found
        };
        marks.push((range.start..range.end.min(selected.start), mark));
        marks.push((range.start.max(selected.end)..range.end, mark));
    }
    marks.push((selected, Mark::Selected));
    marks.retain(|(range, _)| range.start < range.end);
    marks.sort_by_key(|(range, _)| range.start);
    marks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_found_is_covered_by_the_selection() {
        let found = [(0..4, false), (6..10, true), (12..20, false)];
        assert_eq!(
            marks(15, &found, 2..8),
            [
                (0..2, Mark::Found),
                (2..8, Mark::Selected),
                (8..10, Mark::Current),
                (12..15, Mark::Found),
            ]
        );
        assert_eq!(marks(3, &[(1..2, false)], 0..0), [(1..2, Mark::Found)]);
        assert_eq!(marks(20, &[(1..9, true)], 3..4).len(), 3);
    }
}
