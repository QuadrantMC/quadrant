//! What was changed in a modpack, for the user to read and to go back from. How
//! it is kept is in [`pack_dir::history`](crate::pack_dir::history).

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::diff::{PackDiff, Side, diff};
use crate::{
    Result,
    models::{FileInPack, InstalledMod, ModLoader, ModSource, NO_VERSION},
    on_off::file_of,
    pack_dir::{
        PackDir,
        history::{Reason, Seen, SeenFile},
    },
};

pub use crate::pack_dir::history::{finish, go_back, is_unfinished, tidy_histories, undo};

/// One change of a modpack.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PastChange {
    /// The point from before it, which [`go_back`] takes.
    pub point: u32,
    pub made: DateTime<Utc>,
    pub reason: Reason,
    /// What it changed.
    pub changed: PackDiff,
    /// What going back to before it would change in the modpack as it is now.
    pub going_back: PackDiff,
}

/// The changes of a modpack that it can go back from, the latest first. Files
/// that its manifest doesn't list are in there as mods with the name of the file
/// and no address. A change that came to nothing is left out.
pub fn history(pack: &PackDir) -> Result<Vec<PastChange>> {
    let (points, now) = pack.past()?;
    let now = Listed::of(now);
    let mut after = None;
    let mut changes = Vec::new();
    for point in points {
        let before = Listed::of(point.seen);
        let then = after.as_ref().unwrap_or(&now);
        if !before.seen.is_same(&then.seen) {
            changes.push(PastChange {
                point: point.number,
                made: point.made,
                reason: point.reason,
                changed: before.diff_to(then),
                going_back: now.diff_to(&before),
            });
        }
        after = Some(before);
    }
    Ok(changes)
}

/// A modpack at one point, with an entry for every file.
struct Listed {
    seen: Seen,
    mods: Vec<InstalledMod>,
    off: HashMap<String, bool>,
}

impl Listed {
    fn of(seen: Seen) -> Self {
        let mut mods = seen
            .manifest
            .as_ref()
            .map_or_else(Vec::new, |manifest| manifest.mods.clone());
        let listed: Vec<_> = mods
            .iter()
            .filter_map(|entry| Some(file_of(entry)?.key()))
            .collect();
        let others = seen
            .files
            .iter()
            .filter(|file| !listed.contains(&file.name.to_lowercase()));
        mods.extend(others.filter_map(entry_for));
        let off = seen
            .files
            .iter()
            .map(|file| (file.name.to_lowercase(), !file.is_on));
        Self {
            off: off.collect(),
            mods,
            seen,
        }
    }

    fn diff_to(&self, other: &Self) -> PackDiff {
        let is_off = |entry: &InstalledMod| self.is_off(entry);
        let is_off_there = |entry: &InstalledMod| other.is_off(entry);
        let mut diff = diff(self.side(&is_off), other.side(&is_off_there));
        let changed = diff.changed.iter_mut();
        let changed = changed.flat_map(|entry| [&mut entry.from, &mut entry.to]);
        let entries = diff.added.iter_mut().chain(&mut diff.removed);
        for entry in entries.chain(changed).filter(|entry| is_a_file(entry)) {
            entry.sha512 = None;
        }
        diff
    }

    fn side<'a>(&'a self, off: &'a dyn Fn(&InstalledMod) -> bool) -> Side<'a> {
        let manifest = self.seen.manifest.as_ref();
        Side {
            version: manifest.map_or(NO_VERSION, |it| &it.version),
            mod_loader: manifest.map_or(ModLoader::Unknown, |it| it.mod_loader),
            mods: &self.mods,
            off,
        }
    }

    fn is_off(&self, entry: &InstalledMod) -> bool {
        let key = if is_a_file(entry) {
            Some(entry.id.to_lowercase())
        } else {
            file_of(entry).map(|file| file.key())
        };
        key.is_some_and(|key| self.off.get(&key) == Some(&true))
    }
}

/// An entry for a file that has none. Its hash says for a moment which content it
/// has, to tell two files of one name apart.
fn entry_for(file: &SeenFile) -> Option<InstalledMod> {
    let found = FileInPack::read(&file.name)?;
    Some(InstalledMod {
        name: found.name.clone(),
        mod_type: found.mod_type().into(),
        sha512: Some(file.content.clone()),
        ..InstalledMod::minimal(file.name.clone(), ModSource::Online, String::new())
    })
}

fn is_a_file(entry: &InstalledMod) -> bool {
    entry.source == ModSource::Online && entry.download_url.is_empty()
}

#[cfg(test)]
mod tests;
