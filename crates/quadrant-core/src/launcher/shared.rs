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

use super::{paths, sources::Sources};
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
}
