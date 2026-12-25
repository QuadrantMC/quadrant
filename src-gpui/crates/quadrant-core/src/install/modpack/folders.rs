//! The folders an install makes, removed again when it doesn't finish.

use std::path::{Path, PathBuf};

/// A pack folder an install made, removed again unless the install finishes:
/// left behind, it would be listed as a pack and a retry would ask to replace
/// it.
pub(super) struct NewPackFolder {
    path: PathBuf,
    pub(super) placed: Vec<PathBuf>,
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
                placed: Vec::new(),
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
        for file in &self.placed {
            let _ = std::fs::remove_file(file);
        }
        // Only an empty folder goes, so a file added meanwhile keeps it.
        let _ = std::fs::remove_dir(&self.path);
    }
}

/// The `.quadrant-install-*` folder a pack install downloads into. It is
/// removed however the install ends, including when its future is dropped.
pub(super) struct StagingDir(pub(super) PathBuf);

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
    fn an_unfinished_new_pack_folder_removes_what_it_placed_and_nothing_else() {
        let (_dir, mc_folder) = setup_mc_folder();
        let folder = modpack_path(&mc_folder, "alpha");
        let mut new_folder = NewPackFolder::create(&folder).unwrap().unwrap();
        assert!(NewPackFolder::create(&folder).unwrap().is_none());
        std::fs::write(folder.join("placed.jar"), "jar").unwrap();
        new_folder.placed.push(folder.join("placed.jar"));
        std::fs::write(folder.join("notes.txt"), "user file").unwrap();
        drop(new_folder);

        assert!(!folder.join("placed.jar").exists());
        assert!(folder.join("notes.txt").exists());
    }
}
