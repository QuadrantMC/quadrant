//! Copying and deleting the folders of instances, which can have many GB.

use std::{
    fs::{File, FileTimes},
    io::{ErrorKind, Read as _, Write as _},
    path::{Path, PathBuf},
};

use anyhow::anyhow;

use crate::{Result, models::Transfer};

/// The lock of the folder with all instances, by which it is also known to be
/// one.
pub(super) const LOCK: &str = ".instances.lock";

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

/// A link is copied as one, so a modpack or a shared folder isn't doubled.
pub(super) fn copy_link_to(from: &Path, to: &Path) -> std::io::Result<()> {
    crate::game_dir::copy_link(from, to)
}

/// Copies `from` to `to` except for the paths in it that `skip` names.
pub(super) fn copy_folder(from: &Path, to: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<()> {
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
                copy_link_to(&entry.path(), &to.join(&path))?;
            } else if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() {
                std::fs::copy(entry.path(), to.join(&path))?;
            }
        }
    }
    Ok(())
}

/// Copies a file with its time, by which screenshots and reports are ordered,
/// and reads the copy again.
pub(super) fn copy_file(
    from: &Path,
    to: &Path,
    transfer: &mut Transfer,
    report: &dyn Fn(Transfer) -> bool,
) -> Result<bool> {
    let mut original = File::open(from)?;
    let mut copy = File::options()
        .create_new(true)
        .read(true)
        .write(true)
        .open(to)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = original.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        copy.write_all(&buffer[..read])?;
        transfer.bytes_done += read as u64;
        if !report(*transfer) {
            return Ok(false);
        }
    }
    copy.sync_data()?;
    let about = original.metadata()?;
    if let Ok(modified) = about.modified() {
        copy.set_times(FileTimes::new().set_modified(modified))?;
    }
    copy.set_permissions(about.permissions())?;
    drop(copy);
    if !is_same(from, to)? {
        return Err(anyhow!(
            "{} was changed or not copied right",
            from.display()
        ));
    }
    Ok(true)
}

pub(super) fn is_same(a: &Path, b: &Path) -> std::io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let (mut of_a, mut of_b) = (Vec::new(), Vec::new());
    loop {
        for (file, part) in [(&mut a, &mut of_a), (&mut b, &mut of_b)] {
            part.clear();
            file.take(1 << 20).read_to_end(part)?;
        }
        if of_a != of_b || of_a.is_empty() {
            return Ok(of_a == of_b);
        }
    }
}

/// Shows `each` everything at and in `root`, with its path from there. Folders
/// come before what is in them, and links aren't followed.
pub(super) fn walk(root: &Path, each: &mut dyn FnMut(&Path, &Path) -> Result<()>) -> Result<()> {
    let mut left = vec![PathBuf::new()];
    while let Some(path) = left.pop() {
        let entry = match path.as_os_str().is_empty() {
            true => root.to_path_buf(),
            false => root.join(&path),
        };
        let kind = match entry.symlink_metadata() {
            Ok(entry) => entry.file_type(),
            Err(error) if error.kind() == ErrorKind::NotFound && path.as_os_str().is_empty() => {
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        each(&entry, &path)?;
        if kind.is_dir() {
            for inner in std::fs::read_dir(&entry)? {
                left.push(path.join(inner?.file_name()));
            }
        }
    }
    Ok(())
}

/// The closest folder around `path` that is there.
pub(super) fn existing(path: &Path) -> &Path {
    let there = path.ancestors().find(|folder| folder.is_dir());
    there.unwrap_or(path)
}

/// As far as it can be told without writing. A rename has the last word.
pub(super) fn is_same_drive(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let drive = |path: &Path| path.metadata().map(|folder| folder.dev()).ok();
        drive(a) == drive(b)
    }
    #[cfg(not(unix))]
    {
        let drive = |path: &Path| {
            path.components()
                .next()
                .map(|part| part.as_os_str().to_ascii_lowercase())
        };
        drive(a) == drive(b)
    }
}
