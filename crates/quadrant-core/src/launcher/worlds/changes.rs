//! Renaming, copying and deleting a world.

use std::path::{Path, PathBuf};

use super::{LEVEL, SAVES, level::Level, session, session::SessionLock, world_path};
use crate::{
    Result,
    error::ErrorCode,
    fs::{
        folders::{copy_folder, free_path, numbered, partial_beside, remove_any, remove_partial},
        is_portable_file_name, is_refused_in_names,
        tree::Tree,
    },
    recently_deleted::{DeletedFrom, DeletedItem, DeletedKind},
};

const MAX_NAME: usize = 100;

/// Changes what the world is called. Its folder stays, because servers, mods and
/// Quadrant's own quick play find it by that.
pub fn rename(game_folder: &Path, folder: &str, name: &str) -> Result<()> {
    let name = checked_name(name)?;
    let world = world_path(game_folder, folder)?;
    let _session = SessionLock::take(&world)?;
    let mut level = Level::open(&world)?;
    level.rename(name);
    // It wasn't played now.
    let saved = world.join(LEVEL).metadata()?.modified()?;
    level.save(&world)?;
    let file = std::fs::File::options()
        .write(true)
        .open(world.join(LEVEL))?;
    if let Err(error) = file.set_modified(saved) {
        log::warn!("Can't keep the time of the world {folder:?}: {error}");
    }
    Ok(())
}

fn checked_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.contains(char::is_control) {
        return Err(ErrorCode::InvalidWorldName.into());
    }
    Ok(name)
}

/// Copies a world into `to_game`, which can be the game it is in, and returns
/// the copy's folder. Without a `name` it is called the same. This can take a
/// while, and nothing is there until all of it is.
pub fn copy(
    game_folder: &Path,
    folder: &str,
    to_game: &Path,
    name: Option<&str>,
) -> Result<String> {
    copy_with(game_folder, folder, to_game, name, copy_folder)
}

/// Like [`copy`], but the copy has what links in the world lead to. So whatever
/// happens to it, nothing else changes.
pub fn copy_without_links(game_folder: &Path, folder: &str, to_game: &Path) -> Result<String> {
    copy_with(game_folder, folder, to_game, None, |from, to, skip| {
        Tree::followed(from, skip).copy(to, &mut |_| Ok(()))
    })
}

/// How many bytes [`copy_without_links`] copies.
pub fn size_without_links(game_folder: &Path, folder: &str) -> Result<u64> {
    let world = world_path(game_folder, folder)?;
    Tree::followed(&world, &|_| false).size(&mut |_| Ok(()))
}

fn copy_with<E: Into<anyhow::Error>>(
    game_folder: &Path,
    folder: &str,
    to_game: &Path,
    name: Option<&str>,
    copy_files: impl FnOnce(&Path, &Path, &dyn Fn(&Path) -> bool) -> std::result::Result<(), E>,
) -> Result<String> {
    let name = name.map(checked_name).transpose()?;
    let world = world_path(game_folder, folder)?;
    let _session = SessionLock::take(&world)?;
    let mut level = Level::open(&world)?;
    let incoming = Incoming::into_saves(&saves_of(to_game)?)?;
    copy_files(&world, &incoming.partial, &|path| {
        path == Path::new(session::FILE) || path == Path::new(LEVEL)
    })
    .map_err(Into::into)?;
    if let Some(name) = name {
        level.rename(name);
    }
    level.save(&incoming.partial)?;
    incoming.finish(name.unwrap_or(folder))
}

/// Moves a world to what was recently deleted.
pub fn delete(game_folder: &Path, folder: &str, from: &DeletedFrom) -> Result<DeletedItem> {
    delete_any(&world_path(game_folder, folder)?, folder, from)
}

