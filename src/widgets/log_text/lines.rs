//! What a [`LogText`](super::LogText) shows, without how it looks: its lines, what was
//! searched for in them and what is selected. A line keeps its number for as
//! long as the log is open, so a selection stays where it is while old lines go
//! and new ones come.

use std::{collections::VecDeque, ops::Range};

use quadrant_core::{launcher::logs::Search, models::LogLine};

/// As many as the host keeps of a game that runs.
const KEPT: usize = 5000;

/// Before a character of a line, or after its last.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Place {
    pub line: u64,
    /// In bytes.
    pub at: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Selection {
    anchor: Place,
    head: Place,
}

/// Where the keyboard moves the end of a selection to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Motion {
    Left,
    Right,
    /// So many lines, up if negative.
    Lines(isize),
    LineStart,
    LineEnd,
    Start,
    End,
}

/// The rows that [`Lines::add`] changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Change {
    pub gone_at_start: usize,
    pub added_at_end: usize,
}

/// One occurrence of the text that was searched for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Match {
    line: u64,
    /// Which one in its line.
    nth: usize,
}

#[derive(Default)]
pub(super) struct Lines {
    all: VecDeque<LogLine>,
    /// The number of the first one that is still there.
    first: u64,
    /// How many there can be.
    room: usize,
    errors_only: bool,
    /// The numbers of those that are errors, while only they are shown.
    errors: VecDeque<u64>,
    search: Search,
    /// The lines on show with the text, and how often each has it.
    matching: VecDeque<(u64, usize)>,
    current: Option<Match>,
    selection: Option<Selection>,
}

impl Lines {
    /// Shows `lines` instead of what was there.
    pub fn replace(&mut self, lines: Vec<LogLine>) {
        self.first = self.end();
        self.room = lines.len().max(KEPT);
        self.all = lines.into_iter().map(without_tabs).collect();
        self.selection = None;
        self.look_again();
    }

    /// Adds newer lines, for which old ones go once there are too many.
    pub fn add(&mut self, lines: impl IntoIterator<Item = LogLine>) -> Change {
        let before = self.rows();
        let start = self.end();
        self.all.extend(lines.into_iter().map(without_tabs));
        self.look_at(start..self.end());
        let added = self.rows() - before;

        let extra = self.all.len().saturating_sub(self.room.max(KEPT));
        self.all.drain(..extra);
        self.first += extra as u64;
        let before = self.rows_before(self.first);
        while self.errors.front().is_some_and(|line| *line < self.first) {
            self.errors.pop_front();
        }
        while self.matching.front().is_some_and(|m| m.0 < self.first) {
            self.matching.pop_front();
        }
        self.current = self.current.filter(|current| current.line >= self.first);
        let start = Place {
            line: self.first,
            at: 0,
        };
        self.selection = self
            .selection
            .filter(|selection| selection.anchor.max(selection.head) > start)
            .map(|selection| Selection {
                anchor: selection.anchor.max(start),
                head: selection.head.max(start),
            });
        Change {
            gone_at_start: if self.errors_only { before } else { extra },
            added_at_end: added,
        }
    }

    /// How many errors that aren't there any more are still counted as rows.
    fn rows_before(&self, line: u64) -> usize {
        self.errors.partition_point(|error| *error < line)
    }

    fn end(&self) -> u64 {
        self.first + self.all.len() as u64
    }

    pub fn show_errors_only(&mut self, errors_only: bool) {
        self.errors_only = errors_only;
        self.selection = None;
        self.look_again();
    }

    pub fn errors_only(&self) -> bool {
        self.errors_only
    }

    pub fn search(&mut self, text: &str) {
        self.search = Search::new(text, false);
        self.look_again();
    }

    fn look_again(&mut self) {
        self.errors.clear();
        self.matching.clear();
        self.current = None;
        self.look_at(self.first..self.end());
    }

    fn look_at(&mut self, lines: Range<u64>) {
        let errors = Search::new("", true);
        for number in lines {
            let line = &self.all[(number - self.first) as usize];
            if self.errors_only {
                if !errors.passes(line) {
                    continue;
                }
                self.errors.push_back(number);
            }
            let count = self.search.found_in(&line.text).count();
            if count > 0 {
                self.matching.push_back((number, count));
            }
        }
    }

