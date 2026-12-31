//! Instances that are deleted, and come back.

use super::Instances;
use crate::{
    Result,
    recently_deleted::{DeletedFrom, DeletedItem, DeletedKind, Deletion, RecentlyDeleted},
};

impl Instances {
    /// What is deleted in any instance, and the instances themselves.
    pub fn recently_deleted(&self) -> Result<RecentlyDeleted> {
        Ok(RecentlyDeleted::of(&self.root()?))
    }

    /// For what is deleted from the instance `id`.
    pub fn deleted_from(&self, id: &str) -> Result<DeletedFrom> {
        let name = self.get(id)?.name;
        Ok(DeletedFrom::instance(&self.root()?, id, &name))
    }

    /// Moves an instance to what was recently deleted, with its worlds and its
    /// own mods. A modpack that is applied to it stays.
    pub fn delete(&self, id: &str) -> Result<DeletedItem> {
        let lock = self.lock()?;
        let folder = self.folder(id)?;
        let name = self.get(id).map(|instance| instance.name);
        RecentlyDeleted::of(&lock.root).put(Deletion {
            kind: DeletedKind::Instance,
            path: &folder,
            name: name.as_deref().unwrap_or(id),
            from: None,
            inside: None,
            places: None,
        })
    }

    /// Puts a deleted instance back and returns its id. Modpacks that are always
    /// played with another one by now stay with that.
    pub fn restore(&self, deleted: &str) -> Result<String> {
        let lock = self.lock()?;
        let others = self.list()?.instances;
        let restored = RecentlyDeleted::of(&lock.root).restore(deleted)?;
        let id = restored.path.file_name().unwrap_or_default();
        let id = id.to_string_lossy().into_owned();
        // One that can't be read was already so before.
        if let Ok(mut instance) = self.get(&id) {
            let bound = instance.bound_modpacks.len();
            instance
                .bound_modpacks
                .retain(|pack| !others.iter().any(|other| other.is_bound_to(pack)));
            if instance.bound_modpacks.len() != bound {
                lock.write(&instance)?;
            }
        }
        Ok(id)
    }

    /// Deletes an instance for good, which is for one that nobody has used yet.
    pub fn erase(&self, id: &str) -> Result<()> {
        let lock = self.lock()?;
        let folder = self.folder(id)?;
        // Renamed first: it either is gone at once, or is still whole because
        // something uses it.
        let hidden = lock.hidden_folder()?;
        std::fs::rename(folder, &hidden.folder)?;
        log::info!("Deleting the instance {id:?}");
        Ok(())
    }
}
