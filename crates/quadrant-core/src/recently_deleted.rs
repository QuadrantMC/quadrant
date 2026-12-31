//! What the user deleted, kept for [`DAYS_KEPT`] days to be put back.
//!
//! A [`RecentlyDeleted`] belongs to a folder that Quadrant deletes something in,
//! and keeps it in `.quadrant-deleted` there. That is the same drive, so a world
//! of many GB is deleted and put back in a moment. For each thing there is a
//! folder `<id>`, which has the thing under its own name, and the record
//! `<id>.json`. The record comes first and goes last, so whatever a crash
//! leaves is either complete or has nothing in it.
//!
//! Where something was is kept relative to the folder this belongs to, so all of
//! it can move together.

mod empty;

use crate::{
    Result,
    entries::{Kept, icons::Icon},
    error::ErrorCode,
    fs::{
        folders::{free_path, is_partial, move_path, numbered, size_of},
        lock_file, write_file_atomically,
    },
    on_off::read_name,
};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::File,
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

pub const DAYS_KEPT: i64 = 30;

const FOLDER: &str = ".quadrant-deleted";
const LOCK: &str = ".lock";
/// Ends the name of what is being deleted for good.
const GONE: &str = ".gone";

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DeletedKind {
    Instance,
    Modpack,
    World,
    Screenshot,
    ResourcePack,
    ShaderPack,
    DataPack,
    /// Something a later Quadrant deleted.
    #[serde(other)]
    Unknown,
}

/// One thing that can be put back.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeletedItem {
    pub id: String,
    pub kind: DeletedKind,
    pub name: String,
    /// The name of the game it was in, if it was in one that has a name.
    pub from: Option<String>,
    pub deleted: DateTime<Utc>,
    /// When it is deleted for good, or sooner if the drive is nearly full.
    pub kept_until: DateTime<Utc>,
    /// In bytes. Of a folder it is only counted by [`RecentlyDeleted::list`].
    pub size: u64,
}

/// What a deleted modpack gets back: where it was applied, and what is kept
/// under its name, which another one can have meanwhile.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModpackPlaces {
    pub minecraft: bool,
    /// The ids of Quadrant's own instances that had it.
    #[serde(default)]
    pub instances: Vec<String>,
    /// The instance it was always played with.
    #[serde(default)]
    pub bound: Option<String>,
    /// Its group and icon in the list.
    #[serde(default)]
    pub entry: Kept,
    /// Its place as `launcher::places` stores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Value>,
}

/// What is to be deleted.
#[derive(Debug)]
pub(crate) struct Deletion<'a> {
    pub kind: DeletedKind,
    pub path: &'a Path,
    pub name: &'a str,
    pub from: Option<&'a str>,
    /// The folder without which it can't be put back, when what it was in is
    /// deleted too.
    pub inside: Option<&'a Path>,
    pub places: Option<ModpackPlaces>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
struct Record {
    kind: DeletedKind,
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    deleted: DateTime<Utc>,
    /// Where it was, seen from the folder all of this belongs to.
    path: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inside: Option<Vec<String>>,
    /// Counted when somebody asks for the first time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    places: Option<ModpackPlaces>,
}

/// Something that is back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    pub kind: DeletedKind,
    /// Its name may have got a number.
    pub path: PathBuf,
    pub places: Option<ModpackPlaces>,
}

/// What was deleted in one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentlyDeleted {
    base: PathBuf,
}

impl RecentlyDeleted {
    pub fn of(base: &Path) -> Self {
        Self {
            base: base.to_path_buf(),
        }
    }

    fn folder(&self) -> PathBuf {
        self.base.join(FOLDER)
    }

    fn record_path(&self, id: &str) -> PathBuf {
        self.folder().join(format!("{id}.json"))
    }

    /// Taken last, after the lock of whatever is deleted or put back.
    fn lock(&self) -> std::io::Result<File> {
        std::fs::create_dir_all(self.folder())?;
        lock_file(&self.folder().join(LOCK))
    }

