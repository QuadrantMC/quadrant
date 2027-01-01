//! Moving all instances to another folder, which can be on another drive.
//!
//! On the same drive each instance is renamed, and [`JOURNAL`] says which, so
//! that a move that was cut short is undone by whoever comes next. To another
//! drive they are copied and compared first, and count from the moment that
//! the setting names the new folder. The old ones are only put aside.

use std::{
    ffi::OsString,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context as _, anyhow};

use super::{
    Instances, RUN,
    folders::{LOCK, copy_file, existing, is_same_drive, walk},
    journal::{JOURNAL, rename_all, undo},
};
use crate::{
    Result,
    error::ErrorCode,
    fs::{
        folders::{copy_link, free_space},
        lock_file,
    },
    models::Transfer,
};

/// What was copied so far.
const PARTIAL: &str = ".partial";
/// In an instance, what whoever works with it holds. Windows lets nobody
/// else read it.
const HELD: [&str; 2] = [RUN, "lock"];
/// Stays free on the drive, for what else is written meanwhile.
pub(super) const SPARE: u64 = 256 << 20;

/// What a move would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovePlan {
    pub from: PathBuf,
    /// The chosen folder, or one in it when that isn't empty.
    pub to: PathBuf,
    pub bytes: u64,
    /// On the same drive nothing is copied.
    pub is_same_drive: bool,
    /// The room on the drive of [`Self::to`], where the system says it.
    pub free: Option<u64>,
}

impl MovePlan {
    pub fn fits(&self) -> bool {
        self.is_same_drive || self.free.is_none_or(|free| free >= self.bytes + SPARE)
    }
}

/// What the instances take on their drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub bytes: u64,
    /// What is left there, where the system says it.
    pub free: Option<u64>,
}

/// How a move went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub to: PathBuf,
    /// Where the old instances are, if they were copied.
    pub old: Option<PathBuf>,
}

/// Is told how much was copied, and says whether to go on.
pub type OnCopied<'a> = &'a dyn Fn(Transfer) -> bool;

impl Instances {
    /// Reads the size of everything there is, which can take a while.
    pub fn usage(&self) -> Result<Usage> {
        let root = self.root()?;
        Ok(Usage {
            bytes: size(&root)?,
            free: free_space(existing(&root)).ok(),
        })
    }

    /// Looks what moving to `picked` takes, and whether it can be done.
    pub fn plan_move(&self, picked: &Path) -> Result<MovePlan> {
        let from = self.root()?;
        let to = self.destination(&from, picked)?;
        let is_there = existing(&to);
        Ok(MovePlan {
            bytes: size(&from)?,
            is_same_drive: from.is_dir() && is_same_drive(&from, is_there),
            free: free_space(is_there).ok(),
            from,
            to,
        })
    }

    /// Moves everything to `picked`. `switch` makes the new folder the one that
    /// counts. Returns `None` when `report` gave up, and then nothing changed.
    ///
    /// Whoever calls this sees to it that nothing uses an instance.
    pub fn move_to(
        &self,
        picked: &Path,
        switch: &dyn Fn(&Path) -> Result<()>,
        report: OnCopied<'_>,
    ) -> Result<Option<Moved>> {
        let lock = self.lock()?;
        let from = lock.root.clone();
        // A copy or a deletion that still goes on would lose its place.
        for leftover in self.leftovers(&from)? {
            leftover.map_err(|_| ErrorCode::InstanceRunning)?;
        }
        let to = self.destination(&from, picked)?;
        let unusable = || format!("{} can't be written to", to.display());
        std::fs::create_dir_all(&to)
            .with_context(unusable)
            .context(ErrorCode::InstancesFolderUnusable)?;
        let new_lock = lock_file(&to.join(LOCK))
            .with_context(unusable)
            .context(ErrorCode::InstancesFolderUnusable)?;
        if to == self.default && !names_in(&to)?.is_empty() {
            put_aside(&to)?;
        }
        let names = names_in(&from)?;

        let moved = match rename_all(&from, &to, &names) {
            Ok(()) => {
                if let Err(error) = switch(&to) {
                    undo(&from)?;
                    return Err(error);
                }
                let _ = std::fs::remove_file(from.join(JOURNAL));
                Moved { to, old: None }
            }
            Err(error) if error.kind() == ErrorKind::CrossesDevices => {
                let copied = copy_all(&from, &to, &names, report);
                if !matches!(copied, Ok(true)) {
                    let _ = std::fs::remove_dir_all(to.join(PARTIAL));
                    return copied.map(|_| None);
                }
                if let Err(error) = switch(&to) {
                    for name in &names {
                        std::fs::rename(to.join(name), to.join(PARTIAL).join(name))?;
                    }
                    std::fs::remove_dir_all(to.join(PARTIAL))?;
                    return Err(error);
                }
                let _ = std::fs::remove_dir(to.join(PARTIAL));
                // They count no more, wherever they are.
                let old = put_aside(&from).unwrap_or_else(|error| {
                    log::warn!("The old instances stay in {}: {error}", from.display());
                    from.clone()
                });
                Moved { to, old: Some(old) }
            }
            Err(error) => return Err(error.into()),
        };
        drop((lock, new_lock));
        if from != self.default && names_in(&from)?.is_empty() {
            let _ = std::fs::remove_file(from.join(LOCK));
            // Only goes if it is empty.
            let _ = std::fs::remove_dir(&from);
        }
        log::info!("Moved the instances to {}", moved.to.display());
        Ok(Some(moved))
    }

