//! What the user wrote down about a pack and its mods. It is in a
//! hidden file of its own beside the rules: a Quadrant that only knows those
//! writes them again without the rest. The folder takes it along when the pack
//! is renamed, duplicated, deleted or brought back.

use std::{io::ErrorKind, path::Path};

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{Map, Value, json};

use super::{DAYS_KEPT, PackDir, PacksLock};
use crate::{
    Result,
    fs::{
        folders::{free_path, numbered},
        write_file_atomically,
    },
    models::{InstalledMod, InstalledModpack, ModNote, Note, PackNotes},
};

mod gone;

#[cfg(test)]
pub(crate) use gone::TEST_CLOCK;
use gone::{EXPIRED, GONE, digest, gone_of};
pub(crate) use gone::{Left, Writing, now};

const NOTES: &str = ".quadrantNotes.json";
/// In the file, [`NotesFile::synced`].
const SYNCED: &str = "synced";
/// In the file, [`NotesFile::owner`].
const OWNER: &str = "syncedWith";
/// How many notes stay about mods that the pack doesn't have.
const MAX_WITHOUT_MOD: usize = 500;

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
            (Some(place), false) => {
                write_into(&mut mods[place], note);
                if let Some(gone) = mods[place].get_mut(GONE).and_then(Value::as_object_mut) {
                    gone.insert("note".into(), digest(note).into());
                }
            }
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

    /// Says that the pack has only `mods` at `now`, by this `manifest`. The notes
    /// about others stay for [`DAYS_KEPT`] days, out of sight, and are there again
    /// with the mod: after it was deleted by mistake, or from the history. The
    /// oldest go earlier once they are too many.
    pub fn keep_only(&mut self, mods: &[InstalledMod], manifest: &Writing, now: DateTime<Utc>) {
        self.drop_old(mods, manifest, now);
        self.drop_too_many(mods);
    }

    fn drop_old(&mut self, mods: &[InstalledMod], manifest: &Writing, now: DateTime<Utc>) {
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
            gone.look(&note.note, manifest, now);
            if gone.away() < TimeDelta::days(DAYS_KEPT) {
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
        let now = now();
        let manifest = self.manifest().ok().flatten();
        let manifest = manifest.map_or_else(Writing::ours, |it| Writing::of(self, &it));
        // Until the manifest is written, it can still be the old one.
        notes.keep_only(&[old, new].concat(), &manifest, now);
        notes.drop_old(new, &Writing::ours(), now);
        self.write_notes(lock, notes)
    }

    /// Whether the notes can be written, found out by doing it.
    pub(crate) fn can_write_notes(&self, _lock: &PacksLock) -> bool {
        let path = self.path().join(NOTES);
        let written = std::fs::read(&path).and_then(|raw| write_file_atomically(path, raw));
        written.is_ok()
    }

    /// [`Self::tidy_notes`] before this Quadrant writes the manifest. The entries
    /// say so already, or the next version would take the manifest for one that
    /// was written without looking at them.
    pub(super) fn tidy_notes_before_writing(&self, lock: &PacksLock) {
        let now = now();
        let tidied = self.tidied_notes(lock, now).and_then(|tidied| {
            let Some((mut notes, manifest)) = tidied else {
                return Ok(());
            };
            notes.keep_only(&manifest.mods, &Writing::ours(), now);
            self.write_notes(lock, notes)
        });
        if let Err(error) = tidied {
            log::warn!("Can't tidy the notes of \"{}\": {error:#}", self.name);
        }
    }

    /// Brings the notes in line with the mods that the pack has at `now`, and
    /// deletes those about mods that left it long ago. Nothing changes while the
    /// notes or the manifest can't be read.
    pub(crate) fn tidy_notes(&self, lock: &PacksLock, now: DateTime<Utc>) -> Result<()> {
        match self.tidied_notes(lock, now)? {
            Some((notes, _)) => self.write_notes(lock, notes),
            None => Ok(()),
        }
    }

    fn tidied_notes(
        &self,
        lock: &PacksLock,
        now: DateTime<Utc>,
    ) -> Result<Option<(NotesFile, InstalledModpack)>> {
        let Some(mut notes) = self.notes_to_sync(lock)? else {
            return Ok(None);
        };
        let Some(manifest) = self.manifest()? else {
            return Ok(None);
        };
        notes.keep_only(&manifest.mods, &Writing::of(self, &manifest), now);
        Ok(Some((notes, manifest)))
    }
}
