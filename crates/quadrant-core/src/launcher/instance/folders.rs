//! Copying and deleting the folders of instances, which can have many GB.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

/// A folder that is deleted at the end, unless it got another name.
pub(super) struct Leftover {
    pub folder: PathBuf,
    /// Taken while somebody works with the folder.
    lock: Option<std::fs::File>,
}

impl Leftover {
    /// Fails when somebody has it. Whoever calls this holds the lock of the
    /// instances, so that its own lock isn't deleted before it is taken.
    pub fn take(instances: &Path, name: &str) -> std::io::Result<Self> {
        let folder = instances.join(format!(".{name}"));
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(Self::lock_path(&folder))?;
        lock.try_lock()?;
        let lock = Some(lock);
        Ok(Self { folder, lock })
    }

    fn lock_path(folder: &Path) -> PathBuf {
        let mut name = folder.file_name().unwrap_or_default().to_os_string();
        name.push(".lock");
        folder.with_file_name(name)
    }
}

impl Drop for Leftover {
    fn drop(&mut self) {
        // Links in it are deleted and not followed.
        match std::fs::remove_dir_all(&self.folder) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                log::warn!("Couldn't delete all of {}: {error}", self.folder.display());
            }
            _ => {
                self.lock = None;
                let _ = std::fs::remove_file(Self::lock_path(&self.folder));
            }
        }
    }
}

/// Copies `from` to `to` except for the paths in it that `skip` names. A link
/// is copied as one, so a modpack or a shared folder isn't doubled.
pub(super) fn copy_folder(
    from: &Path,
    to: &Path,
    skip: &dyn Fn(&Path) -> bool,
) -> crate::Result<()> {
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        std::fs::create_dir_all(to.join(&folder))?;
        for entry in std::fs::read_dir(from.join(&folder))? {
            let entry = entry?;
            let path = folder.join(entry.file_name());
            if skip(&path) {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                crate::game_dir::copy_link(&entry.path(), &to.join(&path))?;
            } else if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() {
                std::fs::copy(entry.path(), to.join(&path))?;
            }
        }
    }
    Ok(())
}
