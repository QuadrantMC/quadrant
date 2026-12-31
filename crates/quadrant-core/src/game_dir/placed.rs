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

use std::{
    io::{Error, ErrorKind},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    GameDir,
    chosen::{follow_rename, is_chosen},
};
use crate::{
    Result,
    fs::{
        folders::{partial_beside, remove_partial},
        hash_file, remembered_sha512, write_file_atomically,
    },
    models::{ContentKind, FileInPack, InstalledMod, ModSource},
    on_off::{DiskFile, entry_file, find_file, off_name},
    pack_dir::{
        PackDir, PacksLock,
        files::{content_files, move_into_folders},
    },
};

/// The record. It is about this folder alone, so no export has it and none that
/// an archive brings is taken.
pub(crate) const FILE: &str = ".quadrantContent.json";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Record {
    /// What Quadrant put there, or was about to.
    pub(super) placed: Vec<Placed>,
    /// What was chosen in the game when it was new, so that it isn't again after
    /// the player has chosen otherwise.
    pub(super) chosen_once: Vec<Origin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Placed {
    /// A [`FileInPack`] as text.
    file: String,
    sha512: String,
    pub(super) origin: Origin,
}

/// What a file is of, whatever version it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Origin {
    Project {
        source: ModSource,
        id: String,
    },
    /// One that the modpack doesn't list, by its name.
    File {
        file: String,
    },
}

/// A file of the modpack that belongs into the game's folder.
struct Wanted {
    file: FileInPack,
    from: PathBuf,
    sha512: String,
    origin: Origin,
}

impl Wanted {
    fn placed(&self) -> Placed {
        Placed {
            file: self.file.to_string(),
            sha512: self.sha512.clone(),
            origin: self.origin.clone(),
        }
    }
}

impl Placed {
    pub(super) fn file(&self) -> Option<FileInPack> {
        FileInPack::read(&self.file).filter(|file| file.kind.is_some())
    }

    /// The file, on or off, unless it is gone or has become the player's.
    /// `sha512_of` hashes it.
    pub(super) fn find(
        &self,
        root: &Path,
        sha512_of: impl Fn(&Path) -> std::io::Result<String>,
    ) -> Option<DiskFile> {
        let file = self.file()?;
        let there = find_file(&file.folder_in(root), &file.name)?;
        let is_a_file = there.path.symlink_metadata().is_ok_and(|it| it.is_file());
        let is_ours = is_a_file && sha512_of(&there.path).is_ok_and(|it| it == self.sha512);
        is_ours.then_some(there)
    }
}

impl Record {
    /// Without a record that can be read nothing is known to be Quadrant's, and
    /// then nothing is taken back.
    pub(super) fn read(root: &Path) -> Self {
        let raw = match std::fs::read(root.join(FILE)) {
            Ok(raw) => raw,
            Err(error) if error.kind() == ErrorKind::NotFound => return Self::default(),
            Err(error) => {
                log::warn!(
                    "Can't read what is a modpack's in {}: {error}",
                    root.display()
                );
                return Self::default();
            }
        };
        serde_json::from_slice(&raw).unwrap_or_else(|error| {
            log::warn!(
                "Can't tell what is a modpack's in {}: {error}",
                root.display()
            );
            Self::default()
        })
    }

    /// No record says the same as one with nothing in it.
    pub(super) fn write(&self, root: &Path) -> Result<()> {
        step();
        if *self == Self::default() {
            return match std::fs::remove_file(root.join(FILE)) {
                Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            };
        }
        Ok(write_file_atomically(
            root.join(FILE),
            serde_json::to_vec_pretty(self)?,
        )?)
    }
}

