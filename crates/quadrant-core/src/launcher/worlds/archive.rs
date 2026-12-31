//! Worlds as zip archives, and worlds from elsewhere.
//!
//! What is brought in can come from anybody. Names in an archive only ever lead
//! into the new world's own folder, links are left out, and it may not have more
//! than it says or than the drive has room for.

use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufReader, Read, Write as _},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, anyhow};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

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
    error::ErrorCode,
    fs::{
        folders::{
            copy_folder, free_path, free_space, numbered, partial_beside, remove_partial, size_of,
        },
        is_portable_file_name,
    },
};

/// Where Minecraft keeps its own backups.
const BACKUPS: &str = "backups";
/// More than any world has that somebody played in.
const MAX_FILES: usize = 1_000_000;
/// What has to stay free on the drive.
const SPARE: u64 = 512 * 1024 * 1024;

/// Packs a world into a zip among the game's backups, the way Minecraft does,
/// and returns its path. This can take a while.
pub fn back_up(game_folder: &Path, folder: &str) -> Result<PathBuf> {
    let world = world_path(game_folder, folder)?;
    let _session = SessionLock::take(&world)?;
    let backups = game_folder.join(BACKUPS);
    std::fs::create_dir_all(&backups)?;
    remove_partial(&backups);
    let time = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S");
    let path = free_path(&backups, &format!("{time}_{folder}.zip"), numbered);
    let partial = partial_beside(&path)?;
    let packed =
        pack(&world, folder, &partial).and_then(|()| Ok(std::fs::rename(&partial, &path)?));
    if let Err(error) = packed {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    Ok(path)
}

fn pack(world: &Path, folder: &str, to: &Path) -> Result<()> {
    let mut zip = ZipWriter::new(File::create(to)?);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(true);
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
                std::io::copy(&mut File::open(entry.path())?, &mut zip)?;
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
        let file = BufReader::new(File::open(from)?);
        Source::Zip(ZipArchive::new(file).context(ErrorCode::NoWorldFound)?)
    };
    let roots = source.worlds()?;
    if roots.is_empty() {
        return Err(ErrorCode::NoWorldFound.into());
    }
    let saves = saves_of(game_folder)?;
    let worlds = roots
        .iter()
        .map(|root| {
            let incoming = Incoming::into_saves(&saves)?;
            source.unpack(root, &incoming.partial)?;
            Level::open(&incoming.partial)?;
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

enum Source {
    Folder(PathBuf),
    Zip(ZipArchive<BufReader<File>>),
}

/// The folders that lead to a world.
type Root = Vec<String>;

impl Source {
    fn worlds(&mut self) -> Result<Vec<Root>> {
        let roots = match self {
            Self::Folder(folder) => worlds_in(folder)?,
            Self::Zip(zip) => {
                if zip.len() > MAX_FILES {
                    return Err(ErrorCode::NoWorldFound.into());
                }
                let mut roots = BTreeSet::new();
                for index in 0..zip.len() {
                    let entry = zip.by_index_raw(index)?;
                    let Ok(name) = entry.name() else { continue };
                    let mut parts = parts(&name)?;
                    if parts.pop().as_deref() == Some(LEVEL) {
                        roots.insert(parts);
                    }
                }
                roots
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

    /// Writes the world at `root` to `to`, which isn't there yet.
    fn unpack(&mut self, root: &Root, to: &Path) -> Result<()> {
        let drive = to.parent().unwrap_or(to);
        let room = |size: u64| {
            let free = free_space(drive).unwrap_or(u64::MAX);
            if size.saturating_add(SPARE) > free {
                return Err(std::io::Error::from(std::io::ErrorKind::StorageFull));
            }
            Ok(())
        };
        let zip = match self {
            Self::Folder(folder) => {
                let world = root.iter().fold(folder.clone(), |path, it| path.join(it));
                let _session = SessionLock::take(&world)?;
                room(size_of(&world))?;
                return Ok(copy_folder(&world, to, &|path| {
                    path == Path::new(session::FILE) || world.join(path).is_symlink()
                })?);
            }
            Self::Zip(zip) => zip,
        };
        let mut files = Vec::new();
        let mut size = 0_u64;
        for index in 0..zip.len() {
            let entry = zip.by_index_raw(index)?;
            let Ok(name) = entry.name() else { continue };
            let parts = parts(&name)?;
            let Some(inside) = parts.strip_prefix(&root[..]) else {
                continue;
            };
            if entry.is_dir() || entry.is_symlink() || inside == [session::FILE] {
                continue;
            }
            if !inside.iter().all(|part| is_portable_file_name(part)) {
                return Err(
                    anyhow!("{name:?} is no name for a file").context(ErrorCode::WorldUnreadable)
                );
            }
            size = size.saturating_add(entry.size());
            files.push((index, inside.iter().collect::<PathBuf>(), entry.size()));
        }
        room(size)?;
        for (index, path, size) in files {
            let path = to.join(path);
            std::fs::create_dir_all(path.parent().unwrap_or(to))?;
            // Two entries of one name, or of two that a system takes for one.
            let mut file = File::create_new(&path).context(ErrorCode::WorldUnreadable)?;
            let entry = zip.by_index(index).context(ErrorCode::WorldUnreadable)?;
            let written = std::io::copy(&mut entry.take(size + 1), &mut file)?;
            if written != size {
                return Err(anyhow!("{} has another size than it says", path.display())
                    .context(ErrorCode::WorldUnreadable));
            }
        }
        Ok(())
    }
}

/// The names that a path in an archive is made of. It may have been packed on
/// Windows.
fn parts(name: &str) -> Result<Vec<String>> {
    let parts = name.split(['/', '\\']).filter(|part| !part.is_empty());
    let parts: Vec<_> = parts
        .filter(|part| *part != ".")
        .map(String::from)
        .collect();
    if name.starts_with(['/', '\\']) || parts.iter().any(|part| part == "..") {
        return Err(
            anyhow!("{name:?} leads out of the archive").context(ErrorCode::WorldUnreadable)
        );
    }
    Ok(parts)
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
        for name in [
            "a/../../out.txt",
            "/out.txt",
            "..\\out.txt",
            "a/C:\\out.txt",
            "a/nul",
            "a/level.dat:x",
        ] {
            zip(&archive, &[("a/level.dat", &level), (name, b"x")]);
            let imported = import(game.path(), &archive);
            assert_eq!(code(imported), "errorWorldUnreadable", "{name}");
            let saves = std::fs::read_dir(game.path().join(SAVES));
            assert_eq!(saves.into_iter().flatten().count(), 0, "{name}");
            assert!(!game.path().join("out.txt").exists());
            assert!(!dir.path().join("out.txt").exists());
        }
        // One bad world keeps the good one beside it out too.
        let both: [(&str, &[u8]); 2] = [("a/level.dat", &level), ("b/level.dat", b"no level")];
        zip(&archive, &both);
        assert_eq!(code(import(game.path(), &archive)), "errorWorldUnreadable");
        let saves = std::fs::read_dir(game.path().join(SAVES)).unwrap();
        assert_eq!(saves.count(), 0);
    }
}
