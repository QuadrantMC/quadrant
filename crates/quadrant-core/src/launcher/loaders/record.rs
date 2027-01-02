//! What is known of an installed version of a loader: `loaders/<id>.json`,
//! written once everything it needs is there.

use std::{
    collections::HashSet,
    fs::{File, TryLockError},
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha1::Sha1;

use super::order;
use crate::{
    Result,
    fs::{lock_file, write_file_atomically},
    launcher::{
        files::{self, Check, Expected, FileJob},
        natives, paths,
        shared::Shared,
    },
    models::ModLoader,
};

/// A file in the libraries that can't be fetched by itself, or that the
/// version file doesn't name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct OwnFile {
    /// From the libraries on, with slashes.
    pub path: String,
    #[serde(flatten)]
    pub stamp: Stamp,
    /// Whether the installer brought or made it, so that only this version
    /// has it.
    pub made: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Record {
    /// The version's id among the version files.
    pub id: String,
    pub kind: ModLoader,
    pub minecraft: String,
    pub version: String,
    pub stable: bool,
    pub recommended: bool,
    /// Whether the whole game was installed with it, so that it starts
    /// without a network.
    pub complete: bool,
    /// The version file, which Quadrant wrote.
    #[serde(default)]
    pub version_file: Option<Stamp>,
    /// The loader's own copy of the game's jar, if it needs one.
    #[serde(default)]
    pub game_jar: Option<Stamp>,
    pub files: Vec<OwnFile>,
}

/// What a file was when it was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Stamp {
    pub sha1: String,
    pub size: u64,
}

impl Stamp {
    pub fn of(file: &Path) -> Result<Self> {
        Ok(Self {
            sha1: crate::fs::hash::<Sha1>(file)?,
            size: file.metadata()?.len(),
        })
    }

    /// What it takes to look whether `path` still is that file. It can't be
    /// fetched.
    fn job(&self, path: PathBuf) -> Result<FileJob> {
        Ok(FileJob {
            url: None,
            also_at: Vec::new(),
            path,
            size: Some(self.size),
            expected: Expected::sha1(&self.sha1)?,
            executable: false,
        })
    }
}

/// Held while an installer for a Minecraft version runs. Two of them make the
/// same files, and two instances may start the same one.
pub(super) async fn lock_installs(shared: &Shared, minecraft: &str) -> Result<File> {
    let name = format!(".{}.lock", paths::file_name(minecraft)?);
    std::fs::create_dir_all(shared.loaders())?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(shared.loaders().join(name))?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => tokio::time::sleep(LOOK_AGAIN).await,
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

const LOOK_AGAIN: Duration = Duration::from_millis(50);

fn path(shared: &Shared, id: &str) -> Result<PathBuf> {
    Ok(shared
        .loaders()
        .join(format!("{}.json", paths::file_name(id)?)))
}

/// Held for a moment while records are changed.
fn lock_records(shared: &Shared) -> Result<File> {
    Ok(lock_file(&shared.loaders().join(".records.lock"))?)
}

impl Record {
    /// Writes a new one, and has the others that share a file with it know that
    /// as it is now.
    pub fn add(&self, shared: &Shared) -> Result<()> {
        std::fs::create_dir_all(shared.loaders())?;
        let _lock = lock_records(shared)?;
        for mut other in Self::all(shared) {
            let mut changed = false;
            for file in &mut other.files {
                let now = self.files.iter().find(|now| now.path == file.path);
                if let Some(now) = now.filter(|now| now.stamp != file.stamp) {
                    file.stamp.clone_from(&now.stamp);
                    changed = true;
                }
            }
            if changed && other.id != self.id {
                other.write(shared)?;
            }
        }
        self.write(shared)
    }

    /// Changes the one on the disk, which another install may have changed
    /// since this one was read, and this one.
    pub fn change(&mut self, shared: &Shared, change: impl Fn(&mut Self)) -> Result<()> {
        let _lock = lock_records(shared)?;
        let mut there: Self = files::read_json(&path(shared, &self.id)?)?;
        change(&mut there);
        there.write(shared)?;
        change(self);
        Ok(())
    }

    fn write(&self, shared: &Shared) -> Result<()> {
        let record = serde_json::to_vec_pretty(self)?;
        Ok(write_file_atomically(path(shared, &self.id)?, record)?)
    }

    /// The record of `id`, unless something of the loader is missing.
    pub async fn read(shared: &Shared, id: &str, check: Check) -> Option<Self> {
        let record: Self = files::read_json(&path(shared, id).ok()?).ok()?;
        if record.id != id {
            return None;
        }
        let version_file = record.version_file.as_ref()?;
        let version_file = version_file.job(shared.version_file(id).ok()?).ok()?;
        let jobs = record.files.iter().map(|file| file.job(shared));
        let mut jobs = jobs.collect::<Result<Vec<_>>>().ok()?;
        if let Some(jar) = &record.game_jar {
            jobs.push(jar.job(shared.client_jar(id).ok()?).ok()?);
        }
        // Without addresses this only looks whether they are there.
        let there = async {
            files::fetch_all(vec![version_file], Check::Full, &|_| {}).await?;
            files::fetch_all(jobs, check, &|_| {}).await
        };
        match there.await {
            Ok(()) => Some(record),
            Err(error) => {
                log::warn!("{id} has to be installed again: {error:#}");
                None
            }
        }
    }

    /// Everything installed, the newest first.
    pub fn all(shared: &Shared) -> Vec<Self> {
        let entries = std::fs::read_dir(shared.loaders()).into_iter().flatten();
        let mut records: Vec<Self> = entries
            .flatten()
            .filter(|entry| entry.path().is_file())
            .filter_map(|entry| files::read_json(&entry.path()).ok())
            .collect();
        records.sort_by(|a, b| order::compare(&b.version, &a.version));
        records
    }

    /// Deletes it with the files that none of `others` has.
    pub fn delete(&self, shared: &Shared, others: &[&Self]) -> Result<()> {
        let kept: HashSet<_> = others
            .iter()
            .flat_map(|other| &other.files)
            .map(|file| &file.path)
            .collect();
        // The record first: without it the rest is just not installed.
        std::fs::remove_file(path(shared, &self.id)?)?;
        if let Some(folder) = shared.version_file(&self.id)?.parent() {
            std::fs::remove_dir_all(folder)?;
        }
        natives::delete(shared, &self.id)?;
        for file in &self.files {
            if file.made && !kept.contains(&file.path) {
                let path = shared.libraries().join(paths::relative(&file.path)?);
                // One that is gone already is no reason to leave the others.
                let _ = std::fs::remove_file(path);
            }
        }
        Ok(())
    }
}

impl OwnFile {
    /// The file at `path` in the libraries, as it is now.
    pub fn of(shared: &Shared, path: &str, made: bool) -> Result<Self> {
        let file = shared.libraries().join(paths::relative(path)?);
        Ok(Self {
            path: path.to_string(),
            stamp: Stamp::of(&file)?,
            made,
        })
    }

    pub fn is_intact(&self, shared: &Shared) -> bool {
        Self::of(shared, &self.path, self.made).is_ok_and(|now| now.stamp == self.stamp)
    }

    fn job(&self, shared: &Shared) -> Result<FileJob> {
        let path = shared.libraries().join(paths::relative(&self.path)?);
        self.stamp.job(path)
    }
}
