//! The notes about mods that the pack doesn't have any more: how long those are
//! away, and what is left once the time of a note is over.

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{NotesFile, read_as};
use crate::{
    fs::sha512_hex,
    models::{InstalledMod, InstalledModpack, ModNote, Note, quadrant_version},
    pack_dir::{LEGACY_MANIFEST, MANIFEST, PackDir},
};

/// In the entry of a mod that the pack doesn't have, [`Gone`].
pub(super) const GONE: &str = "gone";
/// In what is left of an entry whose note went with time, for the next sync to
/// tell that nobody deleted it.
pub(super) const EXPIRED: &str = "expired";
/// How many days at most count as seen between two looks, however long ago the
/// last one was by the clock.
const DAYS_AT_ONCE: i64 = 7;
/// How many looks stay that are in the future of the last one.
const MAX_LOOKS: usize = 10;

/// Which manifest the pack has.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Writing {
    /// The Quadrant that wrote it.
    by: String,
    /// When its file was written, if not by this one. Another may not look at the
    /// notes then, and a mod that was back and went again leaves the same text.
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<DateTime<Utc>>,
}

impl Writing {
    /// The one that this Quadrant is about to write, or wrote.
    pub(crate) fn ours() -> Self {
        Self {
            by: quadrant_version(),
            at: None,
        }
    }

    /// That of `manifest`, which is the one of `pack`.
    pub(crate) fn of(pack: &PackDir, manifest: &InstalledModpack) -> Self {
        if manifest.quadrant_version == quadrant_version() {
            return Self::ours();
        }
        let files = [MANIFEST, LEGACY_MANIFEST].map(|name| pack.path().join(name));
        let written = files.iter().find_map(|file| file.metadata().ok());
        Self {
            by: manifest.quadrant_version.clone(),
            at: written.and_then(|it| it.modified().ok()).map(Into::into),
        }
    }

    /// Whether somebody wrote it after `before` without looking at the notes. This
    /// one always looks first.
    fn is_unseen_since(&self, before: &Self) -> bool {
        *self != Self::ours()
            && (self.by != before.by || before.at.is_some() && self.at != before.at)
    }
}

/// How long the mod was away at a look.
#[derive(Clone, Serialize, Deserialize)]
struct Look {
    at: DateTime<Utc>,
    /// In seconds.
    away: i64,
}

/// How long a mod is away already. Only time that somebody saw pass counts, so
/// that no wrong clock ends it.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Gone {
    /// The last look, and before it those that were later by a clock that went
    /// back since.
    seen: Vec<Look>,
    /// The digest of the note when this began. Another one was written by a
    /// Quadrant that doesn't know of this.
    note: String,
    /// By then. After somebody else wrote it, the mod can have been back.
    manifest: Writing,
    /// Whether the account knows. See `account::library::mark`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    told: bool,
}

impl Gone {
    /// Notes that the mod of `note` is still away at `now`, in a pack that has this
    /// `manifest`.
    pub(super) fn look(&mut self, note: &Note, manifest: &Writing, now: DateTime<Utc>) {
        let note = digest(note);
        if self.note != note || manifest.is_unseen_since(&self.manifest) {
            *self = Self {
                note,
                ..Self::default()
            };
        }
        self.manifest = manifest.clone();
        self.pass(now);
    }

    /// Goes on from the last look that isn't in the future. So a clock that went
    /// back and is right again adds nothing twice, and one that goes ahead adds
    /// what it does only once.
    fn pass(&mut self, now: DateTime<Utc>) {
        let before = self.seen.iter().filter(|it| it.at <= now);
        let before = before.max_by_key(|it| it.at).map_or(0, |it| {
            let since = (now - it.at).min(TimeDelta::days(DAYS_AT_ONCE));
            it.away.saturating_add(since.num_seconds())
        });
        let away = self.away_secs().max(before);
        self.seen.retain(|it| it.at > now);
        self.seen.truncate(MAX_LOOKS - 1);
        self.seen.push(Look { at: now, away });
    }

    fn away_secs(&self) -> i64 {
        self.seen.last().map_or(0, |it| it.away.max(0))
    }

