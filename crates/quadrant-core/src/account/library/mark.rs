//! What computers tell each other about a note whose mod left the modpack.
//!
//! The note has to leave the account too once its time is over, but one computer
//! can't know whether another still has the mod. So it asks: beside the note it
//! writes since when the mod is gone ([`Mark::Gone`]). Whoever has the mod
//! answers with [`Mark::Here`]. Without an answer for [`DAYS_KEPT`] days, the next
//! computer that syncs deletes the note from the account.
//!
//! Every deletion of a mod is asked about once, which the notes file remembers,
//! so nobody goes on asking somebody who goes on answering. The question is about
//! the note as it was: whoever edits it answers too, also a Quadrant that knows
//! nothing of this. The dates are those of the API's own clock.

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{item::Item, memory::digest_of};
use crate::pack_dir::DAYS_KEPT;

/// Where it is, beside `note`.
const MARK: &str = "mod";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "camelCase")]
pub enum Mark {
    Gone {
        since: DateTime<Utc>,
        /// The digest of the note that this is about.
        note: String,
    },
    Here,
}

/// What this computer knows of the mod that an item is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfMod {
    Here,
    /// It left the modpack. `is_told` once the account knows.
    Gone {
        is_told: bool,
    },
    /// The modpack never had it here, or so long ago that nothing is left.
    Unknown,
}

impl Mark {
    pub fn of(value: &Value) -> Option<Self> {
        Self::deserialize(value.get(MARK)?).ok()
    }

    pub fn put(&self, value: &mut Value) {
        value[MARK] = json!(self);
    }

    pub fn gone(note: &Item, since: DateTime<Utc>) -> Self {
        let note = digest_of(&note.value());
        Self::Gone { since, note }
    }

    /// For how long the mod of `note` is gone, if that is what it says. A date in
    /// the future isn't one.
    fn gone_for(&self, note: &Item, now: DateTime<Utc>) -> Option<TimeDelta> {
        match self {
            Self::Gone { since, note: of } if *of == digest_of(&note.value()) => {
                Some(now - *since).filter(|it| *it >= TimeDelta::zero())
            }
            _ => None,
        }
    }

    /// Whether nobody had the mod of `note` for so long that the note goes.
    pub fn is_over(&self, note: &Item, now: DateTime<Utc>) -> bool {
        let is_long = |it: TimeDelta| it >= TimeDelta::days(DAYS_KEPT);
        self.gone_for(note, now).is_some_and(is_long)
    }

    /// What has to be there instead of `there`, once the item is `note`.
    pub fn instead_of(
        there: Option<&Self>,
        note: &Item,
        of_mod: OfMod,
        now: DateTime<Utc>,
    ) -> Option<Self> {
        match (of_mod, there) {
            (OfMod::Here, Some(Self::Gone { .. })) => Some(Self::Here),
            (OfMod::Here | OfMod::Unknown, _) => None,
            (OfMod::Gone { is_told: true }, Some(Self::Here)) => None,
            (OfMod::Gone { .. }, there) => {
                let is_asked = there.is_some_and(|it| it.gone_for(note, now).is_some());
                (!is_asked).then(|| Self::gone(note, now))
            }
        }
    }
}

/// `value` without what changes with time, to recognize it.
pub fn without_mark(value: &Value) -> Value {
    let mut value = value.clone();
    value.as_object_mut().map(|it| it.remove(MARK));
    value
}
