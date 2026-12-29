//! The files that all instances use together, under `<data_dir>/launcher`:
//!
//! - `versions/<id>/<id>.json` and `.jar`: version files, the game itself
//! - `libraries`: a Maven repository of the game's and the loaders' libraries
//! - `assets`: `indexes`, `objects`, `virtual` and `log_configs`
//! - `natives/<version>-<processor>-…`: what old versions need unpacked
//! - `runtimes`: Java, see [`java`](super::java)
//! - `loaders`: what the loaders' lists and installers leave
//! - `mesa`: Mesa's OpenGL for Windows

use std::path::{Path, PathBuf};

use super::{files, paths, sources::Sources};
use crate::Result;

/// Where the shared files are, and where missing ones come from.
#[derive(Debug, Clone)]
pub struct Shared {
    root: PathBuf,
    pub(super) sources: Sources,
}

impl Shared {
    pub fn new(data_dir: &Path) -> Self {
        #[cfg(any(test, feature = "test-support"))]
        if let Ok(base) = std::env::var("QUADRANT_TEST_LAUNCHER_BASE") {
            return Self::with_sources(data_dir, Sources::at(&base));
        }
        Self::with_sources(data_dir, Sources::default())
    }

    pub fn with_sources(data_dir: &Path, sources: Sources) -> Self {
        Self {
            root: data_dir.join("launcher"),
            sources,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn version_list(&self) -> PathBuf {
        self.root.join("versions").join("version_manifest_v2.json")
    }

    fn version_folder(&self, id: &str) -> Result<PathBuf> {
        Ok(self.root.join("versions").join(paths::file_name(id)?))
    }

    /// The version file of `id`, there or not.
    pub fn version_file(&self, id: &str) -> Result<PathBuf> {
        Ok(self.version_folder(id)?.join(format!("{id}.json")))
    }

    /// The game's jar of the Minecraft version `id`, there or not.
    pub fn client_jar(&self, id: &str) -> Result<PathBuf> {
        Ok(self.version_folder(id)?.join(format!("{id}.jar")))
    }

    pub fn libraries(&self) -> PathBuf {
        self.root.join("libraries")
    }

    pub fn assets(&self) -> PathBuf {
        self.root.join("assets")
    }

    pub fn natives(&self) -> PathBuf {
        self.root.join("natives")
    }

    pub fn runtimes(&self) -> PathBuf {
        self.root.join("runtimes")
    }

    pub fn loaders(&self) -> PathBuf {
        self.root.join("loaders")
    }

    pub fn mesa(&self) -> PathBuf {
        self.root.join("mesa")
    }

    /// Deletes what installs that were cut short have left, as when the
    /// computer loses its power. Don't call it while something is installed.
    pub fn delete_unfinished(&self) {
        let mut folders = vec![self.root.clone()];
        while let Some(folder) = folders.pop() {
            let entries = std::fs::read_dir(&folder).into_iter().flatten();
            for entry in entries.flatten() {
                let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
                let path = entry.path();
                let deleted = match (files::is_partial(&path), is_folder) {
                    (true, true) => std::fs::remove_dir_all(&path),
                    (true, false) => std::fs::remove_file(&path),
                    (false, true) => {
                        folders.push(path);
                        continue;
                    }
                    (false, false) => continue,
                };
                if let Err(error) = deleted {
                    log::warn!("Couldn't delete {}: {error}", path.display());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_unfinished_goes() {
        let dir = tempfile::tempdir().unwrap();
        let shared = Shared::new(dir.path());
        shared.delete_unfinished();
        let library = shared.libraries().join("a/1/a-1.jar");
        let natives = files::partial_path(&shared.natives().join("1.8.9-x64"));
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        std::fs::create_dir_all(natives.join("deep")).unwrap();
        for file in [&library, &files::partial_path(&library)] {
            std::fs::write(file, "jar").unwrap();
        }
        shared.delete_unfinished();
        let left = std::fs::read_dir(library.parent().unwrap()).unwrap();
        assert_eq!(left.count(), 1);
        assert!(library.is_file() && !natives.exists());
    }
}
