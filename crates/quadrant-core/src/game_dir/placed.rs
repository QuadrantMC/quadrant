//! The applied modpack's resource packs and shaders in the game's own folders.
//!
//! Those folders hold what the player put there too, so each file is put there
//! by itself, and a record in the game's folder says which are Quadrant's. Only
//! what the record names and what still has the bytes it says is ever taken
//! back or replaced. Whatever else is there is the player's: it stays, and a
//! file of the modpack with its name isn't put there.
//!
//! The record names a file before the file is put there and until it is taken
//! back. So whatever was interrupted, the next run knows all that is
//! Quadrant's and ends where the first one would have.

mod asked;
mod record;
mod wanted;

use std::path::Path;

pub use asked::AbsentContent;
pub(crate) use record::FILE;
pub(super) use record::{Origin, Placed, Record};
use wanted::{Wanted, mods_of, wanted};

use super::{
    GameDir,
    chosen::{follow_rename, is_chosen},
};
use crate::{
    Result,
    fs::{
        folders::{partial_beside, remove_partial},
        hash_file, remembered_sha512,
    },
    models::{ContentKind, FileInPack},
    on_off::{DiskFile, find_file, off_name},
    pack_dir::{PackDir, PacksLock, files::move_into_folders, lock_packs},
};

/// A file that Quadrant put into the game's folder and that still is there.
struct Ours<'a> {
    placed: &'a Placed,
    file: FileInPack,
    there: DiskFile,
}

impl GameDir {
    /// Has the game's folders hold the resource packs and shaders of the modpack
    /// that is applied here, and none of another one. What is right already is
    /// left alone. Only while no game that could be asked about runs here.
    pub fn refresh_content(&self, mc_folder: &Path) -> Result<()> {
        let Some(pack) = self.applied_pack(mc_folder) else {
            // Whoever has none needs no lock, which makes a folder. One of another
            // Minecraft folder stays as it is, as its mods do.
            if self.has_leftovers() {
                self.place_content(&lock_packs(mc_folder)?, None)?;
            }
            return Ok(());
        };
        let pack = PackDir::at(mc_folder, &pack);
        self.place_content(&pack.lock()?, Some(&pack))
    }

