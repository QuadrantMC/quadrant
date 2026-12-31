//! The folder that instances are in, and the lock for changing something there.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use anyhow::Context as _;

use super::{
    FILE, Instance, Instances,
    folders::{LOCK, Leftover},
    journal,
};
use crate::{
    Result,
    error::ErrorCode,
    fs::{is_portable_file_name, lock_file, write_file_atomically},
    recently_deleted::RecentlyDeleted,
};

/// The folder that the user wants the instances in, as it is set now.
pub type Chosen = Arc<dyn Fn() -> Result<Option<PathBuf>> + Send + Sync>;

/// Held for every change, so that none starts from a state another one has
/// since replaced. The app and the CLI both make some.
pub(super) struct InstancesLock {
    pub root: PathBuf,
    _file: std::fs::File,
    _guard: MutexGuard<'static, ()>,
}

impl Instances {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            default: data_dir.join("instances"),
            chosen: None,
        }
    }

    /// As [`Self::new`], but in the folder that `chosen` names if it does. It is
    /// asked each time, so that a move by another process counts at once.
    pub fn in_chosen(data_dir: &Path, chosen: Chosen) -> Self {
        Self {
            chosen: Some(chosen),
            ..Self::new(data_dir)
        }
    }

    fn chosen(&self) -> Result<Option<PathBuf>> {
        self.chosen.as_ref().map_or(Ok(None), |chosen| chosen())
    }

    /// The folder they are in. A chosen one that isn't there is on a drive that
    /// isn't either, and making a new one in its place would hide the instances
    /// once the drive is back.
    pub(super) fn root(&self) -> Result<PathBuf> {
        match self.chosen()? {
            None => Ok(self.default.clone()),
            Some(folder) if folder.join(LOCK).is_file() => Ok(folder),
            Some(_) => Err(ErrorCode::InstancesFolderMissing.into()),
        }
    }

    pub(super) fn lock(&self) -> Result<InstancesLock> {
        static CHANGES: Mutex<()> = Mutex::new(());
        let guard = CHANGES.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let root = self.root()?;
            if root == self.default {
                std::fs::create_dir_all(&root)?;
            }
            let file = lock_file(&root.join(LOCK))?;
            // They may have been moved while this waited.
            if self.root()? == root {
                journal::undo(&root)?;
                return Ok(InstancesLock {
                    root,
                    _file: file,
                    _guard: guard,
                });
            }
        }
    }

    /// The folder they are in, which can be on a drive that isn't there now.
    pub fn place(&self) -> Result<PathBuf> {
        Ok(self.chosen()?.unwrap_or_else(|| self.default.clone()))
    }

    /// The one they are in unless the user wants another.
    pub fn default_place(&self) -> &Path {
        &self.default
    }
}

impl InstancesLock {
    pub fn write(&self, instance: &Instance) -> Result<()> {
        let path = self.root.join(&instance.id).join(FILE);
        Ok(write_file_atomically(
            path,
            serde_json::to_vec_pretty(instance)?,
        )?)
    }

    /// A name for a folder that is no instance, or no longer.
    pub fn hidden_folder(&self) -> Result<Leftover> {
        let name = uuid::Uuid::new_v4().simple().to_string();
        Ok(Leftover::take(&self.root, &name)?)
    }
}

/// A folder's name made from `name` that no instance has. Only of letters
/// that every system, and Java 8 on Windows, can have in a path.
pub(super) fn free_id(root: &Path, name: &str) -> Result<String> {
    let mut id = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '.' | '_') {
            id.push(character);
        } else if !id.ends_with('-') {
            id.push('-');
        }
    }
    id.truncate(40);
    let mut id = id.trim_matches(['-', '.']).to_string();
    if !is_portable_file_name(&id) {
        id = "instance".to_string();
    }
    // Any folder counts, and some systems take `A` and `a` for the same.
    let taken: Vec<_> = std::fs::read_dir(root)?
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .chain(RecentlyDeleted::of(root).instance_names())
        .map(|name| name.to_lowercase())
        .collect();
    let numbered = (2..).map(|number| format!("{id}-{number}"));
    let free = std::iter::once(id.clone())
        .chain(numbered)
        .find(|id| !taken.contains(&id.to_lowercase()));
    free.context("there are no numbers left")
}