/// [`delete`] for what is at `path`, whether or not that is still a world.
pub(super) fn delete_any(path: &Path, folder: &str, from: &DeletedFrom) -> Result<DeletedItem> {
    let is_folder = path.is_dir();
    let session = is_folder.then(|| SessionLock::take(path)).transpose()?;
    let name = Level::open(path).ok().and_then(|level| level.name());
    // Windows doesn't move a folder with an open file in it.
    drop(session);
    from.put(DeletedKind::World, path, name.as_deref().unwrap_or(folder))
}

/// The folder that a game's worlds are in, without what was cut short there.
pub(super) fn saves_of(game_folder: &Path) -> Result<PathBuf> {
    let saves = game_folder.join(SAVES);
    std::fs::create_dir_all(&saves)?;
    remove_partial(&saves);
    Ok(saves)
}

/// A world that isn't whole yet. Unless it becomes one it is deleted.
pub(super) struct Incoming {
    saves: PathBuf,
    pub partial: PathBuf,
}

impl Incoming {
    pub fn into_saves(saves: &Path) -> Result<Self> {
        Ok(Self {
            saves: saves.to_path_buf(),
            partial: partial_beside(&saves.join("world"))?,
        })
    }

    /// Has the world be called `name`.
    pub fn rename(&self, name: &str) -> Result<()> {
        let mut level = Level::open(&self.partial)?;
        level.rename(checked_name(name)?);
        level.save(&self.partial)
    }

    /// Makes it the world in the folder `name`, where nothing is.
    pub fn finish_as(self, name: &str) -> Result<()> {
        Ok(std::fs::rename(&self.partial, self.saves.join(name))?)
    }

    /// Makes it a world, in a folder called `name` as far as every system allows,
    /// and returns the folder.
    pub fn finish(self, name: &str) -> Result<String> {
        let name = folder_name(name);
        let path = free_path(&self.saves, &name, numbered);
        std::fs::rename(&self.partial, &path)?;
        let folder = path.file_name().unwrap_or_default();
        Ok(folder.to_string_lossy().into_owned())
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        if self.partial.symlink_metadata().is_ok()
            && let Err(error) = remove_any(&self.partial)
        {
            log::warn!("Couldn't delete {}: {error}", self.partial.display());
        }
    }
}

