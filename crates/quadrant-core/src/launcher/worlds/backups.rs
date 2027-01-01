//! The backups of a game's worlds: the user's own and Minecraft's, which are
//! next to each other in `backups`, and in a folder in there the automatic ones,
//! which Quadrant makes before a game starts that is no longer what a world was
//! played with.
//!
//! Only an automatic one is ever deleted without being asked for, and it is known
//! by what the archive says of itself besides its place. One that is moved out of
//! its folder stays for good.

use std::{
    collections::HashSet,
    fs::Metadata,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Local, NaiveDateTime, Utc};
use serde::Serialize;

use super::{
    LEVEL,
    archive::{BACKUPS, Packing, SPARE, TIME, back_up_into, require_room, unpack_backup},
    changes::{self, saves_of},
    level::Level,
    world_path,
};
use crate::{
    Result,
    archive::Archive,
    error::ErrorCode,
    fs::{
        folders::{is_partial, size_of},
        is_single_path_component,
    },
    give_up::GiveUp,
    recently_deleted::{DeletedFrom, DeletedItem, empty::NEARLY_FULL},
};

const AUTOMATIC: &str = "automatic";
const COMMENT: &str = "An automatic backup by Quadrant";
/// What an automatic backup leaves free. With less than [`NEARLY_FULL`], what
/// the user deleted would go for good early, for a backup nobody asked for.
const LEFT_FREE: u64 = NEARLY_FULL + SPARE;
/// How many automatic backups a world has.
pub const KEPT: usize = 3;

/// A backup of a world.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Backup {
    /// What it is found by: its path among the backups, with a slash.
    pub file: String,
    /// The folder of the world it is of.
    pub world: String,
    /// What that was called.
    pub name: String,
    pub made: DateTime<Utc>,
    /// Whether Quadrant made it by itself, and deletes it once there are
    /// [`KEPT`] newer ones.
    pub is_automatic: bool,
    /// The Minecraft version the world was last saved with.
    pub version: Option<String>,
    /// Of the archive, in bytes.
    pub size: u64,
}

/// Where the automatic ones are in a game's folder.
pub(crate) fn automatic_folder() -> PathBuf {
    Path::new(BACKUPS).join(AUTOMATIC)
}

/// The backups of the world in `folder`, or of all worlds, those that are gone
/// too. The newest come first. This opens every one of them.
pub fn list(game_folder: &Path, folder: Option<&str>) -> Vec<Backup> {
    let mut found: Vec<_> = files(game_folder)
        .into_iter()
        .filter_map(|file| describe(game_folder, file, folder))
        .map(|(backup, _)| backup)
        .collect();
    found.sort_by(|a, b| (b.made, &b.file).cmp(&(a.made, &a.file)));
    found
}

/// What [`Backup::file`] can be in this game.
fn files(game_folder: &Path) -> Vec<String> {
    let backups = game_folder.join(BACKUPS);
    let of = |folder: PathBuf, before: &'static str| {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        entries.filter_map(move |entry| {
            let name = entry.file_name().into_string().ok()?;
            let is_zip = name.to_ascii_lowercase().ends_with(".zip");
            (is_zip && !is_partial(&name)).then(|| format!("{before}{name}"))
        })
    };
    let automatic = of(backups.join(AUTOMATIC), "automatic/");
    of(backups, "").chain(automatic).collect()
}

/// The backup `file`, if it is one of the world `of`, and its `level.dat`.
fn describe(game_folder: &Path, file: String, of: Option<&str>) -> Option<(Backup, Vec<u8>)> {
    let path = path_of(game_folder, &file).ok()?;
    let mut archive = Archive::open_backup(&path)
        .inspect_err(|error| log::warn!("Can't read the backup {file:?}: {error:#}"))
        .ok()?;
    let world = {
        let entries = archive.entries().iter();
        let mut worlds = entries.filter_map(|entry| {
            let (world, name) = entry.path.split_once('/')?;
            (name == LEVEL).then(|| world.to_string())
        });
        // With several it is no backup of one.
        worlds.next().filter(|_| worlds.next().is_none())?
    };
    if of.is_some_and(|of| of != world) {
        return None;
    }
    let raw = archive.read(&format!("{world}/{LEVEL}")).ok().flatten()?;
    let level = Level::read(&raw).ok()?;
    let about = path.metadata().ok()?;
    let is_automatic = is_automatic(&file, &archive);
    let backup = Backup {
        name: level.name().unwrap_or_else(|| world.clone()),
        version: level.version(),
        made: made(&file, &about),
        size: about.len(),
        is_automatic,
        world,
        file,
    };
    Some((backup, raw))
}

