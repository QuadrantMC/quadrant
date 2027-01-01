//! Which mod causes a problem, found by playing with some of the mods at a
//! time. This only thinks: [`Instances`](super::instance::Instances) has the
//! game to play in, and the user or a crash says how each round went.
//!
//! A [`Search`] is always in one [`Phase`]. It first makes sure that the problem
//! is there with all mods and gone without any. Then it halves: the mods stand
//! in a row, each after what it needs, so the first ones always work by
//! themselves. The shortest part of the row that has the problem ends with a mod
//! that it takes. If that mod alone doesn't have the problem, another one before
//! it takes part, and that one is found the same way.
//!
//! ```text
//! WithAll ─ yes ─▶ WithNone ─ no ─▶ Halving ─ one left ─▶ Alone ─ yes ─▶ Over
//!    │ no             │ yes            ▲                    │ no
//!    ▼                ▼                └────────────────────┘
//!   Over             Over
//! ```

mod rounds;
mod suspects;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub use rounds::{Rounds, Waits};
pub use suspects::{Suspect, Suspects};

/// How a round went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Answer {
    StillThere,
    Gone,
    Unclear,
}

/// How the game of a round crashed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Crash {
    /// The exception that ended it, with its message, if that is known.
    pub error: Option<String>,
}

impl Crash {
    /// Whether both most likely are the same crash. What has a digit in it, such
    /// as an address or a place in the world, is another each time. The rest
    /// counts, since a loader says of many mods that they failed, each time with
    /// the same exception. Crashes that don't say why can be any.
    fn is_like(&self, other: &Self) -> bool {
        fn words(crash: &Crash) -> Vec<&str> {
            let words = crash.error.iter().flat_map(|it| it.split_whitespace());
            words
                .filter(|word| !word.contains(|it: char| it.is_ascii_digit()))
                .collect()
        }
        let words_of_this = words(self);
        !words_of_this.is_empty() && words_of_this == words(other)
    }
}

/// Whether `crash` is what is looked for, after all that was `told` before it.
fn is_the_problem(crash: &Crash, told: &[Told]) -> bool {
    match told.iter().find(|it| it.answer == Answer::StillThere) {
        Some(first) => first.crash.as_ref().is_some_and(|it| it.is_like(crash)),
        None => crash.error.is_some(),
    }
}

/// A round that was answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Told {
    pub answer: Answer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crash: Option<Crash>,
}

/// What a round is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RoundKind {
    WithAll,
    WithNone,
    WithSome,
    /// Only what was found so far, with what it needs.
    Alone,
}

/// What to play next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    pub kind: RoundKind,
    /// The places of the mods that are on.
    pub on: BTreeSet<usize>,
}

/// What came of a search. The numbers are places among its suspects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The problem wasn't there with all mods, so it comes from something that
    /// the game for the search doesn't have, such as a world.
    NotHere,
    /// It is there without any mod.
    NotTheMods,
    /// It takes all of `mods` together.
    Found {
        mods: Vec<usize>,
        /// What these need, which was always there with them.
        with: Vec<usize>,
        /// Whether they were played without the others.
        is_sure: bool,
    },
    /// It is one of `mods`, and nobody could tell which. It may take all of
    /// `with` too.
    OneOf { mods: Vec<usize>, with: Vec<usize> },
}

/// Where a search is. The numbers are places in the row of units.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    WithAll,
    WithNone,
    Halving(Halving),
    Alone {
        found: Vec<usize>,
        /// Those that can take part in it if `found` alone isn't enough.
        rest: Vec<usize>,
    },
    Over(Verdict),
}

/// Looks for the shortest part of `row` that has the problem together with
/// `found`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Halving {
    found: Vec<usize>,
    row: Vec<usize>,
    /// With so many of the row the problem isn't there.
    fine: usize,
    /// With so many it is.
    broken: usize,
    /// With so many, between those two, nobody could tell.
    unclear: BTreeSet<usize>,
}

impl Halving {
    fn new(found: Vec<usize>, row: Vec<usize>) -> Self {
        Self {
            found,
            fine: 0,
            broken: row.len(),
            row,
            unclear: BTreeSet::new(),
        }
    }

    /// How many of the row to play with next: the middle of the widest gap
    /// between what was tried. `None` if there is no gap left.
    fn next(&self) -> Option<usize> {
        let mut tried = vec![self.fine];
        tried.extend(&self.unclear);
        tried.push(self.broken);
        let gaps = tried.windows(2).map(|gap| (gap[0], gap[1] - gap[0]));
        // Of equal ones the first, which has fewer mods to load.
        let (from, width) = gaps.rev().max_by_key(|(_, width)| *width)?;
        (width > 1).then_some(from + width / 2)
    }

    fn told(&mut self, count: usize, answer: Answer) {
        match answer {
            Answer::StillThere => self.broken = count,
            Answer::Gone => self.fine = count,
            Answer::Unclear => drop(self.unclear.insert(count)),
        }
        let between = self.fine + 1..self.broken;
        self.unclear.retain(|count| between.contains(count));
    }
}

/// A search with all that was answered so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Kept", into = "Kept")]
pub struct Search {
    suspects: Suspects,
    told: Vec<Told>,
    phase: Phase,
}

/// What is kept of a search. The phase follows from it.
#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    suspects: Suspects,
    told: Vec<Told>,
}

impl From<Kept> for Search {
    fn from(kept: Kept) -> Self {
        let mut search = Self::new(kept.suspects);
        for told in kept.told {
            search.tell(told);
        }
        search
    }
}

impl From<Search> for Kept {
    fn from(search: Search) -> Self {
        Self {
            suspects: search.suspects,
            told: search.told,
        }
    }
}

