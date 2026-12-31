//! Data packs that were deleted from a world, which can be deleted after them.
//! Its folder's name doesn't say so, since another world can have it by then.

use std::path::Path;

use super::{DeletedKind, RecentlyDeleted, Record};
use crate::Result;

/// The file that makes a folder a world.
const LEVEL: &str = "level.dat";

impl Record {
    /// Where the world is that a data pack was in.
    fn world_path(&self) -> Option<&[String]> {
        match &self.path[..] {
            [world @ .., _datapacks, _pack] if self.kind == DeletedKind::DataPack => Some(world),
            _ => None,
        }
    }
}

impl RecentlyDeleted {
    /// Whether what `record` was deleted from is there, if that is a world.
    pub(super) fn has_world_of(&self, record: &Record) -> Result<bool> {
        let Some(world) = record.world_path() else {
            return Ok(true);
        };
        Ok(record.world.is_none() && self.at(world)?.join(LEVEL).is_file())
    }

    /// Notes that the world at `path` is deleted under `id` now, with the packs
    /// that were deleted from it before.
    pub(super) fn keep_packs_with(&self, id: &str, path: &[String]) {
        for (pack, mut record) in self.records() {
            if record.world.is_none() && record.world_path() == Some(path) {
                record.world = Some(id.to_string());
                self.note(&pack, &record);
            }
        }
    }

    /// Lets the packs go back that belong to the world `id`, which is at `path`
    /// again.
    pub(super) fn free_packs_of(&self, id: &str, path: &Path) {
        for (pack, mut record) in self.records() {
            if record.world.as_deref() != Some(id) {
                continue;
            }
            record.world = None;
            if let [.., world, _datapacks, _pack] = &mut record.path[..] {
                *world = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
            }
            self.note(&pack, &record);
        }
    }

    fn note(&self, id: &str, record: &Record) {
        if let Err(error) = self.write(id, record) {
            log::warn!("Couldn't note where {:?} belongs: {error:#}", record.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{DeletedFrom, DeletedItem};
    use super::*;
    use tempfile::{TempDir, tempdir};

    fn world(dir: &Path) {
        let packs = dir.join("saves/W/datapacks");
        std::fs::create_dir_all(&packs).unwrap();
        std::fs::write(dir.join("saves/W").join(LEVEL), "").unwrap();
        std::fs::write(packs.join("p.zip"), "pack").unwrap();
    }

    /// The pack `p.zip` deleted from the world `W`, and then that.
    fn deleted() -> (TempDir, RecentlyDeleted, [DeletedItem; 2]) {
        let dir = tempdir().unwrap();
        world(dir.path());
        let from = DeletedFrom::minecraft(dir.path());
        let pack = dir.path().join("saves/W/datapacks/p.zip");
        let pack = from.put_file(DeletedKind::DataPack, &pack).unwrap();
        let world = dir.path().join("saves/W");
        let world = from.put_file(DeletedKind::World, &world).unwrap();
        let deleted = RecentlyDeleted::of(dir.path());
        (dir, deleted, [pack, world])
    }

    fn is_refused(deleted: &RecentlyDeleted, pack: &DeletedItem) -> bool {
        let error = crate::error::user_facing(deleted.restore(&pack.id).unwrap_err());
        error.to_string() == "errorDeletedFromMissing"
    }

    #[test]
    fn a_pack_goes_back_into_its_own_world_only() {
        let (dir, deleted, [pack, own]) = deleted();
        assert!(is_refused(&deleted, &pack));
        assert!(!dir.path().join("saves/W").exists());
        // Another one with its name.
        world(dir.path());
        assert!(is_refused(&deleted, &pack));
        let own = deleted.restore(&own.id).unwrap().path;
        assert!(own.ends_with("saves/W (2)"));
        let pack = deleted.restore(&pack.id).unwrap().path;
        assert_eq!(pack, own.join("datapacks/p.zip"));
    }

    #[test]
    fn a_pack_of_a_world_that_somebody_else_deleted_stays() {
        let dir = tempdir().unwrap();
        world(dir.path());
        let pack = dir.path().join("saves/W/datapacks/p.zip");
        let from = DeletedFrom::minecraft(dir.path());
        let pack = from.put_file(DeletedKind::DataPack, &pack).unwrap();
        std::fs::remove_dir_all(dir.path().join("saves/W")).unwrap();
        let deleted = RecentlyDeleted::of(dir.path());
        assert!(is_refused(&deleted, &pack));
        assert!(!dir.path().join("saves/W").exists());
    }

    #[test]
    fn a_world_goes_for_good_with_its_packs() {
        let (dir, deleted, [_, own]) = deleted();
        world(dir.path());
        let other = dir.path().join("saves/W/datapacks/p.zip");
        let from = DeletedFrom::minecraft(dir.path());
        let other = from.put_file(DeletedKind::DataPack, &other).unwrap();
        deleted.delete(&own.id).unwrap();
        let left: Vec<_> = deleted.list().into_iter().map(|item| item.id).collect();
        assert_eq!(left, [other.id.as_str()]);
        deleted.restore(&other.id).unwrap();
    }
}
