//! What is known of an installed version of a loader: `loaders/<id>.json`,
//! written once everything it needs is there.

use std::{collections::HashSet, path::PathBuf};

use serde::{Deserialize, Serialize};
use sha1::Sha1;

use super::order;
use crate::{
    Result,
    fs::write_file_atomically,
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
    pub sha1: String,
    pub size: u64,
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
    pub files: Vec<OwnFile>,
}

fn path(shared: &Shared, id: &str) -> Result<PathBuf> {
    Ok(shared
        .loaders()
        .join(format!("{}.json", paths::file_name(id)?)))
}

impl Record {
    pub fn write(&self, shared: &Shared) -> Result<()> {
        std::fs::create_dir_all(shared.loaders())?;
        let record = serde_json::to_vec_pretty(self)?;
        Ok(write_file_atomically(path(shared, &self.id)?, record)?)
    }

    /// The record of `id`, unless something of the loader is missing.
    pub async fn read(shared: &Shared, id: &str, check: Check) -> Option<Self> {
        let record: Self = files::read_json(&path(shared, id).ok()?).ok()?;
        if record.id != id || !shared.version_file(id).ok()?.is_file() {
            return None;
        }
        let jobs: Result<Vec<_>> = record.files.iter().map(|file| file.job(shared)).collect();
        // Without addresses this only looks whether they are there.
        match files::fetch_all(jobs.ok()?, check, &|_| {}).await {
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
    pub fn delete(&self, shared: &Shared, others: &[Self]) -> Result<()> {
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
            sha1: files::hash::<Sha1>(&file)?,
            size: file.metadata()?.len(),
            made,
        })
    }

    fn job(&self, shared: &Shared) -> Result<FileJob> {
        Ok(FileJob {
            url: None,
            path: shared.libraries().join(paths::relative(&self.path)?),
            size: Some(self.size),
            expected: Expected::sha1(&self.sha1)?,
            executable: false,
        })
    }
}
