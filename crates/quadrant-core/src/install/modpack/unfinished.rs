//! Where a modpack is until all of it is there: beside the others, under a name
//! that no list shows. What a crash leaves of one is deleted at the next start.

use std::{
    collections::BTreeSet,
    fs::File,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use super::folders::StagingDir;
use crate::{
    Result,
    error::ErrorCode,
    fs::write_file_atomically,
    pack_dir::{
        COPYING, IMPORTING, MANIFEST, PackDir,
        importing::{lock_of, locked_by},
        lock_packs,
    },
};

/// The folder of a modpack that isn't one yet. It is deleted at the end, unless
/// it got another name.
pub(super) struct Unfinished {
    folder: StagingDir,
    _in_use: InUse,
}

impl Unfinished {
    /// For `pack`, whose name no other can get meanwhile. Fails with
    /// [`ErrorCode::ModpackExists`] if one has it.
    pub fn create(pack: &PackDir) -> Result<Self> {
        let _lock = pack.lock()?;
        if pack.is_taken()? {
            return Err(ErrorCode::ModpackExists.into());
        }
        let name = format!("{IMPORTING}{}", uuid::Uuid::new_v4().simple());
        let folder = pack.path().with_file_name(name);
        let in_use = InUse::take(&folder)?;
        std::fs::create_dir(&folder)?;
        let unfinished = Self {
            folder: StagingDir(folder),
            _in_use: in_use,
        };
        let manifest = pack.manifest_text(pack.empty_manifest())?;
        write_file_atomically(unfinished.folder().join(MANIFEST), manifest)?;
        Ok(unfinished)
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

impl InUse {
    /// Fails when somebody has it. Whoever calls this holds the lock of the
    /// modpacks, so that a new file isn't deleted before it is locked.
    fn take(folder: &Path) -> std::io::Result<Self> {
        let path = lock_of(folder);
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
    delete_unfinished(mc_folder, SystemTime::now())
}

fn delete_unfinished(mc_folder: &Path, now: SystemTime) -> Result<()> {
    let modpacks = mc_folder.join("modpacks");
    if !modpacks.is_dir() {
        return Ok(());
    }
    let _lock = lock_packs(mc_folder)?;
    let entries = std::fs::read_dir(&modpacks)?.flatten();
    let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
    let names: BTreeSet<_> = names
        .map(|name| locked_by(&name).to_string())
        .filter(|name| is_unfinished(name))
        .collect();
    for name in names {
        let is_copy = name == COPYING;
        let folder = modpacks.join(name);
        let was_locked = lock_of(&folder).is_file();
        // A copy is only made under the lock of the modpacks.
        if !is_copy && !was_locked && !is_old(&folder, now) {
            continue;
        }
        if let Ok(_in_use) = InUse::take(&folder) {
            log::info!("Deleting {}, which was cut short", folder.display());
            drop(StagingDir(folder));
        }
    }
    Ok(())
}

/// Whether Quadrant gives a folder this name while it makes a modpack.
fn is_unfinished(name: &str) -> bool {
    let id = name.strip_prefix(IMPORTING).unwrap_or_default();
    name == COPYING || id.len() == 32 && uuid::Uuid::try_parse(id).is_ok()
}

/// Whether nobody can be at work in the folder any more. Quadrant 27.1.1-preview.6
/// left no lock beside it.
fn is_old(folder: &Path, now: SystemTime) -> bool {
    const LONGEST: Duration = Duration::from_secs(24 * 60 * 60);
    let changed = folder.symlink_metadata().and_then(|it| it.modified());
    let age = changed.map(|changed| now.duration_since(changed).unwrap_or_default());
    age.is_ok_and(|age| age > LONGEST)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::setup_mc_folder;

    const LEFT: &str = ".quadrant-import-0193b3a47c1e7d2a9f001234567890ab";
    const OLDER: &str = ".quadrant-import-0193b3a47c1e7d2a9f001234567890ac";

    fn names(folder: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(folder).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    #[test]
    fn only_what_nobody_works_on_is_deleted() {
        let (_dir, mc_folder) = setup_mc_folder();
        let modpacks = mc_folder.join("modpacks");
        // The last ones are named by somebody else.
        let others = [".quadrant-import-mine", ".quadrant-import", "Mine"];
        for name in [LEFT, OLDER, COPYING].iter().chain(&others) {
            std::fs::create_dir(modpacks.join(name)).unwrap();
            std::fs::write(modpacks.join(name).join("a.jar"), "a").unwrap();
        }
        std::fs::write(modpacks.join(format!("{LEFT}.lock")), "").unwrap();
        let working = Unfinished::create(&PackDir::at(&mc_folder, "Pack")).unwrap();
        std::fs::write(working.folder().join("b.jar"), "b").unwrap();
        assert_eq!(PackDir::all(&mc_folder).unwrap().len(), 2);
        let text = std::fs::read_to_string(working.folder().join(MANIFEST)).unwrap();
        let of_left = text.replace("Pack", "Left");
        std::fs::write(modpacks.join(LEFT).join(MANIFEST), of_left).unwrap();
        let has_name = |name: &str| PackDir::at(&mc_folder, name).is_taken().unwrap();
        assert!(has_name("Pack") && !has_name("Left"));

        delete_unfinished_modpacks(&mc_folder).unwrap();
        assert!(!modpacks.join(LEFT).exists() && !modpacks.join(COPYING).exists());
        // An older Quadrant may be at work in it.
        assert!(modpacks.join(OLDER).join("a.jar").is_file());

        let later = SystemTime::now() + Duration::from_secs(2 * 24 * 60 * 60);
        delete_unfinished(&mc_folder, later).unwrap();
        assert!(working.folder().join("b.jar").is_file());
        drop(working);
        let mut left = vec![".modpacks.lock"];
        left.extend(others);
        left.sort();
        assert_eq!(names(&modpacks), left);
        for name in others {
            assert!(modpacks.join(name).join("a.jar").is_file(), "{name}");
        }
    }
}
