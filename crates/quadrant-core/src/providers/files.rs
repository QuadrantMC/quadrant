//! A project's files, for someone who wants to pick one.

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::Release;
use crate::models::ModLoader;

/// How finished its author calls a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseType {
    Release,
    Beta,
    Alpha,
}

/// A file as its provider lists it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFile {
    /// What [`FileChoice::Exact`](crate::install::FileChoice::Exact) installs
    /// it by.
    pub id: String,
    pub name: String,
    pub file_name: String,
    pub minecraft_versions: Vec<String>,
    /// Those Quadrant knows; a resource or shader pack may name others.
    pub loaders: Vec<ModLoader>,
    pub release_type: ReleaseType,
    pub published: DateTime<Utc>,
    pub download_count: i64,
    /// In bytes.
    pub size: u64,
    /// False when the author bars other apps from downloading it.
    #[serde(rename = "downloadable")]
    pub distributable: bool,
}

/// The newest of `files`, which come newest first, that isn't a beta or an
/// alpha, or else the newest at all.
pub fn newest_release<'a>(
    files: impl Iterator<Item = &'a ProjectFile> + Clone,
) -> Option<&'a ProjectFile> {
    let mut releases = files.clone();
    let mut files = files;
    releases
        .find(|file| file.release_type == ReleaseType::Release)
        .or_else(|| files.next())
}

/// Which files to list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileQuery {
    /// `None` for every version.
    pub minecraft: Option<String>,
    /// `None` for every loader.
    pub loader: Option<ModLoader>,
    /// How many files to skip.
    pub offset: u32,
}

/// A part of a project's files, the newest first.
#[derive(Clone, Debug, PartialEq)]
pub struct FilePage<File = ProjectFile> {
    pub files: Vec<File>,
    /// The offset of the files after these, when there may be any.
    pub next: Option<u32>,
}

/// The files asked for at a time, the most CurseForge gives.
pub(super) const FILES_PER_PAGE: u32 = 50;

impl<File> FilePage<File> {
    /// The page at `offset`, on which the provider listed `listed` files.
    pub(super) fn new(files: Vec<File>, offset: u32, listed: usize) -> Self {
        Self {
            files,
            next: (listed >= FILES_PER_PAGE as usize).then(|| offset + FILES_PER_PAGE),
        }
    }
}

impl FilePage<Release> {
    pub(super) fn listed(self) -> FilePage {
        FilePage {
            files: self.files.into_iter().map(|file| file.listed).collect(),
            next: self.next,
        }
    }
}

/// The loaders among `names`, each once.
pub(super) fn known_loaders<'a>(names: impl IntoIterator<Item = &'a String>) -> Vec<ModLoader> {
    let mut loaders = Vec::new();
    for name in names {
        let loader = ModLoader::from(name.clone());
        if loader != ModLoader::Unknown && !loaders.contains(&loader) {
            loaders.push(loader);
        }
    }
    loaders
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(id: &str, release_type: ReleaseType) -> ProjectFile {
        ProjectFile {
            id: id.to_string(),
            name: id.to_string(),
            file_name: format!("{id}.jar"),
            minecraft_versions: Vec::new(),
            loaders: Vec::new(),
            release_type,
            published: DateTime::default(),
            download_count: 0,
            size: 1,
            distributable: true,
        }
    }

    #[test]
    fn a_beta_is_only_the_newest_release_when_there_is_no_release() {
        let beta = file("beta", ReleaseType::Beta);
        let newest = file("newest", ReleaseType::Release);
        let older = file("older", ReleaseType::Release);
        let files = [beta.clone(), newest, older];
        assert_eq!(newest_release(files.iter()).unwrap().id, "newest");
        assert_eq!(newest_release([beta].iter()).unwrap().id, "beta");
        assert_eq!(newest_release([].iter()), None);
    }
}
