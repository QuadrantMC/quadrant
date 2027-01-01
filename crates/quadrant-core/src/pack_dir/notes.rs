//! What the user wrote down about a pack and its mods. It is in a
//! hidden file of its own beside the rules: a Quadrant that only knows those
//! writes them again without the rest. The folder takes it along when the pack
//! is renamed, duplicated, deleted or brought back.

use std::{io::ErrorKind, path::Path};

use serde_json::{Map, Value, json};

use super::{PackDir, PacksLock};
use crate::{
    Result,
    fs::{
        folders::{free_path, numbered},
        write_file_atomically,
    },
    models::{InstalledMod, ModNote, ModSource, Note, PackNotes},
};

const NOTES: &str = ".quadrantNotes.json";
/// In the file, [`NotesFile::synced`].
const SYNCED: &str = "synced";
/// In the file, [`NotesFile::gone`].
const GONE: &str = "gone";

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

    /// The mods that took a synced note with them since the last sync. Nobody
    /// deleted those notes: the mod can be back by now, such as from the history.
    pub fn gone(&self) -> impl Iterator<Item = (ModSource, String)> {
        let gone = self.root.get(GONE).and_then(Value::as_array);
        gone.into_iter().flatten().filter_map(read_as)
    }

    pub fn forget_gone(&mut self) {
        self.root.remove(GONE);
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
            (Some(place), true) => drop(mods.remove(place)),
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

    /// Forgets the mods that aren't in `mods`.
    pub fn keep_only(&mut self, mods: &[InstalledMod]) {
        let Some(notes) = self.root.get_mut("mods").and_then(Value::as_array_mut) else {
            return;
        };
        let mut gone = Vec::new();
        notes.retain(|it| {
            let Some(note) = read_as::<ModNote>(it) else {
                return true;
            };
            let is_there = mods.iter().any(|entry| note.is_of(entry));
            if !is_there {
                gone.push(json!([note.source, note.id]));
            }
            is_there
        });
        if notes.is_empty() {
            self.root.remove("mods");
        }
        if gone.is_empty() || self.synced().is_none() {
            return;
        }
        let all = self.root.entry(GONE).or_insert_with(|| json!([]));
        if let Some(all) = all.as_array_mut() {
            gone.retain(|it| !all.contains(it));
            all.extend(gone);
        }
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
            if notes.of(entry).is_some() {
                continue;
            }
            let mut before = old.iter().filter(|old| old.is_same_mod(entry));
            if let Some(note) = before.find_map(|old| notes.of(old)) {
                notes.set(entry, &note);
            }
        }
        notes.keep_only(&[old, new].concat());
        self.write_notes(lock, notes)
    }
}