    /// [`Self::refresh_content`] for `pack`, or for no modpack. A file that can't
    /// be put there or taken back keeps none of the others from it, and is tried
    /// again the next time.
    pub(super) fn place_content(&self, _lock: &PacksLock, pack: Option<&PackDir>) -> Result<()> {
        let root = &self.root;
        let old = Record::read(root);
        let wanted = match pack {
            Some(pack) => {
                let mods = mods_of(pack);
                move_into_folders(&pack.path(), &mods);
                wanted(pack, &mods)?
            }
            None => Vec::new(),
        };
        if wanted.is_empty() && old.placed.is_empty() {
            return Ok(());
        }
        for kind in ContentKind::ALL {
            remove_partial(&self.content_folder(kind));
        }
        let stays = |placed: &Placed| {
            let mut same = wanted.iter().filter(|it| it.sha512 == placed.sha512);
            same.any(|it| it.file.to_string() == placed.file)
        };
        let ours: Vec<_> = old
            .placed
            .iter()
            .filter_map(|placed| {
                let there = if stays(placed) {
                    placed.find(root, remembered_sha512)
                } else {
                    placed.find(root, |path| Ok(hash_file(path)?.sha512))
                };
                Some(Ours {
                    placed,
                    file: placed.file()?,
                    there: there?,
                })
            })
            .collect();
        // One that was cut short while it respelled a name says both.
        let ours: Vec<_> = ours
            .iter()
            .filter(|mine| {
                let mut others = ours.iter().filter(|it| it.file != mine.file);
                !others.any(|it| it.file.key() == mine.file.key()) || is_spelled_so(&mine.there)
            })
            .collect();

        let mut record = Record {
            placed: Vec::new(),
            chosen_once: old.chosen_once.clone(),
        };
        let mut missing = Vec::new();
        for file in &wanted {
            let is_there = find_file(&file.file.folder_in(root), &file.file.name).is_some();
            let mut mine = ours.iter().copied();
            let exactly = mine.clone().find(|mine| mine.file == file.file);
            let mine = exactly.or_else(|| mine.find(|it| is_one_file(root, &it.file, &file.file)));
            match mine {
                None if is_there => log::warn!(
                    "{} isn't put into {}, which has another one of that name",
                    file.file,
                    root.display()
                ),
                Some(mine) if mine.file == file.file && mine.placed.sha512 == file.sha512 => {
                    record.placed.push(file.placed());
                    record.carry_choice(&mine.placed.origin, &file.origin);
                }
                _ => missing.push((file, mine)),
            }
        }

        let intent = Record {
            placed: ours
                .iter()
                .map(|mine| mine.placed.clone())
                .chain(missing.iter().map(|(file, _)| file.placed()))
                .collect(),
            ..record.clone()
        };
        if intent != old {
            intent.write(root)?;
        }

        let is_wanted = |mine: &Ours| {
            let mut wanted = wanted.iter();
            wanted.any(|it| is_one_file(root, &mine.file, &it.file))
        };
        // Asked before anything is put there, which changes who has which name.
        let stale: Vec<_> = ours
            .iter()
            .copied()
            .filter(|mine| !is_wanted(mine))
            .collect();
        let mut first_error = None;
        for (file, mine) in missing {
            let replaced = mine.or_else(|| {
                let mut stale = stale.iter().copied();
                stale.find(|it| follows(file, it.placed))
            });
            let is_off = replaced.is_some_and(|it| !it.there.is_on);
            if let Some(mine) = mine.filter(|mine| mine.file != file.file)
                && let Err(error) = self.follow(&mine.file, &file.file)
            {
                log::warn!("Couldn't tell whether {} is chosen: {error:#}", mine.file);
            }
            match put(file, root, is_off, mine.map(|mine| &*mine.there.path)) {
                Ok(true) => {
                    record.placed.push(file.placed());
                    if let Some(mine) = mine.filter(|mine| follows(file, mine.placed)) {
                        record.carry_choice(&mine.placed.origin, &file.origin);
                    }
                }
                // The player's since it was looked at.
                Ok(false) => {}
                Err(error) => {
                    log::warn!(
                        "Couldn't put {} into {}: {error}",
                        file.file,
                        root.display()
                    );
                    record.placed.extend(mine.map(|mine| mine.placed.clone()));
                    first_error.get_or_insert(error);
                }
            }
        }
        for mine in &stale {
            if let Err(error) = self.settle_choice(mine, &wanted, &mut record) {
                log::warn!("Couldn't tell whether {} is chosen: {error:#}", mine.file);
            }
        }
        let before_removal = Record {
            chosen_once: record.chosen_once.clone(),
            ..intent
        };
        if before_removal.chosen_once != old.chosen_once {
            before_removal.write(root)?;
        }
        for mine in stale {
            step();
            if let Err(error) = std::fs::remove_file(&mine.there.path) {
                log::warn!("Couldn't take back {}: {error}", mine.there.path.display());
                record.placed.push(mine.placed.clone());
            }
        }
        if record != before_removal {
            record.write(root)?;
        }
        first_error.map_or(Ok(()), |error| Err(error.into()))
    }

