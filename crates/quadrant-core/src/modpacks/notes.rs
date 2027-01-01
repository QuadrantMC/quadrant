//! Writing down something about a modpack or one of its mods.

use super::items::{PackItem, listed};
use crate::{Result, models::Note, pack_dir::PackDir};

/// Changes the note of the pack, or of the mod `item` in it, and returns what
/// it is now. Nothing changes when the new one is too long, which only what was
/// changed can be: another program may have written the rest.
pub fn change_note(
    pack: &PackDir,
    item: Option<&PackItem>,
    change: impl FnOnce(&mut Note),
) -> Result<Note> {
    let lock = pack.lock()?;
    let changed = |before: Note| {
        let mut note = before.clone();
        change(&mut note);
        note.cleaned_after(&before)
    };
    let note = match item {
        // Also while the manifest can't be read.
        None => {
            let mut notes = pack.notes_to_change(&lock)?;
            let note = changed(notes.pack())?;
            notes.set_pack(&note);
            pack.write_notes(&lock, notes)?;
            note
        }
        Some(item) => {
            let mods = pack.manifest_or_empty()?.mods;
            let entry = listed(&mods, item)?;
            let mut notes = pack.notes_to_change(&lock)?;
            let note = changed(notes.of(entry).unwrap_or_default())?;
            notes.set(entry, &note);
            notes.keep_only(&mods);
            pack.write_notes(&lock, notes)?;
            note
        }
    };
    Ok(note)
}

#[cfg(test)]
mod tests;