/// The resource packs and shaders that are on in the modpack, in its order.
fn wanted(pack: &PackDir, mods: &[InstalledMod]) -> Result<Vec<Wanted>> {
    let folder = pack.path();
    let place_of = |path: &Path| {
        mods.iter()
            .position(|entry| entry_file(&folder, entry).is_some_and(|file| file.path == path))
    };
    let mut wanted = Vec::new();
    for there in content_files(&folder, mods)? {
        if !there.is_on || !there.path.is_file() {
            continue;
        }
        let place = place_of(&there.path);
        let origin = match place {
            Some(place) => Origin::Project {
                source: mods[place].source.clone(),
                id: mods[place].id.clone(),
            },
            None => Origin::File {
                file: there.file.to_string(),
            },
        };
        let file = Wanted {
            sha512: remembered_sha512(&there.path)?,
            from: there.path,
            file: there.file,
            origin,
        };
        wanted.push((place.unwrap_or(mods.len()), file));
    }
    wanted.sort_by_cached_key(|(place, file)| (*place, file.file.key()));
    Ok(wanted.into_iter().map(|(_, file)| file).collect())
}

fn mods_of(pack: &PackDir) -> Vec<InstalledMod> {
    match pack.manifest() {
        Ok(manifest) => manifest.map_or_else(Vec::new, |manifest| manifest.mods),
        Err(error) => {
            log::warn!(
                "Can't tell what the files of {:?} are: {error:#}",
                pack.name()
            );
            Vec::new()
        }
    }
}

impl GameDir {
    /// Has the game's folders hold the resource packs and shaders of the modpack
    /// that is applied here, and none of another one. What is right already is
    /// left alone. Only while no game that could be asked about runs here.
    pub fn refresh_content(&self, mc_folder: &Path) -> Result<()> {
        // Whoever has neither needs no lock, which makes a folder.
        let Some(pack) = self.applied_pack(mc_folder) else {
            if Record::read(&self.root).placed.is_empty() {
                return Ok(());
            }
            let lock = crate::pack_dir::lock_packs(mc_folder)?;
            return self.place_content(&lock, None);
        };
        let pack = PackDir::at(mc_folder, &pack);
        self.place_content(&pack.lock()?, Some(&pack))
    }

    /// The files of the applied modpack that aren't in the game's folders since
    /// the player has another file of that name there.
    pub fn content_kept_out(&self, mc_folder: &Path) -> Result<Vec<FileInPack>> {
        let Some(pack) = self.applied_pack(mc_folder) else {
            return Ok(Vec::new());
        };
        let pack = PackDir::at(mc_folder, &pack);
        let ours = self.placed_files();
        let wanted = wanted(&pack, &mods_of(&pack))?.into_iter();
        let kept_out = wanted.filter(|wanted| {
            let there = find_file(&wanted.file.folder_in(&self.root), &wanted.file.name);
            !ours.contains(&wanted.file)
                && there.is_some_and(|there| {
                    remembered_sha512(&there.path).map_or(true, |sha512| sha512 != wanted.sha512)
                })
        });
        Ok(kept_out.map(|wanted| wanted.file).collect())
    }

    /// The names, without the folder and as they are while they are on, of the
    /// files of this kind that are a modpack's.
    pub fn content_of_modpack(&self, kind: ContentKind) -> Vec<String> {
        let mut files = self.placed_files();
        files.retain(|file| file.kind == Some(kind));
        files.into_iter().map(|file| file.name).collect()
    }

    /// Whether the file at `path` is there for a modpack.
    pub(crate) fn is_of_modpack(&self, path: &Path) -> bool {
        let mut placed = Record::read(&self.root).placed.into_iter();
        placed.any(|placed| {
            let there = placed.find(&self.root, remembered_sha512);
            there.is_some_and(|there| there.path == path)
        })
    }