    pub fn rows(&self) -> usize {
        if self.errors_only {
            self.errors.len()
        } else {
            self.all.len()
        }
    }

    /// The line in a row, with its number.
    pub fn in_row(&self, row: usize) -> Option<(u64, &LogLine)> {
        let number = if self.errors_only {
            *self.errors.get(row)?
        } else {
            self.first + row as u64
        };
        Some((number, self.get(number)?))
    }

    fn get(&self, number: u64) -> Option<&LogLine> {
        let at = number.checked_sub(self.first)?;
        self.all.get(usize::try_from(at).ok()?)
    }

    pub fn text(&self, number: u64) -> &str {
        self.get(number).map_or("", |line| &line.text)
    }

    /// The row of a line, or of the next one that has one.
    pub fn row_of(&self, number: u64) -> usize {
        if self.errors_only {
            self.rows_before(number)
        } else {
            number.saturating_sub(self.first) as usize
        }
    }

    /// Which match is the current one, from 1, and how many there are.
    pub fn found(&self) -> Option<(usize, usize)> {
        if !self.search.has_text() {
            return None;
        }
        let count = |matching: &(u64, usize)| matching.1;
        let current = self.current.map_or(0, |current| {
            let before = self.matching.iter();
            let before = before.take_while(|matching| matching.0 < current.line);
            before.map(count).sum::<usize>() + current.nth + 1
        });
        Some((current, self.matching.iter().map(count).sum()))
    }

    /// Goes to the next match, or the one before. The first time that is the
    /// next one from the line `from` on. After the last one comes the first.
    pub fn go_to_match(&mut self, forward: bool, from: u64) -> Option<Place> {
        let last = self.matching.len().checked_sub(1)?;
        let start = self.current.unwrap_or(Match { line: from, nth: 0 });
        let at = self.matching.partition_point(|m| m.0 < start.line);
        let here = self.matching.get(at).filter(|m| m.0 == start.line);
        let whole = |at: usize, forward: bool| {
            let (line, count) = self.matching[at];
            let nth = if forward { 0 } else { count - 1 };
            Match { line, nth }
        };
        let next = match (self.current, here) {
            (Some(current), Some(here)) if forward && current.nth + 1 < here.1 => Match {
                nth: current.nth + 1,
                ..current
            },
            (Some(current), Some(_)) if !forward && current.nth > 0 => Match {
                nth: current.nth - 1,
                ..current
            },
            (Some(_), Some(_)) if forward => whole(if at == last { 0 } else { at + 1 }, true),
            (None, _) if forward => whole(if at > last { 0 } else { at }, true),
            _ => whole(at.checked_sub(1).unwrap_or(last), false),
        };
        self.current = Some(next);
        self.current_range().map(|(line, range)| Place {
            line,
            at: range.start,
        })
    }

    /// Marks all matches alike again.
    pub fn leave_match(&mut self) {
        self.current = None;
    }

    fn current_range(&self) -> Option<(u64, Range<usize>)> {
        let Match { line, nth } = self.current?;
        let range = self.search.found_in(self.text(line)).nth(nth)?;
        Some((line, range))
    }

    /// Where the text is in the line, and which of that is the current match.
    pub fn found_in(&self, number: u64) -> Vec<(Range<usize>, bool)> {
        let current = self.current.filter(|current| current.line == number);
        self.search
            .found_in(self.text(number))
            .enumerate()
            .map(|(nth, range)| (range, current.is_some_and(|current| current.nth == nth)))
            .collect()
    }

    pub fn select_from(&mut self, place: Place) {
        self.selection = Some(Selection {
            anchor: place,
            head: place,
        });
    }

    /// Moves the end of the selection. Without one, it starts here.
    pub fn select_to(&mut self, head: Place) {
        let anchor = self.selection.map_or(head, |selection| selection.anchor);
        self.selection = Some(Selection { anchor, head });
    }

