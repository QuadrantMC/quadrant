//! What the user wrote down about a pack and its mods, on this computer. It is
//! in a hidden file of its own beside the rules: a Quadrant that only knows
//! those writes them again without the rest. The folder takes it along when the
//! pack is renamed, duplicated, deleted or brought back.

use std::io::ErrorKind;

use super::{PackDir, PacksLock};
use crate::{
    Result,
    fs::write_file_atomically,
    models::{InstalledMod, Note, PackNotes},
};

pub(crate) const NOTES: &str = ".quadrantNotes.json";

impl PackDir {
    /// The notes of the pack and its mods, and maybe of mods it no longer has.
    /// A damaged file has none. What can't be a note is left out.
    pub(crate) fn notes(&self) -> PackNotes {
        let raw = match std::fs::read(self.path().join(NOTES)) {
            Ok(raw) => raw,
            Err(error) if error.kind() == ErrorKind::NotFound => return PackNotes::default(),
            Err(error) => {
                log::warn!("Can't read the notes of \"{}\": {error}", self.name);
                return PackNotes::default();
            }
        };
        let mut notes: PackNotes = serde_json::from_slice(&raw)
            .inspect_err(|error| {
                log::warn!("Ignoring the damaged notes of \"{}\": {error}", self.name);
            })
            .unwrap_or_default();
        let clean = |note: &Note| note.cleaned().unwrap_or_default();
        notes.pack = clean(&notes.pack);
        for it in &mut notes.mods {
            it.note = clean(&it.note);
        }
        notes.mods.retain(|it| !it.note.is_empty());
        notes
    }

    pub(crate) fn write_notes(&self, _lock: &PacksLock, notes: &PackNotes) -> Result<()> {
        let path = self.path().join(NOTES);
        if !notes.is_empty() {
            write_file_atomically(path, serde_json::to_string_pretty(notes)?)?;
            return Ok(());
        }
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// [`Self::carry_rules`] for the notes.
    pub(super) fn carry_notes(
        &self,
        lock: &PacksLock,
        old: &[InstalledMod],
        new: &[InstalledMod],
    ) -> Result<()> {
        let mut notes = self.notes();
        if notes.mods.is_empty() {
            return Ok(());
        }
        for entry in new {
            if notes.of(entry).is_some() {
                continue;
            }
            let mut before = old.iter().filter(|old| old.is_same_mod(entry));
            if let Some(note) = before.find_map(|old| notes.of(old)).cloned() {
                notes.set(entry, note);
            }
        }
        notes.keep_only(&[old, new].concat());
        self.write_notes(lock, &notes)
    }
}