    /// Moves something out of its place. It either is gone at once, or is still
    /// whole because something uses it.
    pub(crate) fn put(&self, deletion: Deletion<'_>) -> Result<DeletedItem> {
        let file_name = deletion.path.file_name().unwrap_or_default();
        let record = Record {
            kind: deletion.kind,
            name: deletion.name.to_string(),
            from: deletion.from.map(str::to_string),
            deleted: Utc::now(),
            path: self.parts(deletion.path)?,
            inside: deletion.inside.map(|path| self.parts(path)).transpose()?,
            size: deletion
                .path
                .symlink_metadata()?
                .is_file()
                .then(|| size_of(deletion.path)),
            places: deletion.places,
        };
        let _lock = self.lock()?;
        let id = Uuid::new_v4().simple().to_string();
        let folder = self.folder().join(&id);
        std::fs::create_dir(&folder)?;
        let moved = self
            .write(&id, &record)
            .and_then(|()| Ok(move_path(deletion.path, &folder.join(file_name))?));
        if let Err(error) = moved {
            let is_there = deletion.path.symlink_metadata().is_ok();
            // Copied to another drive and only partly deleted here, it is kept.
            if is_there && !folder.join(file_name).exists() {
                let _ = std::fs::remove_file(self.record_path(&id));
                let _ = std::fs::remove_dir(&folder);
            }
            return Err(error);
        }
        log::info!("Deleted {} for now", deletion.path.display());
        Ok(record.describe(&id, record.size.unwrap_or_default()))
    }