    /// The word around the character after `place`, or that character alone.
    pub fn select_word(&mut self, place: Place) {
        let text = self.text(place.line);
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let Some(clicked) = text[place.at..].chars().next() else {
            return self.select_line(place.line);
        };
        let mut range = place.at..place.at + clicked.len_utf8();
        if is_word(clicked) {
            let before = text[..range.start].char_indices().rev();
            let before = before.take_while(|(_, c)| is_word(*c)).last();
            range.start = before.map_or(range.start, |(at, _)| at);
            let mut after = text[range.end..].char_indices();
            let after = after.find(|(_, c)| !is_word(*c));
            range.end = after.map_or(text.len(), |(at, _)| range.end + at);
        }
        self.select_range(place.line, range);
    }

    pub fn select_line(&mut self, line: u64) {
        self.select_range(line, 0..self.text(line).len());
    }

    fn select_range(&mut self, line: u64, range: Range<usize>) {
        self.selection = Some(Selection {
            anchor: Place {
                line,
                at: range.start,
            },
            head: Place {
                line,
                at: range.end,
            },
        });
    }

    pub fn select_all(&mut self) {
        let end = self.last_place();
        self.selection = self.in_row(0).map(|(line, _)| Selection {
            anchor: Place { line, at: 0 },
            head: end,
        });
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    fn last_place(&self) -> Place {
        let last = self.rows().checked_sub(1).and_then(|row| self.in_row(row));
        last.map_or(Place::default(), |(line, last)| Place {
            line,
            at: last.text.len(),
        })
    }

    /// Moves the end of the selection as the keyboard says, and returns where it
    /// is then. Without a selection, one starts at the current match, or else at
    /// the line `from`.
    pub fn extend(&mut self, motion: Motion, from: u64) -> Place {
        if self.selection.is_none() {
            let start = match self.current_range() {
                Some((line, range)) => Place {
                    line,
                    at: range.start,
                },
                None => Place { line: from, at: 0 },
            };
            self.select_from(start);
        }
        let head = self.selection.map_or(Place::default(), |s| s.head);
        let head = self.moved(head, motion);
        self.select_to(head);
        head
    }

    fn moved(&self, from: Place, motion: Motion) -> Place {
        let text = self.text(from.line);
        let row = self.row_of(from.line);
        let last = self.rows().saturating_sub(1);
        match motion {
            Motion::Left => match text[..from.at].char_indices().next_back() {
                Some((at, _)) => Place { at, ..from },
                None if row == 0 => from,
                None => self.end_of(row - 1),
            },
            Motion::Right => match text[from.at..].chars().next() {
                Some(next) => Place {
                    at: from.at + next.len_utf8(),
                    ..from
                },
                None if row >= last => from,
                None => self.start_of(row + 1),
            },
            Motion::Lines(count) => {
                let to = row.saturating_add_signed(count);
                if row == 0 && count < 0 {
                    return self.start_of(0);
                }
                if row >= last && count > 0 {
                    return self.last_place();
                }
                let column = text[..from.at].chars().count();
                let start = self.start_of(to.min(last));
                let text = self.text(start.line);
                let at = text.char_indices().nth(column);
                Place {
                    at: at.map_or(text.len(), |(at, _)| at),
                    ..start
                }
            }
            Motion::LineStart => Place { at: 0, ..from },
            Motion::LineEnd => Place {
                at: text.len(),
                ..from
            },
            Motion::Start => self.start_of(0),
            Motion::End => self.last_place(),
        }
    }

    fn start_of(&self, row: usize) -> Place {
        let line = self.in_row(row).map_or(self.first, |(line, _)| line);
        Place { line, at: 0 }
    }

    fn end_of(&self, row: usize) -> Place {
        let start = self.start_of(row);
        Place {
            at: self.text(start.line).len(),
            ..start
        }
    }

    pub fn selected(&self) -> Option<Range<Place>> {
        let Selection { anchor, head } = self.selection?;
        (anchor != head).then(|| anchor.min(head)..anchor.max(head))
    }

    pub fn selected_in(&self, number: u64) -> Range<usize> {
        let Some(selected) = self.selected() else {
            return 0..0;
        };
        if number < selected.start.line || number > selected.end.line {
            return 0..0;
        }
        let start = if number == selected.start.line {
            selected.start.at
        } else {
            0
        };
        let end = if number == selected.end.line {
            selected.end.at
        } else {
            self.text(number).len()
        };
        start..end
    }

    /// The part of the lines on show that is selected.
    pub fn selected_text(&self) -> Option<String> {
        self.selected().map(|selected| self.text_in(selected))
    }

    /// The lines on show from `line` on.
    pub fn text_from(&self, line: u64) -> String {
        self.text_in(Place { line, at: 0 }..self.last_place())
    }

    pub fn whole_text(&self) -> String {
        self.text_from(self.first)
    }

    fn text_in(&self, range: Range<Place>) -> String {
        let mut text = String::new();
        let first = self.row_of(range.start.line);
        for row in first..self.rows() {
            let Some((number, line)) = self.in_row(row) else {
                break;
            };
            if number > range.end.line {
                break;
            }
            if row > first {
                text.push('\n');
            }
            let start = if number == range.start.line {
                range.start.at
            } else {
                0
            };
            let end = if number == range.end.line {
                range.end.at
            } else {
                line.text.len()
            };
            text.push_str(line.text.get(start..end).unwrap_or_default());
        }
        text
    }
}

/// Fonts have no picture of a tab.
fn without_tabs(line: LogLine) -> LogLine {
    if !line.text.contains('\t') {
        return line;
    }
    LogLine {
        text: line.text.replace('\t', "    "),
        ..line
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::LogLevel;

    use super::*;

    fn line(text: &str) -> LogLine {
        LogLine {
            level: text.starts_with('!').then_some(LogLevel::Error),
            text: text.to_string(),
        }
    }

    fn lines(text: &str) -> Lines {
        let mut lines = Lines::default();
        lines.replace(text.lines().map(line).collect());
        lines
    }

    fn at(line: u64, at: usize) -> Place {
        Place { line, at }
    }

    fn selected(lines: &mut Lines, from: Place, to: Place) -> String {
        lines.select_from(from);
        lines.select_to(to);
        lines.selected_text().unwrap_or_default()
    }

    #[test]
    fn a_part_is_selected_in_either_direction() {
        let mut lines = lines("one\ntwo\n\tthree");
        assert_eq!(selected(&mut lines, at(0, 1), at(2, 6)), "ne\ntwo\n    th");
        assert_eq!(selected(&mut lines, at(2, 6), at(0, 1)), "ne\ntwo\n    th");
        assert_eq!(
            [0, 1, 2, 3].map(|line| lines.selected_in(line)),
            [1..3, 0..3, 0..6, 0..0]
        );
        lines.select_from(at(1, 1));
        assert_eq!(lines.selected_text(), None);
        lines.select_all();
        assert_eq!(lines.selected_text().unwrap(), "one\ntwo\n    three");
        assert_eq!(lines.text_from(1), "two\n    three");
    }

    #[test]
    fn a_double_click_selects_a_word_and_a_sign_alone() {
        let mut lines = lines("a.Блок_1(C:58)");
        let mut word = |byte| {
            lines.select_word(at(0, byte));
            lines.selected_text().unwrap_or_default()
        };
        assert_eq!(word(4), "Блок_1");
        assert_eq!(word(2), "Блок_1");
        assert_eq!(word(0), "a");
        assert_eq!(word(12), "(");
        assert_eq!(word(13), "C");
        assert_eq!(word(16), "58");
        // Past the end of the line it is the whole line.
        assert_eq!(word(18), "a.Блок_1(C:58)");
    }

    #[test]
    fn the_keyboard_moves_the_end_of_a_selection() {
        let mut lines = lines("пів\n\nlonger");
        let mut go = |motion| lines.extend(motion, 0);
        assert_eq!(go(Motion::Right), at(0, 2));
        assert_eq!(go(Motion::LineEnd), at(0, 6));
        assert_eq!(go(Motion::Right), at(1, 0));
        assert_eq!(go(Motion::Left), at(0, 6));
        assert_eq!(go(Motion::Lines(2)), at(2, 3));
        assert_eq!(go(Motion::Lines(-1)), at(1, 0));
        assert_eq!(go(Motion::Lines(9)), at(2, 0));
        assert_eq!(go(Motion::Lines(1)), at(2, 6));
        assert_eq!(go(Motion::Right), at(2, 6));
        assert_eq!(go(Motion::Lines(-9)), at(0, 6));
        assert_eq!(go(Motion::LineStart), at(0, 0));
        assert_eq!(go(Motion::Left), at(0, 0));
        assert_eq!(go(Motion::End), at(2, 6));
        assert_eq!(lines.selected_text().unwrap(), "пів\n\nlonger");
    }

    #[test]
    fn matches_are_counted_and_gone_through_in_a_circle() {
        let mut lines = lines("iris\nb\nIris and iris\nc iris");
        assert_eq!(lines.found(), None);
        lines.search("iris");
        assert_eq!(lines.found(), Some((0, 4)));
        // From what is on the screen on.
        assert_eq!(lines.go_to_match(true, 1), Some(at(2, 0)));
        assert_eq!(lines.found(), Some((2, 4)));
        assert_eq!(lines.found_in(2), [(0..4, true), (9..13, false)]);
        let places: Vec<_> = (0..4)
            .map(|_| lines.go_to_match(true, 0).unwrap())
            .collect();
        assert_eq!(places, [at(2, 9), at(3, 2), at(0, 0), at(2, 0)]);
        assert_eq!(lines.go_to_match(false, 0), Some(at(0, 0)));
        assert_eq!(lines.go_to_match(false, 0), Some(at(3, 2)));
        // Selecting with the keyboard starts there.
        lines.extend(Motion::LineEnd, 0);
        assert_eq!(lines.selected_text().unwrap(), "iris");

        lines.search("iris");
        assert_eq!(lines.go_to_match(false, 2), Some(at(0, 0)));
        lines.search("nowhere");
        assert_eq!(lines.go_to_match(true, 0), None);
        assert_eq!(lines.found(), Some((0, 0)));
    }

    #[test]
    fn only_errors_are_shown_searched_and_copied() {
        let mut lines = lines("a x\n!b x\nc\n!d x");
        lines.search("x");
        lines.show_errors_only(true);
        assert_eq!((lines.rows(), lines.found()), (2, Some((0, 2))));
        assert_eq!(lines.in_row(1).unwrap().0, 3);
        assert_eq!(lines.row_of(2), 1);
        lines.select_all();
        assert_eq!(lines.selected_text().unwrap(), "!b x\n!d x");
        assert_eq!(lines.whole_text(), "!b x\n!d x");
        let change = lines.add([line("e"), line("!f")]);
        assert_eq!((change.gone_at_start, change.added_at_end), (0, 1));
        lines.show_errors_only(false);
        assert_eq!((lines.rows(), lines.selected()), (6, None));
    }

    #[test]
    fn a_selection_and_a_match_stay_while_old_lines_go() {
        let mut lines = Lines::default();
        lines.replace((0..KEPT).map(|at| line(&format!("line {at}"))).collect());
        lines.search("line 7");
        assert_eq!(lines.go_to_match(true, 0), Some(at(7, 0)));
        assert_eq!(selected(&mut lines, at(7, 5), at(9, 0)), "7\nline 8\n");
        let more = |count: usize| (0..count).map(|_| line("!more"));
        let change = lines.add(more(3));
        assert_eq!((change.gone_at_start, change.added_at_end), (3, 3));
        assert_eq!(lines.rows(), KEPT);
        assert_eq!(lines.found().unwrap().0, 1);
        assert_eq!(lines.selected_text().unwrap(), "7\nline 8\n");
        assert_eq!(lines.row_of(7), 4);
        // What went is no longer selected.
        lines.add(more(5));
        assert_eq!(lines.selected_text().unwrap(), "line 8\n");
        assert_eq!(lines.found().unwrap().0, 0);
        lines.add(more(1));
        assert_eq!(lines.selected_text(), None);

        // With only errors on show, only those that go are counted.
        lines.show_errors_only(true);
        assert_eq!(lines.rows(), 9);
        let change = lines.add(more(KEPT));
        assert_eq!((change.gone_at_start, change.added_at_end), (9, KEPT));
    }

    #[test]
    fn a_log_that_was_longer_to_begin_with_is_not_cut() {
        let mut lines = Lines::default();
        lines.replace(vec![line("a"); KEPT + 10]);
        let change = lines.add([line("b")]);
        assert_eq!((change.gone_at_start, change.added_at_end), (1, 1));
    }
}
