//! Worlds as zip archives, and worlds from elsewhere.
//!
//! What is brought in can come from anybody. It may not need more room than the
//! drive has, and [`crate::archive`] looks after the rest.

use std::{
    collections::BTreeSet,
    fs::File,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, anyhow};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::{
    LEVEL, SAVES,
    changes::{Incoming, saves_of},
    level::Level,
    session,
    session::SessionLock,
    world_path,
};
use crate::{
    Result,
    archive::Archive,
    error::ErrorCode,
    fs::folders::{
        copy_folder, free_path, free_space, numbered, partial_beside, remove_partial, size_of,
    },
    give_up::GiveUp,
};

/// Where Minecraft keeps its own backups.
pub(super) const BACKUPS: &str = "backups";
/// What the name of a backup begins with, as Minecraft has it.
pub(super) const TIME: &str = "%Y-%m-%d_%H-%M-%S";
/// What has to stay free on the drive.
pub(super) const SPARE: u64 = 512 * 1024 * 1024;

/// Packs a world into a zip among the game's backups, the way Minecraft does,
/// and returns its path. This can take a while.
pub fn back_up(game_folder: &Path, folder: &str) -> Result<PathBuf> {
    let packing = Packing {
        comment: "",
        level: None,
        on_bytes: &|_| {},
        give_up: &GiveUp::default(),
    };
    back_up_into(&game_folder.join(BACKUPS), game_folder, folder, &packing)
}

/// How a world is packed.
pub(super) struct Packing<'a> {
    /// What the archive says of itself.
    pub comment: &'a str,
    /// How hard it is compressed, where that isn't left to the archive.
    pub level: Option<i64>,
    /// Hears how many bytes more of the world are in the archive.
    pub on_bytes: &'a dyn Fn(u64),
    pub give_up: &'a GiveUp,
}

/// [`back_up`] into the folder `backups`, where nobody else may be at work.
pub(super) fn back_up_into(
    backups: &Path,
    game_folder: &Path,
    folder: &str,
    packing: &Packing<'_>,
) -> Result<PathBuf> {
    let world = world_path(game_folder, folder)?;
    let _session = SessionLock::take(&world)?;
    let _writing = packing.give_up.writing()?;
    std::fs::create_dir_all(backups)?;
    remove_partial(backups);
    let time = chrono::Local::now().format(TIME);
    let path = free_path(backups, &format!("{time}_{folder}.zip"), numbered);
    let partial = partial_beside(&path)?;
    let packed = pack(&world, folder, &partial, packing)
        .and_then(|()| Ok(std::fs::rename(&partial, &path)?));
    if let Err(error) = packed {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    Ok(path)
}

/// Fails as a full drive does if `folder` has no room for `size` bytes and
/// `spare` more.
pub(super) fn require_room(folder: &Path, size: u64, spare: u64) -> Result<()> {
    let free = free_space(folder).unwrap_or(u64::MAX);
    if size.saturating_add(spare) > free {
        return Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into());
    }
    Ok(())
}

fn pack(world: &Path, folder: &str, to: &Path, packing: &Packing<'_>) -> Result<()> {
    let mut zip = ZipWriter::new(File::create(to)?);
    zip.set_comment(packing.comment)?;
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(packing.level)
        .large_file(true);
    let mut buffer = vec![0; 64 * 1024];
    let mut folders = vec![(world.to_path_buf(), folder.to_string())];
    while let Some((path, name)) = folders.pop() {
        for entry in std::fs::read_dir(&path)? {
            let entry = entry?;
            let file_name = entry.file_name();
            // A backup without a file isn't one.
            let file_name = file_name
                .to_str()
                .ok_or_else(|| anyhow!("{} has no name for a zip", entry.path().display()))?;
            let name = format!("{name}/{file_name}");
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push((entry.path(), name));
            } else if kind.is_file() && file_name != session::FILE {
                zip.start_file(name, options)?;
                let mut file = File::open(entry.path())?;
                loop {
                    packing.give_up.check()?;
                    let read = file.read(&mut buffer)?;
                    if read == 0 {
                        break;
                    }
                    zip.write_all(&buffer[..read])?;
                    (packing.on_bytes)(read as u64);
                }
            } else if kind.is_symlink() {
                log::warn!("The backup of {folder:?} goes without the link {name:?}");
            }
        }
    }
    let mut file = zip.finish()?;
    file.flush()?;
    file.sync_all()?;
    Ok(())
}

