//! Where a modpack is until all of it is there: beside the others, under a name
//! that no list shows. What a crash leaves of one is deleted at the next start.

use std::{
    collections::BTreeSet,
    fs::File,
    path::{Path, PathBuf},
};

use super::folders::StagingDir;
use crate::{
    Result,
    pack_dir::{IMPORTING, lock_packs},
};

/// The folder of a modpack that isn't one yet. It is deleted at the end, unless
/// it got another name.
pub(super) struct Unfinished {
    folder: StagingDir,
    _in_use: InUse,
}

impl Unfinished {
    pub fn create(mc_folder: &Path) -> Result<Self> {
        let _lock = lock_packs(mc_folder)?;
        let name = format!("{IMPORTING}{}", uuid::Uuid::new_v4().simple());
        let folder = mc_folder.join("modpacks").join(name);
        let in_use = InUse::take(&folder)?;
        std::fs::create_dir(&folder)?;
        Ok(Self {
            folder: StagingDir(folder),
            _in_use: in_use,
        })
    }

    pub fn folder(&self) -> &Path {
        &self.folder.0
    }
}

/// Keeps other processes from taking a folder for a leftover.
struct InUse {
    path: PathBuf,
    file: Option<File>,
}

const LOCK: &str = ".lock";

impl InUse {
    /// Fails when somebody has it. Whoever calls this holds the lock of the
    /// modpacks, so that a new file isn't deleted before it is locked.
    fn take(folder: &Path) -> std::io::Result<Self> {
        let mut path = folder.as_os_str().to_os_string();
        path.push(LOCK);
        let path = PathBuf::from(path);
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)?;
        file.try_lock()?;
        let file = Some(file);
        Ok(Self { path, file })
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        self.file = None;
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Deletes what is left of modpacks whose making was cut short, and nothing that
/// is still being made.
pub fn delete_unfinished_modpacks(mc_folder: &Path) -> Result<()> {
    let modpacks = mc_folder.join("modpacks");
    if !modpacks.is_dir() {
        return Ok(());
    }
    let _lock = lock_packs(mc_folder)?;
    let entries = std::fs::read_dir(&modpacks)?.flatten();
    let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
    let names: BTreeSet<_> = names
        .filter(|name| name.starts_with(IMPORTING))
        .map(|name| name.strip_suffix(LOCK).unwrap_or(&name).to_string())
        .collect();
    for name in names {
        let folder = modpacks.join(name);
        if let Ok(_in_use) = InUse::take(&folder) {
            log::info!("Deleting {}, which was cut short", folder.display());
            drop(StagingDir(folder));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pack_dir::PackDir, test_support::setup_mc_folder};

    #[test]
    fn only_what_nobody_works_on_is_deleted() {
        let (_dir, mc_folder) = setup_mc_folder();
        let modpacks = mc_folder.join("modpacks");
        for left in [".quadrant-import-1", ".quadrant-import-copy", "Mine"] {
            std::fs::create_dir(modpacks.join(left)).unwrap();
            std::fs::write(modpacks.join(left).join("a.jar"), "a").unwrap();
        }
        std::fs::write(modpacks.join(".quadrant-import-1.lock"), "").unwrap();
        let working = Unfinished::create(&mc_folder).unwrap();
        std::fs::write(working.folder().join("b.jar"), "b").unwrap();
        assert_eq!(PackDir::all(&mc_folder).unwrap().len(), 1);

        delete_unfinished_modpacks(&mc_folder).unwrap();

        assert!(working.folder().join("b.jar").is_file());
        assert!(modpacks.join("Mine/a.jar").is_file());
        drop(working);
        let mut left: Vec<_> = std::fs::read_dir(&modpacks)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, [".modpacks.lock", "Mine"]);
    }
}