    pub(super) fn away(&self) -> TimeDelta {
        TimeDelta::try_seconds(self.away_secs()).unwrap_or(TimeDelta::MAX)
    }
}

pub(super) fn digest(note: &Note) -> String {
    sha512_hex(json!(note).to_string().as_bytes())[..16].to_string()
}

/// The time that a change to a pack happens at, for its notes.
pub(crate) fn now() -> DateTime<Utc> {
    #[cfg(test)]
    if let Some(now) = TEST_CLOCK.get() {
        return now;
    }
    Utc::now()
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_CLOCK: std::cell::Cell<Option<DateTime<Utc>>> = const { std::cell::Cell::new(None) };
}

/// The entry of a mod that the pack doesn't have, maybe without its note when the
/// time of that was over.
pub(crate) struct Left {
    pub entry: InstalledMod,
    pub is_told: bool,
    pub away: TimeDelta,
}

pub(super) fn gone_of(entry: &Value) -> Gone {
    entry.get(GONE).and_then(read_as).unwrap_or_default()
}

impl NotesFile {
    /// The entries about mods that aren't in `pack` at `now`, which has this
    /// `manifest`.
    pub fn left(
        &self,
        pack: &InstalledModpack,
        manifest: &Writing,
        now: DateTime<Utc>,
    ) -> Vec<Left> {
        let entries = self.root.get("mods").and_then(Value::as_array);
        let left = entries.into_iter().flatten().filter_map(|it| {
            let note = read_as::<ModNote>(it)?;
            let has_note = !note.note.is_empty();
            let is_left = !pack.mods.iter().any(|entry| note.is_of(entry));
            if !is_left || !has_note && it.get(EXPIRED).is_none() {
                return None;
            }
            let mut gone = gone_of(it);
            match has_note {
                true => gone.look(&note.note, manifest, now),
                false => gone.pass(now),
            }
            Some(Left {
                is_told: gone.told,
                away: gone.away(),
                entry: InstalledMod::minimal(note.id, note.source, String::new()),
            })
        });
        left.collect()
    }

    /// The mods whose note went while they were away, and that no sync was about
    /// since.
    pub fn expired(&self) -> Vec<InstalledMod> {
        let entries = self.root.get("mods").and_then(Value::as_array);
        let expired = entries.into_iter().flatten();
        let expired = expired.filter(|it| it.get(EXPIRED).is_some());
        let expired = expired.filter_map(read_as::<ModNote>);
        expired
            .map(|it| InstalledMod::minimal(it.id, it.source, String::new()))
            .collect()
    }

    /// Notes that the account knows at `now` that this mod left the pack, which has
    /// this `manifest`. That was all that an entry without a note was for.
    pub fn set_told(&mut self, entry: &InstalledMod, manifest: &Writing, now: DateTime<Utc>) {
        self.change_entry(entry, |it| {
            let Some(ModNote { note, .. }) = read_as(it) else {
                return true;
            };
            let mut gone = gone_of(it);
            gone.look(&note, manifest, now);
            gone.told = true;
            it[GONE] = json!(gone);
            !note.is_empty()
        });
    }

    /// Notes that a sync brought what the account has for a mod that is back.
    pub fn forget_expired(&mut self, entry: &InstalledMod) {
        self.change_entry(entry, |it| {
            if let Some(it) = it.as_object_mut() {
                it.remove(EXPIRED);
            }
            read_as::<ModNote>(it).is_some_and(|it| !it.note.is_empty())
        });
    }

    /// Changes the entry of a mod, which goes if `change` says that it doesn't
    /// stay.
    fn change_entry(&mut self, entry: &InstalledMod, change: impl Fn(&mut Value) -> bool) {
        let Some(mods) = self.root.get_mut("mods").and_then(Value::as_array_mut) else {
            return;
        };
        mods.retain_mut(|it| {
            let is_it = read_as::<ModNote>(it).is_some_and(|it| it.is_of(entry));
            !is_it || change(it)
        });
        if mods.is_empty() {
            self.root.remove("mods");
        }
    }
}