fn is_automatic(file: &str, archive: &Archive) -> bool {
    file.starts_with("automatic/") && archive.comment() == COMMENT.as_bytes()
}

/// When a backup was made: its name has it, or else the file.
fn made(file: &str, about: &Metadata) -> DateTime<Utc> {
    let named = || {
        let name = file.rsplit('/').next()?;
        let time = name.get(.."2026-12-31_10-00-00".len())?;
        let time = NaiveDateTime::parse_from_str(time, TIME).ok()?;
        Some(time.and_local_timezone(Local).earliest()?.into())
    };
    let modified = || Some(about.modified().ok()?.into());
    named().or_else(modified).unwrap_or_default()
}

/// The automatic backups of a world, the newest first. One whose `level.dat`
/// can't be read is no [`Backup`], but it is one of these.
fn automatic_ones(game_folder: &Path, folder: &str) -> Vec<PathBuf> {
    // As the archive reads it.
    let within = format!("{}/", folder.replace('\\', "/"));
    let of_world = |file: String| {
        let path = path_of(game_folder, &file).ok()?;
        let about = path.metadata().ok()?;
        let archive = Archive::open_backup(&path).ok()?;
        let is_of_world = archive.entries().first()?.path.starts_with(&within);
        (is_automatic(&file, &archive) && is_of_world).then(|| (made(&file, &about), path))
    };
    let automatic = files(game_folder)
        .into_iter()
        .filter(|file| file.starts_with("automatic/"));
    let mut found: Vec<_> = automatic.filter_map(of_world).collect();
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().map(|(_, path)| path).collect()
}

fn path_of(game_folder: &Path, file: &str) -> Result<PathBuf> {
    let backups = game_folder.join(BACKUPS);
    let path = match file.split_once('/') {
        Some((AUTOMATIC, name)) if is_single_path_component(name) => {
            backups.join(AUTOMATIC).join(name)
        }
        None if is_single_path_component(file) => backups.join(file),
        _ => return Err(ErrorCode::BackupMissing.into()),
    };
    if !path.is_file() {
        return Err(ErrorCode::BackupMissing.into());
    }
    Ok(path)
}

/// Those of `worlds` that no backup has just as they are, because somebody has
/// played them since. This opens every backup once.
pub fn not_backed_up(game_folder: &Path, mut worlds: Vec<String>) -> Vec<String> {
    if worlds.is_empty() {
        return worlds;
    }
    let all = files(game_folder).into_iter();
    let has: HashSet<_> = all
        .filter_map(|file| describe(game_folder, file, None))
        .map(|(backup, level)| (backup.world, level))
        .collect();
    worlds.retain(|folder| {
        let level =
            world_path(game_folder, folder).and_then(|it| Ok(std::fs::read(it.join(LEVEL))?));
        level.map_or(true, |level| !has.contains(&(folder.clone(), level)))
    });
    worlds
}

/// How many bytes an automatic backup of the world reads.
pub fn size(game_folder: &Path, folder: &str) -> Result<u64> {
    Ok(size_of(&world_path(game_folder, folder)?))
}