    /// Everything here, the latest first. The first time that a folder is listed
    /// this can take a while, to count its size.
    pub fn list(&self) -> Vec<DeletedItem> {
        let mut items: Vec<_> = self
            .records()
            .into_iter()
            .map(|(id, mut record)| {
                let size = record.size.unwrap_or_else(|| {
                    let size = size_of(&self.folder().join(&id));
                    record.size = Some(size);
                    if let Err(error) = self.update(&id, &record) {
                        log::warn!("Couldn't note the size of what was deleted: {error:#}");
                    }
                    size
                });
                record.describe(&id, size)
            })
            .collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.deleted));
        items
    }

    /// What a thing here is and the first folder it was in, or `None` if it isn't
    /// here.
    pub fn find_origin(&self, id: &str) -> Option<(DeletedKind, String)> {
        let (record, _) = self.find(id)?;
        Some((record.kind, record.path.into_iter().next()?))
    }

    /// Whether something that can be put back has the picture kept under this
    /// name as its icon.
    pub fn have_picture(&self, name: &str) -> bool {
        self.records().iter().any(|(_, record)| {
            let icon = record
                .places
                .as_ref()
                .and_then(|it| it.entry.icon.chosen.as_ref());
            matches!(icon, Some(Icon::Picture(picture)) if picture == name)
        })
    }

    /// The names that instances had here, so that no new one takes over what
    /// was deleted from an old one.
    #[cfg(feature = "launcher")]
    pub(crate) fn instance_names(&self) -> Vec<String> {
        self.records()
            .into_iter()
            .filter(|(_, record)| record.kind == DeletedKind::Instance)
            .filter_map(|(_, mut record)| record.path.pop())
            .collect()
    }

    /// Puts something back where it was. If that has its name again meanwhile,
    /// it gets a number. An instance and a modpack have a function of their own
    /// for this, which also brings back what they were connected to.
    pub fn restore(&self, id: &str) -> Result<Restored> {
        let _lock = self.lock()?;
        let (record, item) = self.find(id).ok_or(ErrorCode::DeletedMissing)?;
        if let Some(inside) = &record.inside
            && !self.at(inside)?.is_dir()
        {
            return Err(ErrorCode::DeletedFromMissing.into());
        }
        let wanted = self.at(&record.path)?;
        let (Some(folder), Some(name)) = (wanted.parent(), record.path.last()) else {
            return Err(ErrorCode::DeletedMissing.into());
        };
        std::fs::create_dir_all(folder)?;
        let path = free_path(folder, name, |name, number| match record.kind {
            // An id has no spaces.
            DeletedKind::Instance => format!("{name}-{number}"),
            _ => numbered(name, number),
        });
        move_path(&item, &path)?;
        self.forget(id);
        log::info!("Put {} back", path.display());
        Ok(Restored {
            kind: record.kind,
            path,
            places: record.places,
        })
    }

    /// Deletes something for good, with what was deleted from it before. This
    /// can take a while.
    pub fn delete(&self, id: &str) -> Result<()> {
        let lock = self.lock()?;
        let (record, _) = self.find(id).ok_or(ErrorCode::DeletedMissing)?;
        let mut gone = vec![self.make_gone(id)?];
        if record.kind == DeletedKind::Instance {
            for (id, _) in self
                .records()
                .iter()
                .filter(|(_, it)| it.inside.as_ref() == Some(&record.path))
            {
                gone.push(self.make_gone(id)?);
            }
        }
        drop(lock);
        for gone in gone {
            std::fs::remove_dir_all(gone)?;
        }
        Ok(())
    }

    /// Takes something out of the list, for the caller to delete without the
    /// lock.
    fn make_gone(&self, id: &str) -> Result<PathBuf> {
        let gone = self.folder().join(format!("{id}{GONE}"));
        std::fs::rename(self.folder().join(id), &gone)?;
        let _ = std::fs::remove_file(self.record_path(id));
        Ok(gone)
    }

    /// What is left once the thing itself has moved.
    fn forget(&self, id: &str) {
        let _ = std::fs::remove_dir(self.folder().join(id));
        let _ = std::fs::remove_file(self.record_path(id));
    }

    /// Those whose thing is there.
    fn records(&self) -> Vec<(String, Record)> {
        let entries = std::fs::read_dir(self.folder()).into_iter().flatten();
        entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let id = name.strip_suffix(".json")?;
                Some((id.to_string(), self.find(id)?.0))
            })
            .collect()
    }

    fn find(&self, id: &str) -> Option<(Record, PathBuf)> {
        // Also what keeps an id from leading somewhere else.
        Uuid::try_parse(id).ok()?;
        let raw = std::fs::read(self.record_path(id)).ok()?;
        let record = serde_json::from_slice(&raw)
            .inspect_err(|error| log::warn!("Can't read what {id} was: {error}"))
            .ok()?;
        Some((record, self.item(id)?))
    }

    /// The one thing in the folder of `id`.
    fn item(&self, id: &str) -> Option<PathBuf> {
        let mut entries = std::fs::read_dir(self.folder().join(id)).ok()?.flatten();
        // A copy from another drive that was cut short has its thing elsewhere.
        entries
            .find(|entry| !is_partial(&entry.file_name().to_string_lossy()))
            .map(|entry| entry.path())
    }

    fn write(&self, id: &str, record: &Record) -> Result<()> {
        write_file_atomically(self.record_path(id), serde_json::to_vec_pretty(record)?)?;
        Ok(())
    }

    fn update(&self, id: &str, record: &Record) -> Result<()> {
        let _lock = self.lock()?;
        if self.find(id).is_some() {
            self.write(id, record)?;
        }
        Ok(())
    }

    fn parts(&self, path: &Path) -> Result<Vec<String>> {
        let parts = path
            .strip_prefix(&self.base)?
            .iter()
            .map(|part| part.to_str().map(str::to_string));
        let parts: Option<Vec<_>> = parts.collect();
        Ok(parts
            .filter(|parts| !parts.is_empty())
            .ok_or(ErrorCode::InvalidRequest)?)
    }

    fn at(&self, parts: &[String]) -> Result<PathBuf> {
        let mut path = self.base.clone();
        for part in parts {
            let mut components = Path::new(part).components();
            match (components.next(), components.next()) {
                (Some(Component::Normal(_)), None) => path.push(part),
                _ => return Err(ErrorCode::DeletedMissing.into()),
            }
        }
        Ok(path)
    }
}

impl Record {
    fn kept_until(&self) -> DateTime<Utc> {
        self.deleted + TimeDelta::days(DAYS_KEPT)
    }

