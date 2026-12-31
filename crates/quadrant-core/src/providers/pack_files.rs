//! The files of modpacks, asked about together: which there are behind the
//! numbers in a CurseForge pack, and where a file with some hash is published.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{Project, Provider, UnknownJar, curseforge, curseforge_fingerprint, modrinth};
use crate::{Result, error::ErrorCode, models::UniversalModFile};

/// CurseForge's numbers for a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileRef {
    pub project: u64,
    pub file: u64,
}

/// What CurseForge knows of a file, which can be nothing.
pub(crate) struct NamedFile {
    pub project: Option<Project>,
    pub file: Option<UniversalModFile>,
}

/// A file that Modrinth publishes.
#[derive(Clone)]
pub(crate) struct Published {
    /// The project's id.
    pub project: String,
    pub file: UniversalModFile,
}

/// What CurseForge knows of each of `wanted`, in their order.
pub(crate) async fn curseforge_files(wanted: &[FileRef]) -> Result<Vec<NamedFile>> {
    ask_curseforge()?;
    curseforge::named_files(wanted).await
}

/// CurseForge's numbers for those of `files` it publishes, by their SHA-1.
pub(crate) async fn on_curseforge(files: &[UnknownJar]) -> Result<HashMap<String, FileRef>> {
    ask_curseforge()?;
    if files.is_empty() {
        return Ok(HashMap::new());
    }
    curseforge_fingerprint::numbers_of(files).await
}

fn ask_curseforge() -> Result<()> {
    if Provider::CurseForge.is_available() {
        Ok(())
    } else {
        Err(ErrorCode::CurseforgeDisabled.into())
    }
}

/// The files with these SHA-1s that Modrinth publishes, by them.
pub(crate) async fn on_modrinth(sha1s: &[&str]) -> Result<HashMap<String, Published>> {
    if sha1s.is_empty() {
        return Ok(HashMap::new());
    }
    modrinth::published(sha1s).await
}

/// Those of these projects that Modrinth has.
pub(crate) async fn modrinth_projects(ids: &[&str]) -> Result<Vec<Project>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    modrinth::projects(ids).await
}
