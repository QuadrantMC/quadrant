//! What the list is ordered by.

use std::cmp::Ordering;

use chrono::{DateTime, Utc};

use crate::settings::{ENTRY_ORDER, Values};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    /// What was played last comes first, then what was synced last.
    #[default]
    LastPlayed,
    Name,
    /// What was played the longest comes first.
    TimePlayed,
    /// The newest version comes first.
    Minecraft,
}

/// What an entry is ordered by.
#[derive(Clone, Copy, Debug)]
pub struct Listed<'a> {
    pub name: &'a str,
    pub minecraft: &'a str,
    pub played: Option<DateTime<Utc>>,
    pub seconds_played: u64,
    /// When it was last synced, in seconds since 1970, or 0.
    pub synced: i64,
}

impl Order {
    /// In the order the app lists them.
    pub const ALL: [Self; 4] = [
        Self::LastPlayed,
        Self::Name,
        Self::TimePlayed,
        Self::Minecraft,
    ];

    /// The stored value.
    const fn as_str(self) -> &'static str {
        match self {
            Self::LastPlayed => "lastPlayed",
            Self::Name => "name",
            Self::TimePlayed => "timePlayed",
            Self::Minecraft => "minecraft",
        }
    }

    pub fn read(values: &Values) -> Self {
        let stored = ENTRY_ORDER.read(values).unwrap_or_default();
        let mut all = Self::ALL.into_iter();
        all.find(|order| order.as_str() == stored)
            .unwrap_or_default()
    }

    pub fn write(self, values: &mut Values) {
        ENTRY_ORDER.write(values, Some(self.as_str().to_string()));
    }

    /// Of two alike, the one whose name comes first is first.
    pub fn compare(self, a: &Listed, b: &Listed) -> Ordering {
        let first = match self {
            Self::LastPlayed => (b.played, b.synced).cmp(&(a.played, a.synced)),
            Self::Name => Ordering::Equal,
            Self::TimePlayed => b.seconds_played.cmp(&a.seconds_played),
            Self::Minecraft => Release::of(b.minecraft).cmp(&Release::of(a.minecraft)),
        };
        let name = |listed: &Listed| listed.name.to_lowercase();
        first.then_with(|| name(a).cmp(&name(b)))
    }
}

/// A Minecraft version, the older one less. Snapshots that are named after the
/// year and the week come after the versions of before 2026, which is close
/// enough.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Release {
    numbers: Vec<u32>,
    stage: Stage,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Snapshot(Vec<u32>),
    PreRelease(Vec<u32>),
    Candidate(Vec<u32>),
    Released,
}

impl Release {
    fn of(version: &str) -> Self {
        let (version, stage) = match version.split_once('-') {
            Some((version, stage)) if stage.starts_with("rc") => {
                (version, Stage::Candidate(numbers(stage)))
            }
            Some((version, stage)) if stage.starts_with("pre") => {
                (version, Stage::PreRelease(numbers(stage)))
            }
            Some((version, stage)) => (version, Stage::Snapshot(numbers(stage))),
            None => (version, Stage::Released),
        };
        Self {
            numbers: numbers(version),
            stage,
        }
    }
}

fn numbers(text: &str) -> Vec<u32> {
    let digits = text.split(|c: char| !c.is_ascii_digit());
    digits.filter_map(|digits| digits.parse().ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(name: &str) -> Listed<'_> {
        Listed {
            name,
            minecraft: "1.21.1",
            played: None,
            seconds_played: 0,
            synced: 0,
        }
    }

    fn sorted<'a>(order: Order, mut all: Vec<Listed<'a>>) -> Vec<&'a str> {
        all.sort_by(|a, b| order.compare(a, b));
        all.into_iter().map(|listed| listed.name).collect()
    }

    #[test]
    fn each_order_puts_first_what_is_looked_for() {
        let at = |day: i64| Some(DateTime::UNIX_EPOCH + chrono::TimeDelta::days(day));
        let all = vec![
            Listed {
                played: at(1),
                seconds_played: 900,
                minecraft: "1.9",
                ..listed("b")
            },
            Listed {
                played: at(2),
                seconds_played: 60,
                minecraft: "1.21",
                ..listed("C")
            },
            Listed {
                synced: 5,
                minecraft: "26.1",
                ..listed("d")
            },
            listed("a"),
        ];
        assert_eq!(sorted(Order::LastPlayed, all.clone()), ["C", "b", "d", "a"]);
        assert_eq!(sorted(Order::Name, all.clone()), ["a", "b", "C", "d"]);
        assert_eq!(sorted(Order::TimePlayed, all.clone()), ["b", "C", "a", "d"]);
        assert_eq!(sorted(Order::Minecraft, all), ["d", "a", "C", "b"]);
    }

    #[test]
    fn versions_are_ordered_by_their_numbers() {
        let oldest_first = [
            "-",
            "b1.7.3",
            "1.8.9",
            "1.9",
            "1.21-pre2",
            "1.21-rc1",
            "1.21",
            "1.21.1",
            "1.21.11",
            "25w14a",
            "26.1-snapshot-2",
            "26.1",
            "26.1.2",
        ];
        for pair in oldest_first.windows(2) {
            assert!(Release::of(pair[0]) < Release::of(pair[1]), "{pair:?}");
        }
    }

    #[test]
    fn the_choice_is_kept_and_an_unknown_one_is_none() {
        let mut values = Values::new();
        assert_eq!(Order::read(&values), Order::LastPlayed);
        for order in Order::ALL {
            order.write(&mut values);
            assert_eq!(Order::read(&values), order);
        }
        values.insert("entryOrder".into(), "color".into());
        assert_eq!(Order::read(&values), Order::LastPlayed);
    }
}