    fn describe(&self, id: &str, size: u64) -> DeletedItem {
        DeletedItem {
            id: id.to_string(),
            kind: self.kind,
            name: self.name.clone(),
            from: self.from.clone(),
            deleted: self.deleted,
            kept_until: self.kept_until(),
            size,
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::folders::partial_beside;
    use tempfile::{TempDir, tempdir};

    fn base() -> (TempDir, RecentlyDeleted) {
        let dir = tempdir().unwrap();
        let world = dir.path().join("game/saves/Hilltop/region");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("r.0.0.mca"), "chunks").unwrap();
        let deleted = RecentlyDeleted::of(dir.path());
        (dir, deleted)
    }

    fn world_from_game(dir: &Path) -> DeletedFrom {
        DeletedFrom::instance(dir, "game", "Alpha")
    }

    #[test]
    fn an_instance_goes_for_good_with_what_was_deleted_from_it() {
        let (dir, deleted) = base();
        let from = world_from_game(dir.path());
        let world = dir.path().join("game/saves/Hilltop");
        let world = from.put_file(DeletedKind::World, &world).unwrap();
        assert_eq!(world.name, "Hilltop");
        let instance = deleted
            .put(Deletion {
                kind: DeletedKind::Instance,
                path: &dir.path().join("game"),
                name: "Alpha",
                from: None,
                inside: None,
                places: None,
            })
            .unwrap();
        #[cfg(feature = "launcher")]
        assert_eq!(deleted.instance_names(), ["game"]);
        let origin = (DeletedKind::World, "game".to_string());
        assert_eq!(deleted.find_origin(&world.id), Some(origin));
        assert_eq!(code(deleted.restore(&world.id)), "errorDeletedFromMissing");
        deleted.delete(&instance.id).unwrap();
        assert!(deleted.list().is_empty());
    }

    fn delete_world(dir: &Path, deleted: &RecentlyDeleted) -> DeletedItem {
        deleted
            .put(Deletion {
                kind: DeletedKind::World,
                path: &dir.join("game/saves/Hilltop"),
                name: "Hill & top",
                from: Some("Alpha"),
                inside: Some(&dir.join("game")),
                places: None,
            })
            .unwrap()
    }

    fn code<T: std::fmt::Debug>(result: Result<T>) -> String {
        crate::error::user_facing(result.unwrap_err()).to_string()
    }

    #[test]
    fn what_is_deleted_can_be_put_back() {
        let (dir, deleted) = base();
        assert!(deleted.list().is_empty());
        assert!(!deleted.folder().exists(), "looking makes no folder");

        let id = delete_world(dir.path(), &deleted).id;
        assert!(!dir.path().join("game/saves/Hilltop").exists());
        for _ in 0..2 {
            let list = deleted.list();
            assert_eq!(list.len(), 1);
            assert_eq!((list[0].name.as_str(), list[0].size), ("Hill & top", 6));
            assert_eq!(list[0].from.as_deref(), Some("Alpha"));
            assert_eq!((list[0].kept_until - list[0].deleted).num_days(), 30);
        }

        let restored = deleted.restore(&id).unwrap();
        assert_eq!(restored.path, dir.path().join("game/saves/Hilltop"));
        assert!(restored.path.join("region/r.0.0.mca").is_file());
        assert!(deleted.list().is_empty());
        assert_eq!(code(deleted.restore(&id)), "errorDeletedMissing");
        assert_eq!(code(deleted.delete("../game")), "errorDeletedMissing");
    }

    #[test]
    fn a_name_that_is_taken_again_gets_a_number() {
        let (dir, deleted) = base();
        let id = delete_world(dir.path(), &deleted).id;
        let new = dir.path().join("game/saves/Hilltop");
        std::fs::create_dir(&new).unwrap();
        std::fs::write(new.join("level.dat"), "new").unwrap();
        let restored = deleted.restore(&id).unwrap();
        assert_eq!(restored.path, dir.path().join("game/saves/Hilltop (2)"));
        assert_eq!(std::fs::read(new.join("level.dat")).unwrap(), b"new");
    }

    #[test]
    fn nothing_is_put_back_into_a_game_that_is_gone() {
        let (dir, deleted) = base();
        let id = delete_world(dir.path(), &deleted).id;
        std::fs::rename(dir.path().join("game"), dir.path().join("away")).unwrap();
        assert_eq!(code(deleted.restore(&id)), "errorDeletedFromMissing");
        assert!(!dir.path().join("game").exists());
        std::fs::rename(dir.path().join("away"), dir.path().join("game")).unwrap();
        deleted.restore(&id).unwrap();
    }

    #[test]
    fn it_moves_with_the_folder_it_belongs_to() {
        let (dir, deleted) = base();
        let id = delete_world(dir.path(), &deleted).id;
        let elsewhere = tempdir().unwrap();
        let moved = elsewhere.path().join("moved");
        std::fs::rename(dir.path(), &moved).unwrap();
        let restored = RecentlyDeleted::of(&moved).restore(&id).unwrap();
        assert_eq!(restored.path, moved.join("game/saves/Hilltop"));
        std::fs::create_dir(dir.path()).unwrap();
    }

    #[test]
    fn things_leave_after_30_days_or_when_the_drive_is_nearly_full() {
        let (dir, deleted) = base();
        let item = delete_world(dir.path(), &deleted);
        let plenty = || Some(u64::MAX);
        let after = |days, hours| item.deleted + TimeDelta::days(days) + TimeDelta::hours(hours);
        deleted.empty(after(29, 23), &plenty).unwrap();
        deleted.empty(after(0, 0), &|| Some(1)).unwrap();
        deleted.empty(after(2, 0), &|| None).unwrap();
        assert_eq!(deleted.list().len(), 1);
        deleted.empty(after(0, 2), &|| Some(1)).unwrap();
        assert!(deleted.list().is_empty());

        let (dir, deleted) = base();
        let item = delete_world(dir.path(), &deleted);
        let after = item.deleted + TimeDelta::days(30);
        deleted.empty(after, &plenty).unwrap();
        let left = std::fs::read_dir(deleted.folder()).unwrap().count();
        assert_eq!(left, 1, "only the lock");
    }

    #[test]
    fn a_nearly_full_drive_keeps_what_still_fits() {
        let (dir, deleted) = base();
        let first = delete_world(dir.path(), &deleted);
        std::fs::create_dir_all(dir.path().join("game/saves/Hilltop")).unwrap();
        let second = delete_world(dir.path(), &deleted);
        let free = || match deleted.list().len() {
            2 => Some(1),
            _ => Some(u64::MAX),
        };
        let later = second.deleted + TimeDelta::hours(2);
        deleted.empty(later, &free).unwrap();
        let left = deleted.list();
        assert_eq!(left.len(), 1);
        assert_ne!(left[0].id, first.id);
    }

    #[test]
    fn what_a_crash_leaves_is_swept_unless_something_is_in_it() {
        let (dir, deleted) = base();
        let id = delete_world(dir.path(), &deleted).id;
        let folder = deleted.folder();
        let other = || Uuid::new_v4().simple().to_string();
        // Before the move, after the move back, and halfway through deleting.
        let (early, late, gone, lost) = (other(), other(), other(), other());
        let record = std::fs::read(folder.join(format!("{id}.json"))).unwrap();
        let half = partial_beside(&folder.join(&early).join("world")).unwrap();
        std::fs::create_dir_all(half.join("region")).unwrap();
        std::fs::write(folder.join(format!("{early}.json")), &record).unwrap();
        std::fs::write(folder.join(format!("{late}.json")), &record).unwrap();
        std::fs::create_dir_all(folder.join(format!("{gone}{GONE}")).join("world")).unwrap();
        // A record that somebody deleted.
        std::fs::create_dir_all(folder.join(&lost).join("world")).unwrap();

        assert_eq!(deleted.list().len(), 1);
        deleted.empty_old().unwrap();
        let mut left: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        let mut expected = vec![LOCK.to_string(), format!("{id}.json"), id, lost];
        expected.sort();
        assert_eq!(left, expected);
    }

    #[test]
    fn a_record_leads_nowhere_else() {
        let (dir, deleted) = base();
        let id = delete_world(dir.path(), &deleted).id;
        let path = deleted.record_path(&id);
        for parts in [r#"["..", "x"]"#, r#"["/etc", "x"]"#, r#"["a/../..", "x"]"#] {
            let record = format!(
                r#"{{"kind": "world", "name": "x", "deleted": "2026-12-31T00:00:00Z", "path": {parts}}}"#
            );
            std::fs::write(&path, record).unwrap();
            assert_eq!(code(deleted.restore(&id)), "errorDeletedMissing", "{parts}");
        }
        assert_eq!(deleted.list().len(), 1);
    }

    #[test]
    fn something_in_use_stays_whole() {
        let (dir, deleted) = base();
        let missing = deleted.put(Deletion {
            kind: DeletedKind::World,
            path: &dir.path().join("game/saves/Gone"),
            name: "Gone",
            from: None,
            inside: None,
            places: None,
        });
        assert!(missing.is_err());
        assert!(deleted.list().is_empty());
        let outside = tempdir().unwrap();
        assert!(deleted.parts(outside.path()).is_err());
    }
}