/// Makes an automatic backup of a world, and deletes the oldest of them beyond
/// [`KEPT`]. `on_bytes` hears how many bytes more are done. Fails as a full drive
/// does, before anything is written, if there isn't enough room.
pub fn back_up_automatically(
    game_folder: &Path,
    folder: &str,
    on_bytes: &dyn Fn(u64),
    give_up: &GiveUp,
) -> Result<PathBuf> {
    require_room(game_folder, size(game_folder, folder)?, LEFT_FREE)?;
    let packing = Packing {
        comment: COMMENT,
        // Somebody waits for the game, and chunks are compressed already.
        level: Some(1),
        on_bytes,
        give_up,
    };
    let automatic = game_folder.join(automatic_folder());
    let made = back_up_into(&automatic, game_folder, folder, &packing)?;
    // Whatever the clock says, the new one stays.
    let older = automatic_ones(game_folder, folder).into_iter();
    let older = older.filter(|path| *path != made);
    for path in older.skip(KEPT - 1) {
        match std::fs::remove_file(&path) {
            Ok(()) => log::info!("Deleted the automatic backup {}", path.display()),
            Err(error) => log::warn!("Couldn't delete {}: {error}", path.display()),
        }
    }
    Ok(made)
}

/// Brings the world of a backup in beside the others, called `name` or what it
/// was, and returns its folder. This can take a while.
pub fn restore_as_new(game_folder: &Path, backup: &str, name: Option<&str>) -> Result<String> {
    let backup = path_of(game_folder, backup)?;
    let (incoming, folder) = unpack_backup(&saves_of(game_folder)?, &backup)?;
    if let Some(name) = name {
        incoming.rename(name)?;
    }
    incoming.finish(name.unwrap_or(&folder))
}

/// A world that is as it was in a backup.
#[derive(Serialize, Debug)]
pub struct PutBack {
    pub folder: String,
    /// The world that was there until now.
    pub replaced: Option<DeletedItem>,
}

