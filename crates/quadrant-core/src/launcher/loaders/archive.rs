//! The jar an installer is, and other jars.

use std::{
    io::Read as _,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use serde::de::DeserializeOwned;

use crate::{Result, error::ErrorCode, launcher::files};

pub(super) type Archive = zip::ZipArchive<std::io::BufReader<std::fs::File>>;

pub(super) fn open(path: &Path) -> Result<Archive> {
    let file = std::fs::File::open(path)?;
    zip::ZipArchive::new(std::io::BufReader::new(file))
        .with_context(|| format!("{} is no archive", path.display()))
        .context(ErrorCode::BadResponse)
}

/// The longest profile has 100 KB.
const MAX_JSON: u64 = 16 * 1024 * 1024;

pub(super) fn read_entry<T: DeserializeOwned>(archive: &mut Archive, name: &str) -> Result<T> {
    let mut text = Vec::new();
    archive
        .by_name(name)
        .with_context(|| format!("no {name} in the installer"))
        .context(ErrorCode::BadResponse)?
        .take(MAX_JSON)
        .read_to_end(&mut text)?;
    serde_json::from_slice(&text)
        .with_context(|| format!("{name} in the installer can't be read"))
        .context(ErrorCode::BadResponse)
}

/// Copies one file out of the archive to `to`, which gets its name once it is
/// complete.
pub(super) fn extract(archive: &mut Archive, name: &str, to: &Path) -> Result<()> {
    let mut entry = archive
        .by_name(name)
        .with_context(|| format!("no {name} in the installer"))
        .context(ErrorCode::BadResponse)?;
    std::fs::create_dir_all(to.parent().context("a file needs a folder")?)?;
    let partial = Partial(files::partial_path(to));
    let mut file = std::fs::File::create(&partial.0)?;
    std::io::copy(&mut entry, &mut file)?;
    drop(file);
    Ok(std::fs::rename(&partial.0, to)?)
}

/// A copy of the game's jar at `to` that has no signature, which no class
/// would match any more once the loader changed it.
pub(super) fn without_signature(game: &Path, to: &Path) -> Result<()> {
    let mut archive = open(game)?;
    std::fs::create_dir_all(to.parent().context("a file needs a folder")?)?;
    let partial = Partial(files::partial_path(to));
    let mut copy = zip::ZipWriter::new(std::fs::File::create(&partial.0)?);
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        if !entry.name()?.starts_with("META-INF/") {
            copy.raw_copy_file(entry)?;
        }
    }
    copy.finish()?;
    Ok(std::fs::rename(&partial.0, to)?)
}

/// A file that is gone unless it got its real name.
struct Partial(PathBuf);

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
