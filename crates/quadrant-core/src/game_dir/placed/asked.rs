//! What there is to know of a modpack's files in a game's folder, and which of
//! them are the player's by now.

use std::path::{Path, PathBuf};

use super::{
    Placed, Record,
    wanted::{Wanted, mods_of, wanted},
};
use crate::{
    Result,
    fs::remembered_sha512,
    game_dir::GameDir,
    models::{ContentKind, FileInPack},
    on_off::{DiskFile, find_file},
    pack_dir::{PackDir, files::content_files, lock_packs},
};

/// What a game doesn't have of the resource packs and shaders of its modpack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AbsentContent {
    /// The player has another file of that name there.
    pub kept_out: Vec<FileInPack>,
    /// It couldn't be put there, or is only there as it was before an update.
    pub missing: Vec<FileInPack>,
}

impl AbsentContent {
    pub fn is_empty(&self) -> bool {
        self.kept_out.is_empty() && self.missing.is_empty()
    }
}

impl GameDir {
    /// Whether [`Self::refresh_content`] could have something to do.
    pub fn has_content_to_refresh(&self, mc_folder: &Path) -> bool {
        let of_pack = |pack: String| {
            let pack = PackDir::at(mc_folder, &pack);
            content_files(&pack.path(), &mods_of(&pack)).is_ok_and(|files| !files.is_empty())
        };
        !Record::read(&self.root).placed.is_empty()
            || self.applied_pack(mc_folder).is_some_and(of_pack)
    }

    /// Whether files of a modpack are still here that left the game, since they
    /// couldn't be taken back then.
    pub(super) fn has_leftovers(&self) -> bool {
        !self.has_a_pack() && !Record::read(&self.root).placed.is_empty()
    }

    pub fn absent_content(&self, mc_folder: &Path) -> Result<AbsentContent> {
        let mut absent = AbsentContent::default();
        let Some(pack) = self.applied_pack(mc_folder) else {
            return Ok(absent);
        };
        let pack = PackDir::at(mc_folder, &pack);
        let ours = self.placed_files();
        for Wanted { file, sha512, .. } in wanted(&pack, &mods_of(&pack))? {
            let Some(there) = find_file(&file.folder_in(&self.root), &file.name) else {
                absent.missing.push(file);
                continue;
            };
            let is_ours = ours.iter().any(|(_, ours)| ours.path == there.path);
            match remembered_sha512(&there.path).is_ok_and(|it| it == sha512) {
                true => {}
                false if is_ours => absent.missing.push(file),
                false => absent.kept_out.push(file),
            }
        }
        Ok(absent)
    }

    /// Tells of the name of a file of this kind, as a listing has it, whether
    /// the file is that of the modpack here. What one left behind is nobody's.
    pub(crate) fn content_of_modpack(&self, kind: ContentKind) -> impl Fn(&str) -> bool + use<> {
        let ours = self.placed_files().into_iter();
        let ours: Vec<PathBuf> = match self.has_a_pack() {
            true => ours.map(|(_, there)| there.path).collect(),
            false => Vec::new(),
        };
        let folder = self.content_folder(kind);
        move |name| find_file(&folder, name).is_some_and(|there| ours.contains(&there.path))
    }

    /// Whether the file at `path` is there for a modpack.
    pub(crate) fn is_of_modpack(&self, path: &Path) -> bool {
        let mut ours = self.placed_files().into_iter();
        ours.any(|(_, there)| there.path == path)
    }

    /// Leaves the files at `paths` to the player, who has just put them there. A
    /// modpack can have had the same ones there before.
    pub(crate) fn leave_to_player(&self, mc_folder: &Path, paths: &[PathBuf]) -> Result<()> {
        // Most games have none, and the lock makes a folder.
        if Record::read(&self.root).placed.is_empty() {
            return Ok(());
        }
        let _lock = lock_packs(mc_folder)?;
        let mut record = Record::read(&self.root);
        let old = record.clone();
        let resolved: Vec<_> = paths.iter().map(|path| path.canonicalize().ok()).collect();
        record.placed.retain(|placed| {
            let there = placed.find(&self.root, remembered_sha512);
            there.is_none_or(|there| {
                let there = there.path.canonicalize().ok();
                there.is_none() || !resolved.contains(&there)
            })
        });
        if record != old {
            record.write(&self.root)?;
        }
        Ok(())
    }

    /// Those of the record that are there, with where they are.
    fn placed_files(&self) -> Vec<(Placed, DiskFile)> {
        let placed = Record::read(&self.root).placed.into_iter();
        let there = placed.filter_map(|placed| {
            let there = placed.find(&self.root, remembered_sha512)?;
            Some((placed, there))
        });
        there.collect()
    }
}
