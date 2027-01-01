//! Writing down something about a modpack or one of its mods.

use super::items::{PackItem, listed};
use crate::{Result, models::Note, pack_dir::PackDir};

/// Changes the note of the pack, or of the mod `item` in it, and returns what
/// it is now. Nothing changes when the new one is too long.
pub fn change_note(
    pack: &PackDir,
    item: Option<&PackItem>,
    change: impl FnOnce(&mut Note),
) -> Result<Note> {
    let lock = pack.lock()?;
    let mut notes = pack.notes();
    let changed = |note: Option<&Note>| {
        let mut note = note.cloned().unwrap_or_default();
        change(&mut note);
        note.cleaned()
    };
    let note = match item {
        // Also while the manifest can't be read.
        None => {
            notes.pack = changed(Some(&notes.pack))?;
            notes.pack.clone()
        }
        Some(item) => {
            let mods = pack.manifest_or_empty()?.mods;
            let entry = listed(&mods, item)?;
            let note = changed(notes.of(entry))?;
            notes.set(entry, note.clone());
            notes.keep_only(&mods);
            note
        }
    };
    pack.write_notes(&lock, &notes)?;
    Ok(note)
}

#[cfg(test)]
mod tests;
