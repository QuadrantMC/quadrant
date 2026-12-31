//! The names of modpacks that are being imported. Each is taken from the start,
//! though its folder only gets it once all of it is there: an import that finds
//! another modpack there at the end would have been for nothing.

use std::{
    collections::HashSet,
    fs::{File, TryLockError},
    path::{Path, PathBuf},
};

use super::{IMPORTING, MANIFEST, PackDir, parse_manifest};
use crate::Result;

const LOCK: &str = ".lock";

/// The file that whoever makes a modpack in `folder` holds a lock on.
pub(crate) fn lock_of(folder: &Path) -> PathBuf {
    let mut path = folder.as_os_str().to_os_string();
    path.push(LOCK);
    path.into()
}

/// The name of the folder that the file `name` is the [`lock_of`], or else
/// `name`.
pub(crate) fn locked_by(name: &str) -> &str {
    name.strip_suffix(LOCK).unwrap_or(name)
}

/// The names in lowercase, whether or not case counts where they are.
pub(crate) fn importing(mc_folder: &Path) -> std::io::Result<HashSet<String>> {
    let folder = mc_folder.join("modpacks");
    if !folder.is_dir() {
        return Ok(HashSet::new());
    }
    let mut names = HashSet::new();
    for entry in folder.read_dir()? {
        let entry = entry?;
        let is_import = entry.file_name().to_string_lossy().starts_with(IMPORTING);
        // What a crash left has nobody who holds it.
        if is_import && is_held(&entry.path()) {
            let manifest = std::fs::read(entry.path().join(MANIFEST)).ok();
            let manifest = manifest.and_then(|raw| parse_manifest(&raw, "").ok());
            names.extend(manifest.map(|it| it.name.to_lowercase()));
        }
    }
    Ok(names)
}

fn is_held(folder: &Path) -> bool {
    let lock = File::open(lock_of(folder)).map(|file| file.try_lock());
    matches!(lock, Ok(Err(TryLockError::WouldBlock)))
}

impl PackDir {
    pub(crate) fn is_importing(&self) -> Result<bool> {
        Ok(importing(&self.mc_folder)?.contains(&self.name.to_lowercase()))
    }

    /// Whether a modpack has this name or is being imported under it. The caller
    /// holds the lock of the modpacks for as long as it goes by the answer.
    pub(crate) fn is_taken(&self) -> Result<bool> {
        Ok(self.path().symlink_metadata().is_ok() || self.is_importing()?)
    }
}