/// What Minecraft would name the folder of a world called `name`.
fn folder_name(name: &str) -> String {
    let name = name.replace(|c| is_refused_in_names(c) || c == '.', "_");
    let name = name.trim();
    if is_portable_file_name(name) {
        name.to_string()
    } else {
        "World".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        list,
        tests::{make_world, write_level},
    };
    use super::*;
    use crate::launcher::nbt::{Compound, Tag};
    use crate::{error::user_facing, recently_deleted::RecentlyDeleted};
    use tempfile::tempdir;

    fn code<T: std::fmt::Debug>(result: Result<T>) -> String {
        user_facing(result.unwrap_err()).to_string()
    }

    #[test]
    fn a_new_name_changes_nothing_else() {
        let game = tempdir().unwrap();
        let world = make_world(game.path(), "Hill", "Hill", "1.21.1");
        let before = Level::open(&world).unwrap();
        let saved = || world.join(LEVEL).metadata().unwrap().modified().unwrap();
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(900);
        let level = std::fs::File::options().write(true).open(world.join(LEVEL));
        level.unwrap().set_modified(long_ago).unwrap();
        let was_saved = saved();
        rename(game.path(), "Hill", " Мій світ 🌍 ").unwrap();
        assert_eq!(saved(), was_saved, "it wasn't played now");
        let mut after = Level::open(&world).unwrap();
        assert_eq!(after.name().as_deref(), Some("Мій світ 🌍"));
        assert_eq!(list(game.path())[0].folder, "Hill");
        after.rename("Hill");
        after.save(&world).unwrap();
        let mut unchanged = before;
        unchanged.rename("Hill");
        let raw = std::fs::read(world.join(LEVEL)).unwrap();
        unchanged.save(&world).unwrap();
        assert_eq!(std::fs::read(world.join(LEVEL)).unwrap(), raw);

        for name in ["", " ", "a\nb", &"a".repeat(101)] {
            let renamed = rename(game.path(), "Hill", name);
            assert_eq!(code(renamed), "errorInvalidWorldName");
        }
        assert_eq!(code(rename(game.path(), "no", "a")), "errorWorldMissing");
        std::fs::write(world.join(LEVEL), "damaged").unwrap();
        let renamed = rename(game.path(), "Hill", "a");
        assert_eq!(code(renamed), "errorWorldUnreadable");
        assert_eq!(std::fs::read(world.join(LEVEL)).unwrap(), b"damaged");
    }

    #[test]
    fn a_copy_has_everything_and_a_name_of_its_own() {
        let (game, other) = (tempdir().unwrap(), tempdir().unwrap());
        make_world(game.path(), "Hill", "Hill", "1.21.1");
        // What a copy that was cut short has left.
        let left = game.path().join(SAVES).join(".quadrant-1.part");
        std::fs::create_dir_all(&left).unwrap();

        let copied = copy(game.path(), "Hill", game.path(), Some("a/b: 2")).unwrap();
        assert_eq!(copied, "a_b_ 2");
        assert!(!left.exists());
        let copied = game.path().join(SAVES).join(copied);
        assert!(copied.join("region/r.0.0.mca").is_file());
        assert!(!copied.join(session::FILE).exists());
        assert_eq!(
            Level::open(&copied).unwrap().name().as_deref(),
            Some("a/b: 2")
        );

        for expected in ["Hill", "Hill (2)"] {
            let copied = copy(game.path(), "Hill", other.path(), None).unwrap();
            assert_eq!(copied, expected);
        }
        let entries = std::fs::read_dir(other.path().join(SAVES)).unwrap();
        assert_eq!(entries.count(), 2);
        assert_eq!(folder_name("CON"), "World");
        assert_eq!(folder_name(" .. "), "__");
    }

    #[test]
    fn a_deleted_world_can_come_back() {
        let game = tempdir().unwrap();
        make_world(game.path(), "Hill", "Hill & top", "1.21.1");
        let from = DeletedFrom::minecraft(game.path());
        let deleted = delete(game.path(), "Hill", &from).unwrap();
        assert_eq!(deleted.name, "Hill & top");
        assert!(list(game.path()).is_empty());
        RecentlyDeleted::of(game.path())
            .restore(&deleted.id)
            .unwrap();
        assert_eq!(list(game.path()).len(), 1);

        // A damaged one can go too.
        let damaged = game.path().join(SAVES).join("Damaged");
        std::fs::create_dir_all(&damaged).unwrap();
        std::fs::write(damaged.join(LEVEL), "").unwrap();
        let deleted = delete(game.path(), "Damaged", &from).unwrap();
        assert_eq!(deleted.name, "Damaged");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn nothing_changes_while_a_game_has_the_world() {
        let game = tempdir().unwrap();
        let world = make_world(game.path(), "Hill", "Hill", "1.21.1");
        let Some(holder) = session::tests::Holder::of(&world) else {
            return;
        };
        let from = DeletedFrom::minecraft(game.path());
        assert_eq!(code(rename(game.path(), "Hill", "a")), "errorWorldInUse");
        let copied = copy(game.path(), "Hill", game.path(), None);
        assert_eq!(code(copied), "errorWorldInUse");
        assert_eq!(code(delete(game.path(), "Hill", &from)), "errorWorldInUse");
        drop(holder);
        assert_eq!(list(game.path()).len(), 1);
        rename(game.path(), "Hill", "a").unwrap();
    }

    #[test]
    fn a_world_without_a_name_is_called_by_its_folder() {
        let game = tempdir().unwrap();
        let world = make_world(game.path(), "Hill", "Hill", "1.21.1");
        let mut data = Compound::default();
        data.set("LevelName", Tag::string(" "));
        write_level(&world, data);
        assert_eq!(list(game.path())[0].name, "Hill");
    }
}
