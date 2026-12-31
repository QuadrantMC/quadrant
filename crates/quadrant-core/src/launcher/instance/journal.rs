//! What a move of the instances is about to rename, so that one that was cut
//! short can be undone.

use std::{
    ffi::OsString,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::folders::is_same_drive;
use crate::{Result, fs::write_file_atomically};

pub(super) const JOURNAL: &str = ".moving.json";

#[derive(Serialize, Deserialize)]
pub(super) struct Journal {
    pub to: PathBuf,
    pub names: Vec<OsString>,
}

/// Undoes a move out of `from` that was cut short. Whoever calls this holds the
/// lock of `from`.
pub(super) fn undo(from: &Path) -> Result<()> {
    let journal = from.join(JOURNAL);
    let text = match std::fs::read(&journal) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let Journal { to, names } = serde_json::from_slice(&text)?;
    for name in names {
        let (there, back) = (to.join(&name), from.join(&name));
        if there.symlink_metadata().is_ok() && back.symlink_metadata().is_err() {
            std::fs::rename(there, back)?;
        }
    }
    log::warn!("Undid moving the instances to {}", to.display());
    Ok(std::fs::remove_file(journal)?)
}

/// Whether a move out of `from` goes on, or was cut short.
pub(super) fn is_moving(from: &Path) -> bool {
    from.join(JOURNAL).is_file()
}

/// Either renames all or none.
pub(super) fn rename_all(from: &Path, to: &Path, names: &[OsString]) -> std::io::Result<()> {
    let journal = Journal {
        to: to.to_path_buf(),
        names: names.to_vec(),
    };
    write_file_atomically(from.join(JOURNAL), serde_json::to_vec(&journal)?)?;
    let renamed = names
        .iter()
        .try_for_each(|name| std::fs::rename(from.join(name), to.join(name)));
    // Without an instance there is nothing to find out by.
    let renamed = renamed.and_then(|()| match names.is_empty() && !is_same_drive(from, to) {
        true => Err(ErrorKind::CrossesDevices.into()),
        false => Ok(()),
    });
    if renamed.is_err()
        && let Err(error) = undo(from)
    {
        return Err(std::io::Error::other(format!("{error:#}")));
    }
    renamed
}
