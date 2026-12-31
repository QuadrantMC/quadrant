//! What things are deleted from.

use std::path::{Path, PathBuf};

use super::{DeletedItem, DeletedKind, Deletion, RecentlyDeleted};
use crate::{Result, on_off::read_name};

/// The game that something is deleted from.
#[derive(Debug, Clone)]
pub struct DeletedFrom {
    deleted: RecentlyDeleted,
    /// Its folder, unless that is the one the deleted things are kept in.
    inside: Option<PathBuf>,
    name: Option<String>,
}

impl DeletedFrom {
    pub fn minecraft(mc_folder: &Path) -> Self {
        Self {
            deleted: RecentlyDeleted::of(mc_folder),
            inside: None,
            name: None,
        }
    }

    /// The instance called `name` in the folder `id` of `instances`, which
    /// belongs to Prism or to Quadrant.
    pub fn instance(instances: &Path, id: &str, name: &str) -> Self {
        Self {
            deleted: RecentlyDeleted::of(instances),
            inside: Some(instances.join(id)),
            name: Some(name.to_string()),
        }
    }

    pub(crate) fn put(&self, kind: DeletedKind, path: &Path, name: &str) -> Result<DeletedItem> {
        self.deleted.put(Deletion {
            kind,
            path,
            name,
            from: self.name.as_deref(),
            inside: self.inside.as_deref(),
            places: None,
        })
    }

    /// [`Self::put`] for a file or a folder that is called what it is.
    pub(crate) fn put_file(&self, kind: DeletedKind, path: &Path) -> Result<DeletedItem> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.put(kind, path, read_name(&name).0)
    }
}
