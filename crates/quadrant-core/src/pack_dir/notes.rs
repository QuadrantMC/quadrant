//! What the user wrote down about a pack and its mods. It is in a
//! hidden file of its own beside the rules: a Quadrant that only knows those
//! writes them again without the rest. The folder takes it along when the pack
//! is renamed, duplicated, deleted or brought back.

use std::{io::ErrorKind, path::Path};

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{DAYS_KEPT, PackDir, PacksLock};
use crate::{
    Result,
    fs::{
        folders::{free_path, numbered},
        write_file_atomically,
    },
    models::{InstalledMod, ModNote, Note, PackNotes},
};

const NOTES: &str = ".quadrantNotes.json";
/// In the file, [`NotesFile::synced`].
const SYNCED: &str = "synced";
/// In the file, [`NotesFile::owner`].
const OWNER: &str = "syncedWith";
/// In the entry of a mod that the pack doesn't have, [`Gone`].
const GONE: &str = "gone";
/// In what is left of an entry whose note went with time, for the next sync to
/// tell that nobody deleted it.
const EXPIRED: &str = "expired";
/// For how many days a note is known to go soon before it does.
const DAYS_DUE: i64 = 7;
/// How many notes stay about mods that the pack doesn't have.
const MAX_WITHOUT_MOD: usize = 500;

/// How long a mod is away already.
#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Gone {
    since: Option<DateTime<Utc>>,
    /// When it was first seen that the note goes within [`DAYS_DUE`] days. It
    /// stays for that long after, as a wrong clock can be all that says so.
    #[serde(skip_serializing_if = "Option::is_none")]
    due: Option<DateTime<Utc>>,
    /// Whether the account knows. See `account::library::mark`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    told: bool,
}

impl Gone {
    /// Notes the time and returns whether the note's is over. A date in the
    /// future is from a wrong clock and counts as now.
    fn is_over(&mut self, now: DateTime<Utc>) -> bool {
        let past = |date: Option<DateTime<Utc>>| date.filter(|date| *date <= now);
        let away = now - *self.since.insert(past(self.since).unwrap_or(now));
        if away < TimeDelta::days(DAYS_KEPT - DAYS_DUE) {
            return false;
        }
        let due = *self.due.insert(past(self.due).unwrap_or(now));
        away >= TimeDelta::days(DAYS_KEPT) && now - due >= TimeDelta::days(DAYS_DUE)
    }
}

/// The entry of a mod that the pack doesn't have, maybe without its note when the
/// time of that was over.
pub(crate) struct Left {
    pub entry: InstalledMod,
    pub is_told: bool,
}

/// The file as it is, so that what this Quadrant can't read stays in it.
pub(crate) struct NotesFile {
    root: Map<String, Value>,
    /// As it was read, unless there was none.
    before: Option<Map<String, Value>>,
}

