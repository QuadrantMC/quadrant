//! Writing down something about a modpack or one of its mods.

use super::items::{PackItem, listed};
use crate::{
    Result,
    models::Note,
    pack_dir::{
        PackDir,
        notes::{Writing, now},
    },
};

/// Changes the note of the pack, or of the mod `item` in it, and returns what
/// it is now. Nothing changes when the new one is too long, which only what was
/// changed can be: another program may have written the rest.
pub fn change_note(
    pack: &PackDir,
    item: Option<&PackItem>,
    change: impl FnOnce(&mut Note),
) -> Result<Note> {
    write_note(pack, item, |before| {
        let mut note = before.clone();
        change(&mut note);
        note.cleaned_after(&before)
    })
}

/// [`change_note`] by what somebody made of it in a form that took a while: it
/// was `before` when they began, and is `after` now. What came meanwhile, such
/// as from a sync, stays.
pub fn save_note(
    pack: &PackDir,
    item: Option<&PackItem>,
    before: &Note,
    after: &Note,
) -> Result<Note> {
    let after = after.cleaned_after(before)?;
    write_note(pack, item, |now| Ok(now.merged(before, &after)))
}

fn write_note(
    pack: &PackDir,
    item: Option<&PackItem>,
    changed: impl FnOnce(Note) -> Result<Note>,
) -> Result<Note> {
    let lock = pack.lock()?;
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
            let manifest = pack.manifest_or_empty()?;
            let entry = listed(&manifest.mods, item)?;
            let mut notes = pack.notes_to_change(&lock)?;
            let note = changed(notes.of(entry).unwrap_or_default())?;
            notes.set(entry, &note);
            notes.keep_only(&manifest.mods, &Writing::of(pack, &manifest), now());
            pack.write_notes(&lock, notes)?;
            note
        }
    };
    Ok(note)
}

#[cfg(test)]
mod tests;