    /// Before `mine` is taken back: a newer version of it is chosen in its
    /// place, and what is chosen as it goes is chosen again when it comes back.
    fn settle_choice(&self, mine: &Ours, wanted: &[Wanted], record: &mut Record) -> Result<()> {
        let origin = &mine.placed.origin;
        let newer = wanted.iter().find(|wanted| {
            follows(wanted, mine.placed) && record.placed.contains(&wanted.placed())
        });
        if let Some(newer) = newer {
            step();
            self.follow(&mine.file, &newer.file)?;
            record.carry_choice(origin, &newer.origin);
            return Ok(());
        }
        let Some(kind) = mine.file.kind else {
            return Ok(());
        };
        if record.chosen_once.contains(origin) && is_chosen(&self.root, kind, &mine.file.name)? {
            record.chosen_once.retain(|once| once != origin);
        }
        Ok(())
    }

    fn follow(&self, old: &FileInPack, new: &FileInPack) -> Result<()> {
        match new.kind {
            Some(kind) => follow_rename(&self.root, kind, &old.name, &new.name),
            None => Ok(()),
        }
    }
}

/// Whether the file of the modpack is what `placed` was, maybe a newer version.
/// The same file is the same thing whoever is named as its origin: one nobody
/// listed becomes known, or is from the other provider.
fn follows(wanted: &Wanted, placed: &Placed) -> bool {
    let kind = placed.file().and_then(|file| file.kind);
    kind == wanted.file.kind && (placed.origin == wanted.origin || placed.sha512 == wanted.sha512)
}

/// Whether both names lead to one file below `root`, which they do on most
/// systems when they only differ in case.
fn is_one_file(root: &Path, one: &FileInPack, other: &FileInPack) -> bool {
    if one == other {
        return true;
    }
    if one.key() != other.key() {
        return false;
    }
    let folder = one.folder_in(root);
    match (
        find_file(&folder, &one.name),
        find_file(&folder, &other.name),
    ) {
        (Some(one), Some(other)) => !(is_spelled_so(&one) && is_spelled_so(&other)),
        _ => false,
    }
}

/// Whether the folder has the file under exactly this name.
fn is_spelled_so(there: &DiskFile) -> bool {
    let names = there.path.parent().map(std::fs::read_dir);
    let mut names = names.into_iter().flatten().flatten().flatten();
    names.any(|entry| Some(&*entry.file_name()) == there.path.file_name())
}

/// Puts the file into the game's folder: as another name of the modpack's, or as
/// a copy where the drive can't do that. What is there stays, and then the answer
/// is `false`, unless it is what the file `replaces`.
fn put(file: &Wanted, root: &Path, is_off: bool, replaces: Option<&Path>) -> std::io::Result<bool> {
    let folder = file.file.folder_in(root);
    std::fs::create_dir_all(&folder)?;
    let name = if is_off {
        off_name(&file.file.name)
    } else {
        file.file.name.clone()
    };
    let to = folder.join(name);
    let partial = partial_beside(&to)?;
    // A link would be linked itself and lead nowhere from here.
    let is_a_file = file.from.symlink_metadata()?.is_file();
    if !is_a_file || std::fs::hard_link(&file.from, &partial).is_err() {
        std::fs::copy(&file.from, &partial)?;
    }
    step();
    let put = match replaces {
        Some(old) if old == to => std::fs::rename(&partial, &to).map(|()| true),
        // Only so does it get the new spelling of its name everywhere.
        Some(old) => std::fs::remove_file(old).and_then(|()| {
            step();
            name_anew(&partial, &to)
        }),
        None => name_anew(&partial, &to),
    };
    step();
    let _ = std::fs::remove_file(&partial);
    put
}

/// Has the file at `from` be at `to` too, or only there. Whether it is: what is
/// there already stays.
fn name_anew(from: &Path, to: &Path) -> std::io::Result<bool> {
    match std::fs::hard_link(from, to) {
        Ok(()) => Ok(true),
        Err(_) if to.symlink_metadata().is_ok() => Ok(false),
        Err(_) => std::fs::rename(from, to).map(|()| true),
    }
}

/// Where a test cuts the work short.
#[cfg(not(test))]
pub(super) fn step() {}

#[cfg(test)]
pub(super) use tests::step;

#[cfg(test)]
pub(super) mod tests;