    fn placed_files(&self) -> Vec<FileInPack> {
        let placed = Record::read(&self.root).placed.into_iter();
        placed
            .filter(|placed| placed.find(&self.root, remembered_sha512).is_some())
            .filter_map(|placed| placed.file())
            .collect()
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
                Some((placed, there?))
            })
            .collect();

        let mut record = Record {
            placed: Vec::new(),
            chosen_once: old.chosen_once.clone(),
        };
        let mut missing = Vec::new();
        for file in &wanted {
            let name = file.file.to_string();
            let mine = ours.iter().find(|(placed, _)| placed.file == name);
            let is_there = find_file(&file.file.folder_in(root), &file.file.name).is_some();
            match mine {
                None if is_there => log::warn!(
                    "{name} isn't put into {}, which has another one of that name",
                    root.display()
                ),
                Some((placed, _)) if placed.sha512 == file.sha512 => {
                    record.placed.push(file.placed());
                }
                _ => missing.push((file, mine)),
            }
        }

        let intent = Record {
            placed: ours
                .iter()
                .map(|(placed, _)| (*placed).clone())
                .chain(missing.iter().map(|(file, _)| file.placed()))
                .collect(),
            ..record.clone()
        };
        if intent != old {
            intent.write(root)?;
        }

        let mut first_error = None;
        let is_wanted =
            |placed: &Placed| wanted.iter().any(|it| it.file.to_string() == placed.file);
        for (file, mine) in missing {
            let replaced = mine.or_else(|| {
                let mut stale = ours.iter().filter(|(placed, _)| !is_wanted(placed));
                stale.find(|(placed, _)| placed.origin == file.origin)
            });
            let is_off = replaced.is_some_and(|(_, there)| !there.is_on);
            match put(file, root, is_off, mine.is_some()) {
                Ok(()) => record.placed.push(file.placed()),
                // The player's since it was looked at.
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => {
                    record
                        .placed
                        .extend(mine.map(|(placed, _)| (*placed).clone()));
                    first_error.get_or_insert(error);
                }
            }
        }
        let stale: Vec<_> = ours
            .iter()
            .filter(|(placed, _)| !is_wanted(placed))
            .collect();
        for (placed, _) in &stale {
            if let Err(error) = self.settle_choice(placed, &wanted, &mut record) {
                log::warn!("Couldn't tell whether {} is chosen: {error:#}", placed.file);
            }
        }
        let before_removal = Record {
            chosen_once: record.chosen_once.clone(),
            ..intent
        };
        if before_removal.chosen_once != old.chosen_once {
            before_removal.write(root)?;
        }
        for (placed, there) in stale {
            step();
            if let Err(error) = std::fs::remove_file(&there.path) {
                log::warn!("Couldn't take back {}: {error}", there.path.display());
                record.placed.push((*placed).clone());
            }
        }
        if record != before_removal {
            record.write(root)?;
        }
        first_error.map_or(Ok(()), |error| Err(error.into()))
    }

    /// Before `placed` is taken back: a newer version of it is chosen in its
    /// place, and what is chosen as it goes is chosen again when it comes back.
    fn settle_choice(&self, placed: &Placed, wanted: &[Wanted], record: &mut Record) -> Result<()> {
        let Some((kind, file)) = placed.file().and_then(|file| Some((file.kind?, file))) else {
            return Ok(());
        };
        let newer = wanted.iter().find(|wanted| {
            wanted.origin == placed.origin && record.placed.contains(&wanted.placed())
        });
        if let Some(newer) = newer {
            step();
            return follow_rename(&self.root, kind, &file.name, &newer.file.name);
        }
        if record.chosen_once.contains(&placed.origin) && is_chosen(&self.root, kind, &file.name)? {
            record.chosen_once.retain(|once| *once != placed.origin);
        }
        Ok(())
    }
}

/// Puts the file into the game's folder: as another name of the modpack's, or as
/// a copy where the drive can't do that. What is there stays unless it `replaces`
/// that.
fn put(file: &Wanted, root: &Path, is_off: bool, replaces: bool) -> std::io::Result<()> {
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
    let put = if replaces {
        std::fs::rename(&partial, &to)
    } else {
        match std::fs::hard_link(&partial, &to) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => {
                if to.symlink_metadata().is_ok() {
                    Err(Error::from(ErrorKind::AlreadyExists))
                } else {
                    std::fs::rename(&partial, &to)
                }
            }
            linked => linked,
        }
    };
    step();
    let _ = std::fs::remove_file(&partial);
    put
}

/// Where a test cuts the work short.
#[cfg(not(test))]
fn step() {}

#[cfg(test)]
use tests::step;

#[cfg(test)]
mod tests;
