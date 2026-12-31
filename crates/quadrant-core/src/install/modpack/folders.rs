//! What an install does to folders and files, undone again when it doesn't
//! finish.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use crate::{
    models::{FileInPack, InstalledMod},
    on_off::{entry_file, off_name},
};

/// A pack folder an install made, removed again unless the install finishes:
/// left behind, it would be listed as a pack and a retry would ask to replace
/// it.
pub(super) struct NewPackFolder {
    path: PathBuf,
    pub(super) installed: bool,
}

impl NewPackFolder {
    /// Makes the folder, or returns `None` when there already is one.
    pub(super) fn create(path: &Path) -> std::io::Result<Option<Self>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::create_dir(path) {
            Ok(()) => Ok(Some(Self {
                path: path.to_path_buf(),
                installed: false,
            })),
            Err(_) if path.is_dir() => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl Drop for NewPackFolder {
    fn drop(&mut self) {
        if self.installed {
            return;
        }
        // Only an empty folder goes, so a file added meanwhile keeps it.
        let _ = std::fs::remove_dir(&self.path);
    }
}

/// The files an install puts into the pack folder and those it takes out, all
/// put back as they were unless the install finishes: a new jar beside the old
/// manifest would be loaded with the mods it was to replace. Every name is a
/// path in the pack folder.
pub(super) struct FileSwap {
    pack: PathBuf,
    /// Where the files taken out wait, inside the pack folder so that a rename
    /// moves them.
    taken_out: PathBuf,
    removed: Vec<PathBuf>,
    placed: Vec<PathBuf>,
    renamed: Vec<(PathBuf, PathBuf)>,
    /// The folders it made in the pack folder.
    made: Vec<PathBuf>,
    pub(super) finished: bool,
}

impl FileSwap {
    pub(super) fn new(pack: &Path, staging: &StagingDir) -> std::io::Result<Self> {
        let taken_out = staging.0.join("taken-out");
        std::fs::create_dir(&taken_out)?;
        Ok(Self {
            pack: pack.to_path_buf(),
            taken_out,
            removed: Vec::new(),
            placed: Vec::new(),
            renamed: Vec::new(),
            made: Vec::new(),
            finished: false,
        })
    }

    /// Takes a file out of the pack, if it is there.
    pub(super) fn remove(&mut self, name: &Path) -> std::io::Result<()> {
        let path = self.pack.join(name);
        if std::fs::symlink_metadata(&path).is_ok_and(|found| !found.is_dir()) {
            let aside = self.taken_out.join(name);
            if let Some(folder) = aside.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::rename(path, aside)?;
            self.removed.push(name.to_path_buf());
        }
        Ok(())
    }

    /// Moves a file or a folder into the pack, in place of a file with its
    /// name.
    pub(super) fn place(&mut self, file: &Path, name: &Path) -> std::io::Result<()> {
        self.remove(name)?;
        let to = self.with_its_folder(name)?;
        std::fs::rename(file, to)?;
        self.placed.push(name.to_path_buf());
        Ok(())
    }

    /// Where `name` goes, once there is a folder for it.
    fn with_its_folder(&mut self, name: &Path) -> std::io::Result<PathBuf> {
        let to = self.pack.join(name);
        if let Some(folder) = to.parent().filter(|folder| !folder.is_dir()) {
            std::fs::create_dir(folder)?;
            self.made.push(folder.to_path_buf());
        }
        Ok(to)
    }

    /// Gives a file of the pack a name nothing there has.
    pub(super) fn rename(&mut self, from: &Path, name: &Path) -> std::io::Result<()> {
        let to = self.with_its_folder(name)?;
        std::fs::rename(from, &to)?;
        self.renamed.push((from.to_path_buf(), to));
        Ok(())
    }
}

impl Drop for FileSwap {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        for (from, to) in &self.renamed {
            if let Err(error) = std::fs::rename(to, from) {
                log::warn!("Couldn't rename {} back: {error}", to.display());
            }
        }
        for name in &self.placed {
            let path = self.pack.join(name);
            let _ = if path.is_dir() {
                std::fs::remove_dir_all(path)
            } else {
                std::fs::remove_file(path)
            };
        }
        for name in &self.removed {
            if let Err(error) = std::fs::rename(self.taken_out.join(name), self.pack.join(name)) {
                log::warn!("Couldn't put {} back: {error}", name.display());
            }
        }
        for folder in &self.made {
            // Not one with something in it.
            let _ = std::fs::remove_dir(folder);
        }
    }
}

/// Puts the files of `mods`, which are `wanted`, where they belong: those in
/// `staging` into the pack's `folder`, and the ones already there into the
/// folder of their type and under the name for on or off. The files of `old_mods` that none of them names go. In
/// the pack's own copy (`keeps_off`), what is off stays off.
pub(super) fn move_files_in(
    files: &mut FileSwap,
    staging: &Path,
    folder: &Path,
    old_mods: &[InstalledMod],
    mods: &[InstalledMod],
    wanted: &[FileInPack],
    keeps_off: bool,
) -> std::io::Result<()> {
    // Looked up before anything moves. Entries from an older URL policy still
    // name their jar.
    let old: Vec<_> = old_mods
        .iter()
        .filter_map(|old| Some((old, entry_file(folder, old)?)))
        .collect();
    let mut targets = HashSet::new();
    for (mod_, file) in mods.iter().zip(wanted) {
        let is_off = keeps_off
            && old
                .iter()
                .any(|(old, file)| !file.is_on && old.is_same_mod(mod_))
            && !file.path_in(folder).exists();
        let target = if is_off {
            file.renamed(off_name(&file.name))
        } else {
            file.clone()
        };
        let place = target.path_in(Path::new(""));
        let downloaded = file.path_in(staging);
        if downloaded.exists() {
            files.place(&downloaded, &place)?;
        } else if let Some(there) = entry_file(folder, mod_)
            && there.path != folder.join(&place)
        {
            files.rename(&there.path, &place)?;
        }
        targets.insert(key(&place));
    }
    for (_, file) in &old {
        if let Ok(name) = file.path.strip_prefix(folder)
            && !targets.contains(&key(name))
        {
            files.remove(name)?;
        }
    }
    Ok(())
}

/// The same for two paths that are one file on some system.
fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// The `.quadrant-install-*` folder a pack install downloads into. It is
/// removed however the install ends, including when its future is dropped.
pub(in crate::install) struct StagingDir(pub(in crate::install) PathBuf);

impl Drop for StagingDir {
    fn drop(&mut self) {
        // A cancelled download's last write still runs on another thread, and
        // Windows keeps the folder while its file is open.
        for _ in 0..50 {
            match std::fs::remove_dir_all(&self.0) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => return,
            }
        }
        log::warn!("Couldn't remove {}", self.0.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{models::modpack_path, test_support::setup_mc_folder};

    #[test]
    fn an_unfinished_new_pack_folder_stays_only_for_files_of_others() {
        let (_dir, mc_folder) = setup_mc_folder();
        let folder = modpack_path(&mc_folder, "alpha");
        let new_folder = NewPackFolder::create(&folder).unwrap().unwrap();
        assert!(NewPackFolder::create(&folder).unwrap().is_none());
        std::fs::write(folder.join("notes.txt"), "user file").unwrap();
        drop(new_folder);
        assert!(folder.join("notes.txt").exists());

        std::fs::remove_dir_all(&folder).unwrap();
        drop(NewPackFolder::create(&folder).unwrap().unwrap());
        assert!(!folder.exists());
    }
}
