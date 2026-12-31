//! What an install does to folders and files, undone again when it doesn't
//! finish.

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use crate::{
    models::InstalledMod,
    on_off::{entry_file, find_file, off_name},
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
/// manifest would be loaded with the mods it was to replace.
pub(super) struct FileSwap {
    pack: PathBuf,
    /// Where the files taken out wait, inside the pack folder so that a rename
    /// moves them.
    taken_out: PathBuf,
    removed: Vec<OsString>,
    placed: Vec<OsString>,
    renamed: Vec<(PathBuf, PathBuf)>,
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
            finished: false,
        })
    }

    /// Takes a file out of the pack, if it is there.
    pub(super) fn remove(&mut self, name: &OsStr) -> std::io::Result<()> {
        let path = self.pack.join(name);
        if std::fs::symlink_metadata(&path).is_ok_and(|found| !found.is_dir()) {
            std::fs::rename(path, self.taken_out.join(name))?;
            self.removed.push(name.to_os_string());
        }
        Ok(())
    }

    /// Moves a file or a folder into the pack, in place of a file with its
    /// name.
    pub(super) fn place(&mut self, file: &Path, name: &OsStr) -> std::io::Result<()> {
        self.remove(name)?;
        std::fs::rename(file, self.pack.join(name))?;
        self.placed.push(name.to_os_string());
        Ok(())
    }

    /// Gives a file of the pack a name nothing there has.
    pub(super) fn rename(&mut self, from: &Path, name: &OsStr) -> std::io::Result<()> {
        let to = self.pack.join(name);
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
    }
}

/// Puts the files of `mods`, called `names`, where they belong: those in
/// `staging` into the pack's `folder`, and the ones already there under the
/// name for on or off. The files of `old_mods` that none of them names go. In
/// the pack's own copy (`keeps_off`), what is off stays off.
pub(super) fn move_files_in(
    files: &mut FileSwap,
    staging: &Path,
    folder: &Path,
    old_mods: &[InstalledMod],
    mods: &[InstalledMod],
    names: &[String],
    keeps_off: bool,
) -> std::io::Result<()> {
    // Looked up before anything moves. Entries from an older URL policy still
    // name their jar.
    let old: Vec<_> = old_mods
        .iter()
        .filter_map(|old| Some((old, entry_file(folder, old)?)))
        .collect();
    let mut targets = HashSet::new();
    for (mod_, name) in mods.iter().zip(names) {
        let is_off = keeps_off
            && old
                .iter()
                .any(|(old, file)| !file.is_on && old.is_same_mod(mod_))
            && !folder.join(name).exists();
        let target = if is_off { off_name(name) } else { name.clone() };
        let downloaded = staging.join(name);
        if downloaded.exists() {
            files.place(&downloaded, target.as_ref())?;
        } else if let Some(file) = find_file(folder, name)
            && file.is_on == is_off
        {
            files.rename(&file.path, target.as_ref())?;
        }
        targets.insert(target.to_lowercase());
    }
    for (_, file) in &old {
        if let Some(name) = file.path.file_name()
            && !targets.contains(&name.to_string_lossy().to_lowercase())
        {
            files.remove(name)?;
        }
    }
    Ok(())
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
