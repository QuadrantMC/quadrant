//! What is noted of the files that Quadrant put into a game's folder.

use std::{io::ErrorKind, path::Path};

use serde::{Deserialize, Serialize};

use super::step;
use crate::{
    Result,
    fs::write_file_atomically,
    models::{FileInPack, ModSource},
    on_off::{DiskFile, find_file, off_name},
};

/// The record. It is about this folder alone, so no export has it and none that
/// an archive brings is taken.
pub(crate) const FILE: &str = ".quadrantContent.json";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(in crate::game_dir) struct Record {
    /// What Quadrant put there, or was about to.
    pub(in crate::game_dir) placed: Vec<Placed>,
    /// What was chosen in the game when it was new, so that it isn't again after
    /// the player has chosen otherwise.
    pub(in crate::game_dir) chosen_once: Vec<Origin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::game_dir) struct Placed {
    /// A [`FileInPack`] as text.
    pub(in crate::game_dir) file: String,
    pub(in crate::game_dir) sha512: String,
    pub(in crate::game_dir) origin: Origin,
}

/// What a file is of, whatever version it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(in crate::game_dir) enum Origin {
    Project {
        source: ModSource,
        id: String,
    },
    /// One that the modpack doesn't list, by its name.
    File {
        file: String,
    },
}

impl Placed {
    pub(in crate::game_dir) fn file(&self) -> Option<FileInPack> {
        FileInPack::read(&self.file).filter(|file| file.kind.is_some())
    }

    /// The file, on or off, unless it is gone or has become the player's, who can
    /// have one of the same name beside it. `sha512_of` hashes it.
    pub(in crate::game_dir) fn find(
        &self,
        root: &Path,
        sha512_of: impl Fn(&Path) -> std::io::Result<String>,
    ) -> Option<DiskFile> {
        let file = self.file()?;
        let folder = file.folder_in(root);
        let is_ours = |there: &DiskFile| {
            let is_a_file = there.path.symlink_metadata().is_ok_and(|it| it.is_file());
            is_a_file && sha512_of(&there.path).is_ok_and(|it| it == self.sha512)
        };
        find_file(&folder, &file.name).filter(is_ours).or_else(|| {
            let off = off_name(&file.name);
            find_file(&folder, &off).filter(is_ours)
        })
    }
}

impl Record {
    /// Without a record that can be read nothing is known to be Quadrant's, and
    /// then nothing is taken back.
    pub(in crate::game_dir) fn read(root: &Path) -> Self {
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

    /// What was chosen once as `from` isn't chosen again as `to`.
    pub(in crate::game_dir) fn carry_choice(&mut self, from: &Origin, to: &Origin) {
        if from != to && self.chosen_once.contains(from) {
            self.chosen_once.retain(|once| once != from && once != to);
            self.chosen_once.push(to.clone());
        }
    }

    /// No record says the same as one with nothing in it.
    pub(in crate::game_dir) fn write(&self, root: &Path) -> Result<()> {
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