/// Brings the world, or all worlds, of a zip archive or a folder into a game, and
/// returns their folders. It finds one at the top, in a folder, or in a `saves`
/// folder. Either all of them are there afterwards or none. This can take a
/// while.
pub fn import(game_folder: &Path, from: &Path) -> Result<Vec<String>> {
    let mut source = if from.is_dir() {
        Source::Folder(from.to_path_buf())
    } else {
        Source::Zip(Archive::open(from).context(ErrorCode::NoWorldFound)?)
    };
    let roots = source.worlds()?;
    if roots.is_empty() {
        return Err(ErrorCode::NoWorldFound.into());
    }
    let saves = saves_of(game_folder)?;
    let worlds = roots
        .iter()
        .map(|root| {
            let incoming = source.take(root, &saves)?;
            // One at the top is called as what it came in.
            let name = root.last().map_or_else(
                || from.file_stem().unwrap_or_default().to_string_lossy(),
                |name| name.into(),
            );
            Ok((incoming, name.into_owned()))
        })
        .collect::<Result<Vec<_>>>()?;
    worlds
        .into_iter()
        .map(|(incoming, name)| incoming.finish(&name))
        .collect()
}

/// Unpacks the world of a backup to where the worlds are, and returns it with
/// the folder it was in.
pub(super) fn unpack_backup(saves: &Path, backup: &Path) -> Result<(Incoming, String)> {
    let mut source = Source::Zip(Archive::open_backup(backup)?);
    let root = source.worlds()?.into_iter().next();
    let root = root.ok_or(ErrorCode::NoWorldFound)?;
    let folder = root.last().cloned().ok_or(ErrorCode::NoWorldFound)?;
    Ok((source.take(&root, saves)?, folder))
}

enum Source {
    Folder(PathBuf),
    Zip(Archive),
}

/// The folders that lead to a world.
type Root = Vec<String>;

impl Source {
    fn worlds(&self) -> Result<Vec<Root>> {
        let roots = match self {
            Self::Folder(folder) => worlds_in(folder)?,
            Self::Zip(archive) => {
                let entries = archive.entries().iter();
                let root = |path: &str| {
                    let mut parts: Root = path.split('/').map(String::from).collect();
                    (parts.pop()? == LEVEL).then_some(parts)
                };
                entries.filter_map(|entry| root(&entry.path)).collect()
            }
        };
        let is_at = |root: &&Root, depth| match &root[..] {
            [] => depth == 0,
            [_] => depth == 1,
            [.., saves, _] => depth == 2 && saves == SAVES,
        };
        // A world can have others in it, such as the template of a map.
        for depth in 0..3 {
            let found: Vec<_> = roots
                .iter()
                .filter(|it| is_at(it, depth))
                .cloned()
                .collect();
            if !found.is_empty() {
                return Ok(found);
            }
        }
        Ok(Vec::new())
    }

    fn take(&mut self, root: &Root, saves: &Path) -> Result<Incoming> {
        let incoming = Incoming::into_saves(saves)?;
        self.unpack(root, &incoming.partial)?;
        Level::open(&incoming.partial)?;
        Ok(incoming)
    }

    /// Writes the world at `root` to `to`, which isn't there yet.
    fn unpack(&mut self, root: &Root, to: &Path) -> Result<()> {
        let room = |size| require_room(to.parent().unwrap_or(to), size, SPARE);
        match self {
            Self::Folder(folder) => {
                let world = root.iter().fold(folder.clone(), |path, it| path.join(it));
                let _session = SessionLock::take_to_read(&world)?;
                room(size_of(&world))?;
                copy_folder(&world, to, &|path| {
                    path == Path::new(session::FILE) || world.join(path).is_symlink()
                })?;
            }
            Self::Zip(archive) => {
                let root: String = root.iter().map(|folder| format!("{folder}/")).collect();
                let place = |path: &str| {
                    let inside = path.strip_prefix(&root)?;
                    (inside != session::FILE).then(|| inside.to_string())
                };
                let entries = archive.entries().iter();
                let files = entries.filter(|entry| place(&entry.path).is_some());
                room(files.fold(0, |size, file| size.saturating_add(file.size)))?;
                archive.unpack(to, place, &GiveUp::default())?;
            }
        }
        Ok(())
    }
}

fn worlds_in(folder: &Path) -> Result<BTreeSet<Root>> {
    let mut roots = BTreeSet::new();
    if folder.join(LEVEL).is_file() {
        roots.insert(Vec::new());
        return Ok(roots);
    }
    for parent in [None, Some(SAVES)] {
        let path = parent.map_or_else(|| folder.to_path_buf(), |parent| folder.join(parent));
        for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
            if entry.path().join(LEVEL).is_file()
                && let Ok(name) = entry.file_name().into_string()
            {
                let parent = parent.map(String::from);
                roots.insert(parent.into_iter().chain([name]).collect());
            }
        }
    }
    Ok(roots)
}

#[cfg(test)]
mod tests {
    use super::super::{list, tests::make_world};
    use super::*;
    use crate::error::user_facing;
    use tempfile::tempdir;

    fn code<T: std::fmt::Debug>(result: Result<T>) -> String {
        user_facing(result.unwrap_err()).to_string()
    }

