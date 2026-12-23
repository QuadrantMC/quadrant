//! The snackbars shown lately, for the notifications panel to list
//! (`snackbar.ts`).

use super::{Message, SnackbarKind};

/// How many snackbars the panel remembers (`SNACKBAR_HISTORY_LIMIT`).
const HISTORY_LIMIT: usize = 5;

/// A snackbar the panel lists, and how many times it came up in a row of
/// repeats.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub id: u64,
    pub kind: SnackbarKind,
    pub message: Message,
    pub count: usize,
}

/// Every snackbar shown, oldest first: a repeat of the same message and
/// kind counts up and moves to the end, and only the newest
/// [`HISTORY_LIMIT`] are kept (`appendSnackbarHistory`).
#[derive(Debug, Default)]
pub struct History {
    entries: Vec<HistoryEntry>,
    next_id: u64,
}

impl History {
    pub fn record(&mut self, kind: SnackbarKind, message: Message) {
        let repeat = self
            .entries
            .iter()
            .position(|entry| entry.kind == kind && entry.message == message);
        match repeat {
            Some(index) => {
                let mut entry = self.entries.remove(index);
                entry.count += 1;
                self.entries.push(entry);
            }
            None => {
                self.next_id += 1;
                self.entries.push(HistoryEntry {
                    id: self.next_id,
                    kind,
                    message,
                    count: 1,
                });
            }
        }
        let excess = self.entries.len().saturating_sub(HISTORY_LIMIT);
        self.entries.drain(..excess);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_snackbar_counts_once_with_a_new_id() {
        let mut history = History::default();
        history.record(SnackbarKind::Error, "hello".into());
        assert_eq!(history.entries().len(), 1);
        assert_eq!(history.entries()[0].count, 1);
    }

    #[test]
    fn a_repeat_counts_up_and_moves_to_the_end_keeping_its_id() {
        let mut history = History::default();
        history.record(SnackbarKind::Error, "a".into());
        history.record(SnackbarKind::Error, "b".into());
        let a = history.entries()[0].id;
        history.record(SnackbarKind::Error, "a".into());
        let messages: Vec<_> = history
            .entries()
            .iter()
            .map(|e| e.message.clone())
            .collect();
        assert_eq!(messages, [Message::from("b"), Message::from("a")]);
        assert_eq!(history.entries()[1].count, 2);
        assert_eq!(history.entries()[1].id, a);
    }

    #[test]
    fn the_same_message_in_another_kind_is_another_entry() {
        let mut history = History::default();
        history.record(SnackbarKind::Error, "a".into());
        history.record(SnackbarKind::Success, "a".into());
        assert_eq!(history.entries().len(), 2);
    }

    #[test]
    fn only_the_newest_entries_are_kept() {
        let mut history = History::default();
        for i in 0..HISTORY_LIMIT + 3 {
            history.record(SnackbarKind::Neutral, format!("m{i}").into());
        }
        assert_eq!(history.entries().len(), HISTORY_LIMIT);
        assert_eq!(
            history.entries().last().unwrap().message,
            Message::from(format!("m{}", HISTORY_LIMIT + 2))
        );
        history.clear();
        assert!(history.entries().is_empty());
    }
}