impl Search {
    pub fn new(suspects: Suspects) -> Self {
        Self {
            suspects,
            told: Vec::new(),
            phase: Phase::WithAll,
        }
    }

    pub fn suspects(&self) -> &[Suspect] {
        self.suspects.all()
    }

    /// See [`Suspects::needing`].
    pub fn needing(&self, place: usize) -> Vec<&Suspect> {
        self.suspects.needing(place)
    }

    /// Every round that was answered, the first one first.
    pub fn told(&self) -> &[Told] {
        &self.told
    }

    pub fn verdict(&self) -> Option<&Verdict> {
        match &self.phase {
            Phase::Over(verdict) => Some(verdict),
            _ => None,
        }
    }

    /// What to play next, or `None` once it is over.
    pub fn round(&self) -> Option<Round> {
        let (kind, units) = match &self.phase {
            Phase::WithAll => (RoundKind::WithAll, (0..self.suspects.units()).collect()),
            Phase::WithNone => (RoundKind::WithNone, Vec::new()),
            Phase::Halving(halving) => {
                let count = halving.next()?;
                let mut units = halving.found.clone();
                units.extend(&halving.row[..count]);
                (RoundKind::WithSome, units)
            }
            Phase::Alone { found, .. } => (RoundKind::Alone, found.clone()),
            Phase::Over(_) => return None,
        };
        let on = self.suspects.with_needed(&units);
        Some(Round { kind, on })
    }

    /// About how many rounds are left, with the one to play now. A second mod
    /// that takes part makes it more.
    pub fn rounds_left(&self) -> usize {
        let halvings = |count: usize| count.next_power_of_two().ilog2() as usize;
        let of_all = halvings(self.suspects.units()) + 1;
        match &self.phase {
            Phase::WithAll => 2 + of_all,
            Phase::WithNone => 1 + of_all,
            Phase::Halving(halving) => halvings(halving.broken - halving.fine) + 1,
            Phase::Alone { .. } => 1,
            Phase::Over(_) => 0,
        }
    }

    /// What `crash` answers by itself. `None` where the user has to say whether
    /// it is the problem: the game didn't crash with all mods, or in another way,
    /// or it doesn't say why.
    pub fn answer_of(&self, crash: &Crash) -> Option<Answer> {
        let is_it = is_the_problem(crash, &self.told);
        (is_it && self.verdict().is_none()).then_some(Answer::StillThere)
    }

    /// The last answer, if it is one that a crash gives by itself.
    pub fn answered_by_crash(&self) -> Option<&Told> {
        let (last, before) = self.told.split_last()?;
        let is_it = (last.crash.as_ref()).is_some_and(|crash| is_the_problem(crash, before));
        (is_it && last.answer == Answer::StillThere).then_some(last)
    }

    /// Goes on with how the [`Self::round`] went. Nothing happens once it is over.
    pub fn tell(&mut self, told: Told) {
        let answer = told.answer;
        let next = match std::mem::replace(&mut self.phase, Phase::WithAll) {
            Phase::WithAll => match answer {
                Answer::StillThere => Phase::WithNone,
                Answer::Gone => Phase::Over(Verdict::NotHere),
                Answer::Unclear => Phase::WithAll,
            },
            Phase::WithNone => match answer {
                Answer::StillThere => Phase::Over(Verdict::NotTheMods),
                // What can only be seen with some mod isn't there without it.
                Answer::Gone | Answer::Unclear => {
                    let row = (0..self.suspects.units()).collect();
                    self.settle(Halving::new(Vec::new(), row))
                }
            },
            Phase::Halving(mut halving) => {
                if let Some(count) = halving.next() {
                    halving.told(count, answer);
                }
                self.settle(halving)
            }
            Phase::Alone { found, rest } => match answer {
                Answer::StillThere => self.found(&found, true),
                Answer::Gone => self.settle(Halving::new(found, rest)),
                Answer::Unclear => self.found(&found, false),
            },
            over @ Phase::Over(_) => {
                self.phase = over;
                return;
            }
        };
        self.phase = next;
        self.told.push(told);
    }

    /// Takes the last answer back and returns it.
    pub fn undo(&mut self) -> Option<Told> {
        let last = self.told.pop()?;
        *self = Kept::from(self.clone()).into();
        Some(last)
    }

    /// What follows once `halving` knows more.
    fn settle(&self, halving: Halving) -> Phase {
        if halving.next().is_some() {
            return Phase::Halving(halving);
        }
        let Halving {
            mut found,
            row,
            fine,
            broken,
            ..
        } = halving;
        if broken - fine != 1 {
            if row.is_empty() {
                return Phase::Over(Verdict::NotTheMods);
            }
            let mods = self.suspects.members(&row[fine..broken]);
            let with = self.suspects.members(&found);
            return Phase::Over(Verdict::OneOf { mods, with });
        }
        found.push(row[fine]);
        // What it needs was there with it each time, and will be.
        let there = self.suspects.with_needed(&found);
        let is_there = |unit: &usize| self.suspects.is_in(*unit, &there);
        let rest: Vec<_> = row[..fine]
            .iter()
            .copied()
            .filter(|unit| !is_there(unit))
            .collect();
        match rest.is_empty() {
            // Nothing else was on when the problem was there.
            true => self.found(&found, true),
            false => Phase::Alone { found, rest },
        }
    }

    fn found(&self, units: &[usize], is_sure: bool) -> Phase {
        let mods = self.suspects.members(units);
        let mut with = self.suspects.with_needed(units);
        with.retain(|it| !mods.contains(it));
        Phase::Over(Verdict::Found {
            mods,
            with: with.into_iter().collect(),
            is_sure,
        })
    }
}