    fn zip(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        for (name, contents) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(contents).unwrap();
        }
        zip.finish().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_world_that_may_only_be_read_can_be_brought_in() {
        use std::os::unix::fs::PermissionsExt as _;

        let (from, to) = (tempdir().unwrap(), tempdir().unwrap());
        let world = make_world(from.path(), "Hill", "Hill", "1.21.1");
        let lock = world.join(session::FILE);
        std::fs::write(&lock, "").unwrap();
        std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o444)).unwrap();
        assert_eq!(import(to.path(), &world).unwrap(), ["Hill"]);
    }

    #[test]
    fn a_backup_can_be_brought_in_again() {
        let (game, other) = (tempdir().unwrap(), tempdir().unwrap());
        make_world(game.path(), "Hill", "Hill & top", "1.21.1");
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc", game.path().join("saves/Hill/link")).unwrap();
        let backup = back_up(game.path(), "Hill").unwrap();
        assert!(backup.starts_with(game.path().join(BACKUPS)));
        assert!(backup.to_string_lossy().ends_with("_Hill.zip"));
        let left = std::fs::read_dir(game.path().join(BACKUPS)).unwrap();
        assert_eq!(left.count(), 1);

        for expected in ["Hill", "Hill (2)"] {
            assert_eq!(import(other.path(), &backup).unwrap(), [expected]);
        }
        let imported = &list(other.path())[0];
        assert_eq!(imported.name, "Hill & top");
        let imported = other.path().join(SAVES).join("Hill");
        assert_eq!(
            std::fs::read(imported.join("region/r.0.0.mca")).unwrap(),
            b"chunks"
        );
        assert!(!imported.join(session::FILE).exists());
        assert!(!imported.join("link").exists());
        assert_eq!(code(back_up(game.path(), "no")), "errorWorldMissing");
    }

    #[test]
    fn worlds_are_found_wherever_people_put_them() {
        let (game, dir) = (tempdir().unwrap(), tempdir().unwrap());
        let world = make_world(dir.path(), "Hill", "Hill", "1.21.1");
        let level = std::fs::read(world.join(LEVEL)).unwrap();
        let archive = dir.path().join("My map.zip");
        let lands = |files: &[(&str, &[u8])]| {
            zip(&archive, files);
            import(game.path(), &archive).unwrap()
        };
        let template = "datapacks/x/level.dat";
        assert_eq!(lands(&[("level.dat", &level), (template, b"")]), ["My map"]);
        assert_eq!(
            lands(&[("a\\level.dat", &level), ("read me.txt", b"")]),
            ["a"]
        );
        assert_eq!(
            lands(&[("saves/b/level.dat", &level), ("saves/c/level.dat", &level)]),
            ["b", "c"]
        );
        assert_eq!(lands(&[(".minecraft/saves/d/level.dat", &level)]), ["d"]);

        assert_eq!(import(game.path(), &world).unwrap(), ["Hill"]);
        assert_eq!(import(game.path(), dir.path()).unwrap(), ["Hill (2)"]);
        zip(&archive, &[("a/b/level.dat", &level), ("x.txt", b"")]);
        assert_eq!(code(import(game.path(), &archive)), "errorNoWorldFound");
        assert_eq!(
            code(import(game.path(), &world.join(LEVEL))),
            "errorNoWorldFound"
        );
    }

    #[test]
    fn a_hostile_archive_writes_nothing() {
        let (game, dir) = (tempdir().unwrap(), tempdir().unwrap());
        let world = make_world(dir.path(), "Hill", "Hill", "1.21.1");
        let level = std::fs::read(world.join(LEVEL)).unwrap();
        let archive = dir.path().join("a.zip");
        for name in ["a/../../out.txt", "a/..\\out.txt", "a/C:\\out.txt"] {
            zip(&archive, &[("a/level.dat", &level), (name, b"x")]);
            let imported = import(game.path(), &archive);
            assert_eq!(code(imported), "errorUnsafeArchive", "{name}");
            let saves = std::fs::read_dir(game.path().join(SAVES));
            assert_eq!(saves.into_iter().flatten().count(), 0, "{name}");
            assert!(!game.path().join("out.txt").exists());
            assert!(!dir.path().join("out.txt").exists());
        }
        // One bad world keeps the good one beside it out too.
        let both: [(&str, &[u8]); 2] = [("a/level.dat", &level), ("b/level.dat", b"no level")];
        zip(&archive, &both);
        assert_eq!(code(import(game.path(), &archive)), "errorWorldUnreadable");
        let saves = || std::fs::read_dir(game.path().join(SAVES)).unwrap();
        assert_eq!(saves().count(), 0);

        // What isn't the world's, or no name on every system, stays away.
        let files =
            ["/out.txt", "..\\out.txt", "a/nul", "a/level.dat:x"].map(|name| (name, &b"x"[..]));
        zip(
            &archive,
            &[&[("a/level.dat", &level[..])][..], &files].concat(),
        );
        assert_eq!(import(game.path(), &archive).unwrap(), ["a"]);
        let inside = game.path().join(SAVES).join("a");
        assert_eq!(std::fs::read_dir(inside).unwrap().count(), 1);
        assert_eq!(saves().count(), 1);
    }
}