impl NotesFile {
    /// `None` of a damaged one.
    fn read(path: &Path) -> Result<Option<Self>> {
        let raw = match std::fs::read(path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Some(Self::new())),
            Err(error) => return Err(error.into()),
        };
        let root: Map<_, _> = match serde_json::from_slice(&raw) {
            Ok(root) => root,
            Err(error) => {
                log::warn!("{} is damaged: {error}", path.display());
                return Ok(None);
            }
        };
        let is_known = root.get("mods").is_none_or(Value::is_array)
            && root.get("pack").is_none_or(Value::is_object);
        Ok(is_known.then(|| Self {
            before: Some(root.clone()),
            root,
        }))
    }

    fn new() -> Self {
        Self {
            root: Map::new(),
            before: None,
        }
    }

    /// What the last sync left here to recognize these notes by. Notes that come
    /// back from elsewhere, or new ones of a pack that was deleted, have another
    /// or none.
    pub fn synced(&self) -> Option<&str> {
        self.root.get(SYNCED).and_then(Value::as_str)
    }

    pub fn set_synced(&mut self, synced: Option<String>) {
        match synced {
            Some(synced) => drop(self.root.insert(SYNCED.into(), synced.into())),
            None => drop(self.root.remove(SYNCED)),
        }
    }

    /// The account that has them since the last sync.
    pub fn owner(&self) -> Option<&str> {
        self.root.get(OWNER).and_then(Value::as_str)
    }

    pub fn set_owner(&mut self, account: &str) {
        self.root.insert(OWNER.into(), account.into());
    }

    /// The mods that somebody wrote a note about, in the pack or not.
    pub fn noted(&self) -> impl Iterator<Item = InstalledMod> {
        let notes = self.mods().filter(|it| !it.note.is_empty());
        notes.map(|it| InstalledMod::minimal(it.id, it.source, String::new()))
    }

    /// Whether there is a note of the pack that this Quadrant can't read.
    pub fn is_pack_unread(&self) -> bool {
        let pack = self.root.get("pack");
        pack.is_some_and(|it| read_as::<Note>(it).is_none())
    }

    /// The ids of the mods whose notes this Quadrant can't read. `None` if there
    /// is no telling what mod one is about.
    pub fn unread_mods(&self) -> Option<Vec<String>> {
        let mods = self.root.get("mods").and_then(Value::as_array);
        let unread = mods.into_iter().flatten();
        let unread = unread.filter(|it| read_as::<ModNote>(it).is_none());
        unread
            .map(|it| it.get("id")?.as_str().map(str::to_string))
            .collect()
    }

    pub fn pack(&self) -> Note {
        let note = self.root.get("pack").and_then(read_as::<Note>);
        note.unwrap_or_default()
    }

    pub fn of(&self, entry: &InstalledMod) -> Option<Note> {
        self.mods()
            .find(|it| it.is_of(entry))
            .map(|it| it.note)
            .filter(|note| !note.is_empty())
    }

    fn mods(&self) -> impl Iterator<Item = ModNote> {
        let mods = self.root.get("mods").and_then(Value::as_array);
        mods.into_iter().flatten().filter_map(read_as)
    }

    fn notes(&self) -> PackNotes {
        PackNotes {
            pack: self.pack(),
            mods: self.mods().filter(|it| !it.note.is_empty()).collect(),
        }
    }

    pub fn set_pack(&mut self, note: &Note) {
        let pack = self.root.entry("pack").or_insert_with(|| json!({}));
        write_into(pack, note);
        if pack.as_object().is_some_and(Map::is_empty) {
            self.root.remove("pack");
        }
    }

    pub fn set(&mut self, entry: &InstalledMod, note: &Note) {
        let mods = self.root.entry("mods").or_insert_with(|| json!([]));
        let Some(mods) = mods.as_array_mut() else {
            return;
        };
        let is_it = |it: &Value| read_as::<ModNote>(it).is_some_and(|it| it.is_of(entry));
        let place = mods.iter().position(is_it);
        match (place, note.is_empty()) {
            (Some(place), true) if mods[place].get(EXPIRED).is_none() => drop(mods.remove(place)),
            (Some(place), true) => write_into(&mut mods[place], note),
            (Some(place), false) => write_into(&mut mods[place], note),
            (None, true) => {}
            (None, false) => {
                let mut new = json!({ "source": entry.source, "id": entry.id });
                write_into(&mut new, note);
                mods.push(new);
            }
        }
        if mods.is_empty() {
            self.root.remove("mods");
        }
    }

    /// The entries about mods that aren't in `mods`.
    pub fn left(&self, mods: &[InstalledMod]) -> Vec<Left> {
        let entries = self.root.get("mods").and_then(Value::as_array);
        let left = entries.into_iter().flatten().filter_map(|it| {
            let note = read_as::<ModNote>(it)?;
            let is_known = !note.note.is_empty() || it.get(EXPIRED).is_some();
            let is_left = !mods.iter().any(|entry| note.is_of(entry));
            (is_left && is_known).then(|| Left {
                is_told: gone_of(it).told,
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

    /// Notes that the account knows that this mod left the pack. That was all
    /// that an entry without a note was for.
    pub fn set_told(&mut self, entry: &InstalledMod) {
        self.change_entry(entry, |it| {
            let gone = Gone {
                told: true,
                ..gone_of(it)
            };
            it[GONE] = json!(gone);
            has_note(it)
        });
    }

    /// Notes that a sync brought what the account has for a mod that is back.
    pub fn forget_expired(&mut self, entry: &InstalledMod) {
        self.change_entry(entry, |it| {
            if let Some(it) = it.as_object_mut() {
                it.remove(EXPIRED);
            }
            has_note(it)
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

    /// Says that the pack has only `mods` at `now`. The notes about others stay
    /// for [`DAYS_KEPT`] days, out of sight, and are there again with the mod:
    /// after it was deleted by mistake, or from the history. The oldest go
    /// earlier once they are too many.
    pub fn keep_only(&mut self, mods: &[InstalledMod], now: DateTime<Utc>) {
        self.drop_old(mods, now);
        self.drop_too_many(mods);
    }

    fn drop_old(&mut self, mods: &[InstalledMod], now: DateTime<Utc>) {
        let was_synced = self.synced().is_some();
        let Some(notes) = self.root.get_mut("mods").and_then(Value::as_array_mut) else {
            return;
        };
        notes.retain_mut(|it| {
            let Some(note) = read_as::<ModNote>(it) else {
                return true;
            };
            if mods.iter().any(|entry| note.is_of(entry)) {
                it.as_object_mut().map(|it| it.remove(GONE));
                return true;
            }
            if note.note.is_empty() {
                return true;
            }
            let mut gone = gone_of(it);
            if !gone.is_over(now) {
                it[GONE] = json!(gone);
                return true;
            }
            *it = json!({
                "source": note.source, "id": note.id, GONE: gone, EXPIRED: true,
            });
            was_synced
        });
        if notes.is_empty() {
            self.root.remove("mods");
        }
    }

    fn drop_too_many(&mut self, mods: &[InstalledMod]) {
        let Some(notes) = self.root.get_mut("mods").and_then(Value::as_array_mut) else {
            return;
        };
        let is_without_mod = |it: &Value| {
            read_as::<ModNote>(it).is_some_and(|it| !mods.iter().any(|entry| it.is_of(entry)))
        };
        let without = notes.iter().filter(|it| is_without_mod(it)).count();
        let mut too_many = without.saturating_sub(MAX_WITHOUT_MOD);
        if too_many == 0 {
            return;
        }
        notes.retain(|it| {
            let goes = too_many > 0 && is_without_mod(it);
            too_many -= usize::from(goes);
            !goes
        });
        // Nobody deleted them, so nothing may follow from that they are missing.
        self.set_synced(Some(String::new()));
    }
}

fn read_as<T: serde::de::DeserializeOwned>(value: &Value) -> Option<T> {
    serde_json::from_value(value.clone()).ok()
}

fn has_note(entry: &Value) -> bool {
    read_as::<ModNote>(entry).is_some_and(|it| !it.note.is_empty())
}

fn gone_of(entry: &Value) -> Gone {
    entry.get(GONE).and_then(read_as).unwrap_or_default()
}

/// Puts `note` into an entry, beside what else that has.
fn write_into(entry: &mut Value, note: &Note) {
    let fields = [
        ("text", json!(note.text), note.text.is_empty()),
        ("tags", json!(note.tags), note.tags.is_empty()),
    ];
    for (key, value, is_empty) in fields {
        match (entry.as_object_mut(), is_empty) {
            (Some(entry), true) => drop(entry.remove(key)),
            (Some(entry), false) => drop(entry.insert(key.into(), value)),
            (None, _) => {}
        }
    }
}

impl PackDir {
    /// The notes of the pack and its mods, and maybe of mods it no longer has,
    /// to show them. None of a file that can't be read.
    pub(crate) fn notes(&self) -> PackNotes {
        let read = NotesFile::read(&self.path().join(NOTES)).unwrap_or_else(|error| {
            log::warn!("Can't read the notes of \"{}\": {error:#}", self.name);
            None
        });
        read.map(|file| file.notes()).unwrap_or_default()
    }

    /// The notes to sync them. `None` of a damaged file, which stays.
    pub(crate) fn notes_to_sync(&self, _lock: &PacksLock) -> Result<Option<NotesFile>> {
        NotesFile::read(&self.path().join(NOTES))
    }

    /// The notes to change them. A damaged file is set aside first, in case
    /// somebody can still read it.
    pub(crate) fn notes_to_change(&self, _lock: &PacksLock) -> Result<NotesFile> {
        let path = self.path().join(NOTES);
        if let Some(file) = NotesFile::read(&path)? {
            return Ok(file);
        }
        let aside = free_path(&self.path(), ".quadrantNotes-damaged.json", numbered);
        std::fs::rename(&path, aside)?;
        Ok(NotesFile::new())
    }

    pub(crate) fn write_notes(&self, _lock: &PacksLock, notes: NotesFile) -> Result<()> {
        let NotesFile { root, before } = notes;
        let path = self.path().join(NOTES);
        match (root.is_empty(), before) {
            (true, None) => Ok(()),
            (true, Some(_)) => Ok(std::fs::remove_file(path)?),
            (false, Some(before)) if before == root => Ok(()),
            (false, _) => Ok(write_file_atomically(
                path,
                serde_json::to_string_pretty(&root)?,
            )?),
        }
    }

    /// [`Self::carry_rules`] for the notes.
    pub(super) fn carry_notes(
        &self,
        lock: &PacksLock,
        old: &[InstalledMod],
        new: &[InstalledMod],
    ) -> Result<()> {
        let mut notes = self.notes_to_change(lock)?;
        for entry in new {
            let was_there = old
                .iter()
                .any(|old| old.id == entry.id && old.source == entry.source);
            if was_there && notes.of(entry).is_some() {
                continue;
            }
            let mut before = old.iter().filter(|old| old.is_same_mod(entry)).peekable();
            // What is left from when the pack had it is older than that.
            if before.peek().is_some() {
                let note = before.find_map(|old| notes.of(old));
                notes.set(entry, &note.unwrap_or_default());
            }
        }
        let now = Utc::now();
        // Until the manifest is written, it can still be the old one.
        notes.keep_only(&[old, new].concat(), now);
        notes.drop_old(new, now);
        self.write_notes(lock, notes)
    }

    /// Brings the notes in line with the mods that the pack has at `now`, and
    /// deletes those about mods that left it long ago. Nothing changes while the
    /// notes or the manifest can't be read.
    pub(crate) fn tidy_notes(&self, lock: &PacksLock, now: DateTime<Utc>) -> Result<()> {
        let Some(mut notes) = self.notes_to_sync(lock)? else {
            return Ok(());
        };
        let Some(manifest) = self.manifest()? else {
            return Ok(());
        };
        notes.keep_only(&manifest.mods, now);
        self.write_notes(lock, notes)
    }
}