    fn destination(&self, from: &Path, picked: &Path) -> Result<PathBuf> {
        let refused = |why: &str| {
            anyhow!("{} {why}", picked.display()).context(ErrorCode::InstancesFolderUnusable)
        };
        let is_plain = |part| !matches!(part, Component::ParentDir | Component::CurDir);
        if !picked.is_absolute() || !picked.components().all(is_plain) {
            return Err(refused("isn't a complete path"));
        }
        // What a Flatpak's file dialog gives for a folder it can't see. Java
        // and its libraries don't start from there.
        if picked.starts_with("/run/user") && picked.iter().any(|part| part == "doc") {
            return Err(refused("is only lent to this app"));
        }
        let is_free = |folder: &Path| names_in(folder).map(|names| names.is_empty());
        let to = if picked == self.default || is_free(picked)? {
            picked.to_path_buf()
        } else {
            picked.join("instances")
        };
        let real = |folder: &Path| {
            let there = existing(folder);
            let rest = folder.strip_prefix(there).unwrap_or(Path::new(""));
            there.canonicalize().map(|there| there.join(rest))
        };
        let (real_from, real_to) = (real(from)?, real(&to)?);
        if real_to.starts_with(&real_from) || real_from.starts_with(&real_to) {
            return Err(refused("is where the instances are"));
        }
        if to != self.default && !is_free(&to)? {
            return Err(refused("has something in it already"));
        }
        Ok(to)
    }
}

/// What is in `folder`. Games go on writing meanwhile, so what is gone by the
/// time it is looked at doesn't count.
fn size(folder: &Path) -> Result<u64> {
    let mut bytes = 0;
    let mut left = match std::fs::read_dir(folder) {
        Ok(entries) => vec![entries],
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error.into()),
    };
    while let Some(entries) = left.pop() {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                left.extend(std::fs::read_dir(entry.path()));
            } else {
                bytes += content(&entry.path());
            }
        }
    }
    Ok(bytes)
}

/// What there is to copy of `entry`: folders and links have a size too.
fn content(entry: &Path) -> u64 {
    match entry.symlink_metadata() {
        Ok(entry) if entry.is_file() => entry.len(),
        _ => 0,
    }
}

/// Copies all and compares each file. Returns whether it wasn't given up.
fn copy_all(from: &Path, to: &Path, names: &[OsString], report: OnCopied<'_>) -> Result<bool> {
    let partial = to.join(PARTIAL);
    if partial.exists() {
        std::fs::remove_dir_all(&partial)?;
    }
    let mut transfer = Transfer::default();
    for name in names {
        walk(&from.join(name), &mut |entry, _| {
            transfer.files += 1;
            transfer.bytes += content(entry);
            Ok(())
        })?;
    }
    if free_space(to).is_ok_and(|free| free < transfer.bytes + SPARE) {
        return Err(ErrorCode::DiskFull.into());
    }
    std::fs::create_dir_all(&partial)?;
    let mut goes_on = report(transfer);
    for name in names {
        let copy = partial.join(name);
        let original = from.join(name);
        if original.symlink_metadata()?.is_dir() {
            std::fs::create_dir_all(&copy)?;
        }
        walk(&original, &mut |entry, path| {
            if !goes_on || path.iter().eq(HELD) {
                return Ok(());
            }
            // The entry itself, for what is no folder.
            let to = match path.as_os_str().is_empty() {
                true => copy.clone(),
                false => copy.join(path),
            };
            let kind = entry.symlink_metadata()?.file_type();
            if kind.is_symlink() {
                copy_link(entry, &entry.read_link()?, &to)?;
            } else if kind.is_dir() {
                std::fs::create_dir_all(&to)?;
            } else if kind.is_file() {
                goes_on = copy_file(entry, &to, &mut transfer, report)?;
            }
            transfer.files_done += 1;
            Ok(())
        })?;
        if !goes_on {
            return Ok(false);
        }
    }
    for name in names {
        std::fs::rename(partial.join(name), to.join(name))?;
    }
    Ok(true)
}

/// Moves what is in `folder` into a new one beside it.
fn put_aside(folder: &Path) -> std::io::Result<PathBuf> {
    let aside = (1..)
        .map(|number| folder.with_file_name(format!("instances-old-{number}")))
        .find(|aside| aside.symlink_metadata().is_err())
        .ok_or(ErrorKind::AlreadyExists)?;
    std::fs::create_dir(&aside)?;
    let moved = names_in(folder)?
        .iter()
        .try_for_each(|name| std::fs::rename(folder.join(name), aside.join(name)));
    if moved.is_err() {
        // Only goes if nothing got there.
        let _ = std::fs::remove_dir(&aside);
    }
    moved.map(|()| aside)
}

/// What there is in an instances folder besides what is only about it.
fn names_in(folder: &Path) -> std::io::Result<Vec<OsString>> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let names: std::io::Result<Vec<_>> = entries
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect();
    let mut names = names?;
    names.retain(|name| ![LOCK, JOURNAL, PARTIAL].iter().any(|own| name == own));
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests;