/// Puts the world of a backup where it was. The one that is there now moves to
/// what was recently deleted, once the other is whole. This can take a while.
pub fn restore_in_place(game_folder: &Path, backup: &str, from: &DeletedFrom) -> Result<PutBack> {
    let backup = path_of(game_folder, backup)?;
    let saves = saves_of(game_folder)?;
    let (incoming, folder) = unpack_backup(&saves, &backup)?;
    if !is_single_path_component(&folder) {
        return Err(ErrorCode::UnsafeArchive.into());
    }
    let there = saves.join(&folder);
    let replaced = match there.symlink_metadata() {
        // It can have lost what makes it a world, which a backup is for.
        Ok(_) => Some(changes::delete_any(&there, &folder, from)?),
        Err(_) => None,
    };
    if let Err(error) = incoming.finish_as(&folder) {
        if let Some(Err(error)) = replaced.as_ref().map(|item| from.put_back(item)) {
            log::warn!("{folder:?} stays among what was recently deleted: {error:#}");
        }
        return Err(error);
    }
    Ok(PutBack { folder, replaced })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use tempfile::tempdir;

    use super::{
        super::{
            SAVES,
            archive::back_up,
            list as worlds,
            tests::{make_world, write_level},
        },
        *,
    };
    use crate::{
        error::user_facing,
        launcher::nbt::{Compound, Tag},
        recently_deleted::RecentlyDeleted,
    };

    fn automatic(game: &Path, folder: &str) -> Result<PathBuf> {
        back_up_automatically(game, folder, &|_| {}, &GiveUp::default())
    }

    fn is_backed_up(game: &Path, folder: &str) -> bool {
        not_backed_up(game, vec![folder.to_string()]).is_empty()
    }

    /// Has an automatic backup of `folder` be from that day.
    fn of_day(game: &Path, folder: &str, day: u32) -> String {
        let made = automatic(game, folder).unwrap();
        let name = format!("2026-11-{day:02}_10-00-00_{folder}.zip");
        std::fs::rename(&made, made.with_file_name(&name)).unwrap();
        format!("automatic/{name}")
    }

    fn files(backups: Vec<Backup>) -> Vec<String> {
        backups.into_iter().map(|backup| backup.file).collect()
    }

    #[test]
    fn only_the_oldest_automatic_ones_of_a_world_go() {
        let game = tempdir().unwrap();
        let game = game.path();
        make_world(game, "Hill", "Hill", "1.21.1");
        make_world(game, "Lake", "Lake", "1.21.1");
        let own = back_up(game, "Hill").unwrap();
        let own = own.file_name().unwrap().to_str().unwrap().to_string();
        let folder = game.join("backups/automatic");
        let of_lake = of_day(game, "Lake", 1);
        // What the user puts there isn't Quadrant's.
        let mine = "2026-10-01_10-00-00_Hill.zip";
        std::fs::copy(game.join("backups").join(&own), folder.join(mine)).unwrap();
        std::fs::write(folder.join("odd.zip"), "no zip").unwrap();
        let days = [2, 3, 4].map(|day| of_day(game, "Hill", day));
        // And what is moved out of the folder is the user's.
        let kept = of_day(game, "Hill", 5);
        let kept = kept.strip_prefix("automatic/").unwrap();
        std::fs::rename(folder.join(kept), game.join("backups").join(kept)).unwrap();

        let new = automatic(game, "Hill").unwrap();
        let new = format!("automatic/{}", new.file_name().unwrap().to_str().unwrap());
        let of_hill = files(list(game, Some("Hill")));
        for file in [&new, &days[1], &days[2], &own, &kept.to_string()] {
            assert!(of_hill.contains(file), "{file} of {of_hill:?}");
        }
        assert!(of_hill.contains(&format!("automatic/{mine}")));
        assert_eq!(of_hill.len(), 6);
        assert_eq!(files(list(game, Some("Lake"))), [of_lake]);
        assert!(folder.join("odd.zip").is_file());

        let all = list(game, None);
        assert!(all.is_sorted_by(|a, b| a.made >= b.made));
        let automatic = all.iter().filter(|it| it.is_automatic);
        assert_eq!(automatic.count(), 4);
        assert_eq!(all[0].version.as_deref(), Some("1.21.1"));
    }

    /// Has the automatic backup `file` be of a world with `level` and more files
    /// than anybody else's archive may have.
    fn make_huge(game: &Path, file: &str, level: &[u8]) {
        let path = game.join(BACKUPS).join(file);
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        zip.set_comment(COMMENT).unwrap();
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("Hill/level.dat", options).unwrap();
        std::io::Write::write_all(&mut zip, level).unwrap();
        for folder in 0..200_000 {
            zip.add_directory(format!("Hill/{folder}"), options)
                .unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn a_huge_world_has_backups_like_any_other() {
        let game = tempdir().unwrap();
        let world = make_world(game.path(), "Hill", "Hill", "1.21.1");
        let level = std::fs::read(world.join(LEVEL)).unwrap();
        let huge = of_day(game.path(), "Hill", 1);
        make_huge(game.path(), &huge, &level);
        assert!(Archive::open(&game.path().join(BACKUPS).join(&huge)).is_err());
        assert!(is_backed_up(game.path(), "Hill"));
        assert_eq!(files(list(game.path(), None)), [&*huge]);
        let restored = restore_as_new(game.path(), &huge, None).unwrap();
        assert_eq!(restored, "Hill (2)");

        for day in 2..4 {
            of_day(game.path(), "Hill", day);
        }
        automatic(game.path(), "Hill").unwrap();
        assert!(!files(list(game.path(), None)).contains(&huge));
    }

    #[test]
    fn an_automatic_backup_that_cant_be_read_goes_too() {
        let game = tempdir().unwrap();
        let world = make_world(game.path(), "Hill", "Hill", "1.21.1");
        let level = std::fs::read(world.join(LEVEL)).unwrap();
        std::fs::write(world.join(LEVEL), "no level").unwrap();
        for day in 1..4 {
            of_day(game.path(), "Hill", day);
        }
        assert!(list(game.path(), None).is_empty());
        std::fs::write(world.join(LEVEL), level).unwrap();
        automatic(game.path(), "Hill").unwrap();
        let left = std::fs::read_dir(game.path().join("backups/automatic"));
        assert_eq!(left.unwrap().count(), KEPT);
    }

    #[test]
    fn a_new_backup_outlives_a_clock_that_was_set_back() {
        let game = tempdir().unwrap();
        make_world(game.path(), "Hill", "Hill", "1.21.1");
        for year in 2090..2093 {
            let made = automatic(game.path(), "Hill").unwrap();
            let name = format!("{year}-01-01_10-00-00_Hill.zip");
            std::fs::rename(&made, made.with_file_name(name)).unwrap();
        }
        assert!(automatic(game.path(), "Hill").unwrap().is_file());
        assert_eq!(list(game.path(), Some("Hill")).len(), KEPT);
    }

    #[test]
    fn a_world_is_backed_up_until_it_is_played_again() {
        let game = tempdir().unwrap();
        let world = make_world(game.path(), "Hill", "Hill", "1.21.1");
        assert!(!is_backed_up(game.path(), "Hill"));
        let bytes = Cell::new(0);
        let count = |more| bytes.set(bytes.get() + more);
        back_up_automatically(game.path(), "Hill", &count, &GiveUp::default()).unwrap();
        let lock = world.join("session.lock").metadata().unwrap().len();
        assert_eq!(bytes.get() + lock, size(game.path(), "Hill").unwrap());
        assert!(is_backed_up(game.path(), "Hill"));

        let mut data = Compound::default();
        data.set("LastPlayed", Tag::Long(1_796_083_299_000));
        write_level(&world, data);
        assert!(!is_backed_up(game.path(), "Hill"));
    }

    #[test]
    fn a_backup_that_is_given_up_leaves_nothing() {
        let game = tempdir().unwrap();
        make_world(game.path(), "Hill", "Hill", "1.21.1");
        let give_up = GiveUp::default();
        let first = |_| give_up.now();
        assert!(back_up_automatically(game.path(), "Hill", &first, &give_up).is_err());
        let left = std::fs::read_dir(game.path().join("backups/automatic")).unwrap();
        assert_eq!(left.count(), 0);
    }

    #[test]
    fn a_world_comes_back_beside_the_one_there_is() {
        let game = tempdir().unwrap();
        make_world(game.path(), "Hill", "Hill", "1.21.1");
        automatic(game.path(), "Hill").unwrap();
        let backup = &list(game.path(), None)[0].file;
        let same = restore_as_new(game.path(), backup, None).unwrap();
        assert_eq!(same, "Hill (2)");
        let named = restore_as_new(game.path(), backup, Some("Hill before")).unwrap();
        assert_eq!(named, "Hill before");
        let mut names: Vec<_> = worlds(game.path()).into_iter().map(|it| it.name).collect();
        names.sort();
        assert_eq!(names, ["Hill", "Hill", "Hill before"]);
    }

    #[test]
    fn a_world_that_is_put_back_can_be_undone() {
        let game = tempdir().unwrap();
        let world = make_world(game.path(), "Hill.old", "Hill", "1.21.1");
        automatic(game.path(), "Hill.old").unwrap();
        let backup = &list(game.path(), None)[0].file;
        let region = || std::fs::read_to_string(world.join("region/r.0.0.mca")).unwrap();
        std::fs::write(world.join("region/r.0.0.mca"), "broken").unwrap();
        std::fs::write(world.join("new.dat"), "").unwrap();

        let from = DeletedFrom::minecraft(game.path());
        let back = restore_in_place(game.path(), backup, &from).unwrap();
        assert_eq!(back.folder, "Hill.old");
        assert_eq!(region(), "chunks");
        assert!(!world.join("new.dat").exists());
        let replaced = back.replaced.unwrap();
        let deleted = RecentlyDeleted::of(game.path());
        let there = deleted.restore(&replaced.id).unwrap().path;
        assert_eq!(
            std::fs::read_to_string(there.join("region/r.0.0.mca")).unwrap(),
            "broken"
        );

        // The world can be gone, and only its backup is left.
        std::fs::remove_dir_all(&world).unwrap();
        let back = restore_in_place(game.path(), backup, &from).unwrap();
        assert!(back.replaced.is_none());
        assert_eq!(region(), "chunks");
    }

    #[cfg(unix)]
    #[test]
    fn a_world_comes_back_with_every_name_it_had() {
        let game = tempdir().unwrap();
        let world = make_world(game.path(), "Hill", "Hill", "1.21.1");
        let odd = [
            "data/minecraft:overworld/claims.dat",
            "aux",
            "a\\b.dat",
            "C:",
        ];
        for name in odd {
            let path = world.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, name).unwrap();
        }
        automatic(game.path(), "Hill").unwrap();
        let file = list(game.path(), None).remove(0).file;
        let from = DeletedFrom::minecraft(game.path());
        restore_in_place(game.path(), &file, &from).unwrap();
        for name in odd {
            assert_eq!(std::fs::read_to_string(world.join(name)).unwrap(), name);
        }

        let hostile = game.path().join(BACKUPS).join("hostile.zip");
        let level = std::fs::read(world.join(LEVEL)).unwrap();
        for name in ["Hill/../../out", "Hill//out", "Hill/./out"] {
            let files: [(&str, &[u8]); 2] = [("Hill/level.dat", &level), (name, b"x")];
            std::fs::write(&hostile, crate::test_support::zip_of(&files)).unwrap();
            let error = restore_in_place(game.path(), "hostile.zip", &from).unwrap_err();
            assert_eq!(user_facing(error).to_string(), "errorUnsafeArchive");
            assert!(world.join("aux").is_file() && !game.path().join("out").exists());
        }
    }

    #[test]
    fn a_damaged_world_is_replaced_too() {
        let game = tempdir().unwrap();
        let world = make_world(game.path(), "Hill", "Hill", "1.21.1");
        automatic(game.path(), "Hill").unwrap();
        let backup = &list(game.path(), None)[0].file;
        let from = DeletedFrom::minecraft(game.path());
        std::fs::remove_file(world.join(LEVEL)).unwrap();
        #[cfg(target_os = "linux")]
        if let Some(holder) = super::super::session::tests::Holder::of(&world) {
            let error = restore_in_place(game.path(), backup, &from).unwrap_err();
            assert_eq!(user_facing(error).to_string(), "errorWorldInUse");
            drop(holder);
        }
        let back = restore_in_place(game.path(), backup, &from).unwrap();
        assert!(world.join(LEVEL).is_file());
        let deleted = RecentlyDeleted::of(game.path());
        let there = deleted.restore(&back.replaced.unwrap().id).unwrap().path;
        assert!(there.join("region/r.0.0.mca").is_file());

        // Or there is no folder at all.
        std::fs::remove_dir_all(&world).unwrap();
        std::fs::write(&world, "a file").unwrap();
        let back = restore_in_place(game.path(), backup, &from).unwrap();
        assert!(world.join(LEVEL).is_file() && back.replaced.is_some());
    }

    #[test]
    fn a_backup_that_is_damaged_costs_no_world() {
        let game = tempdir().unwrap();
        let world = make_world(game.path(), "Hill", "Hill", "1.21.1");
        let made = automatic(game.path(), "Hill").unwrap();
        let file = list(game.path(), None).remove(0).file;
        let mut raw = std::fs::read(&made).unwrap();
        // The contents of the first file, after its name and what else is said of it.
        let start = 30 + usize::from(raw[26]) + usize::from(raw[28]);
        raw[start..start + 4].fill(0xff);
        std::fs::write(&made, raw).unwrap();
        let from = DeletedFrom::minecraft(game.path());
        assert!(restore_in_place(game.path(), &file, &from).is_err());
        assert!(world.join(LEVEL).is_file());
        assert_eq!(
            std::fs::read_dir(game.path().join(SAVES)).unwrap().count(),
            1
        );

        for wrong in ["", "..", "no.zip", "automatic/../a.zip", "other/a.zip"] {
            let error = restore_in_place(game.path(), wrong, &from).unwrap_err();
            assert_eq!(user_facing(error).to_string(), "errorBackupMissing");
        }
    }
}
