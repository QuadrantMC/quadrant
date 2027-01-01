//! The worlds of a game folder.
//!
//! [`list`] tells what they are, [`last_played`] which ones somebody most likely
//! wants to go on with, [`changes`] renames, copies and deletes them,
//! [`archive`] backs them up and brings some in, [`backups`] has those backups
//! and puts one back, [`played_with`] knows which worlds the game has changed
//! for since they were played, and [`fit`] says what a world would lose in
//! another game. [`data_packs`] has the data packs of one.
//! Whoever changes one keeps Quadrant from starting the game meanwhile.
//! [`session`] notices a game that somebody else started.

pub mod archive;
pub mod backups;
pub mod changes;
pub mod data_packs;
pub mod fit;
pub(crate) mod level;
pub mod played_with;
mod session;

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::{
    Result,
    error::ErrorCode,
    fs::{
        folders::{is_partial, size_of},
        is_single_path_component,
    },
};
use level::Level;

const SAVES: &str = "saves";
const LEVEL: &str = "level.dat";
/// What Minecraft makes a [`LEVEL`] of that is gone.
const OLD_LEVEL: &str = "level.dat_old";
const ICON: &str = "icon.png";

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GameMode {
    Survival,
    Creative,
    Adventure,
    Spectator,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Difficulty {
    Peaceful,
    Easy,
    Normal,
    Hard,
}

/// A world, as its files have it. A value that isn't there is one an old
/// Minecraft didn't write, or can't be read.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct World {
    /// What it is found by, which stays when its name changes.
    pub folder: String,
    pub name: String,
    pub mode: Option<GameMode>,
    pub hardcore: bool,
    pub difficulty: Option<Difficulty>,
    pub last_played: Option<DateTime<Utc>>,
    /// The Minecraft version it was last saved with.
    pub version: Option<String>,
    /// In bytes.
    pub size: u64,
    pub icon: Option<PathBuf>,
    /// Whether its `level.dat` can be read. Minecraft doesn't open it otherwise.
    pub is_readable: bool,
}

/// The folders of `game_folder`'s worlds, by their names. One that can't be
/// read has none.
pub fn worlds(game_folder: &Path) -> Vec<String> {
    let saves = std::fs::read_dir(game_folder.join(SAVES));
    let mut worlds: Vec<_> = saves
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().join(LEVEL).is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !is_partial(name))
        .collect();
    worlds.sort_by_key(|world| world.to_lowercase());
    worlds
}

/// What to call everything in `game_folder` that somebody may miss as a world,
/// before it is deleted with the game. Unlike [`worlds`], this has those that
/// Quadrant can do nothing else with, and fails if it can't look.
pub fn lost_with(game_folder: &Path) -> std::io::Result<Vec<String>> {
    let saves = match std::fs::read_dir(game_folder.join(SAVES)) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        saves => saves?,
    };
    let mut worlds = Vec::new();
    for entry in saves {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let has = |file| match entry.path().join(file).symlink_metadata() {
            Ok(_) => true,
            // A folder that can't be looked into can be a world.
            Err(error) => !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
        };
        if !is_partial(&name) && (has(LEVEL) || has(OLD_LEVEL)) {
            worlds.push(name);
        }
    }
    worlds.sort_by_key(|world| world.to_lowercase());
    Ok(worlds)
}

/// The worlds of `game_folder`, those played last first. This reads much, for
/// their sizes.
pub fn list(game_folder: &Path) -> Vec<World> {
    let mut worlds: Vec<_> = worlds(game_folder)
        .into_iter()
        .map(|folder| describe(&game_folder.join(SAVES).join(&folder), folder))
        .collect();
    worlds.sort_by_key(|world| std::cmp::Reverse(world.last_played));
    worlds
}

/// The `count` worlds that were played last, each with its folder and its name.
/// Unlike [`list`], this leaves out what Minecraft can't open and reads only
/// what every world is called.
pub fn last_played(game_folder: &Path, count: usize) -> Vec<(String, String)> {
    let mut found: Vec<_> = worlds(game_folder)
        .into_iter()
        .filter_map(|folder| {
            let level = Level::open(&game_folder.join(SAVES).join(&folder)).ok()?;
            let name = level.name().unwrap_or_else(|| folder.clone());
            Some((level.last_played(), folder, name))
        })
        .collect();
    found.sort_by_key(|(played, ..)| std::cmp::Reverse(*played));
    let found = found.into_iter().take(count);
    found.map(|(_, folder, name)| (folder, name)).collect()
}

/// The picture of the world that was played last, of those that have one. It
/// reads nothing of the worlds, so that every game can be asked at any time.
pub fn last_picture(game_folder: &Path) -> Option<PathBuf> {
    let saves = std::fs::read_dir(game_folder.join(SAVES)).ok()?;
    let pictures = saves.flatten().filter_map(|world| {
        let world = world.path();
        let saved = world.join(LEVEL).metadata().ok()?.modified().ok()?;
        let name = world.file_name()?.to_str()?;
        let picture = world.join(ICON);
        (!is_partial(name) && picture.is_file()).then_some((saved, picture))
    });
    pictures.max().map(|(_, picture)| picture)
}

fn describe(path: &Path, folder: String) -> World {
    let level = Level::open(path)
        .inspect_err(|error| log::warn!("Can't read the world {folder:?}: {error:#}"))
        .ok();
    let data = level.as_ref();
    World {
        name: data.and_then(Level::name).unwrap_or_else(|| folder.clone()),
        mode: data.and_then(Level::mode),
        hardcore: data.is_some_and(Level::is_hardcore),
        difficulty: data.and_then(Level::difficulty),
        last_played: data.and_then(Level::last_played),
        version: data.and_then(Level::version),
        size: size_of(path),
        icon: Some(path.join(ICON)).filter(|icon| icon.is_file()),
        is_readable: level.is_some(),
        folder,
    }
}

/// What the world in `folder` is called.
pub fn name_of(game_folder: &Path, folder: &str) -> String {
    let level = Level::open(&game_folder.join(SAVES).join(folder)).ok();
    let name = level.and_then(|level| level.name());
    name.unwrap_or_else(|| folder.to_string())
}

/// What the world was made from. `None` if it doesn't say so.
pub fn seed(game_folder: &Path, folder: &str) -> Result<Option<i64>> {
    let path = world_path(game_folder, folder)?;
    let level = Level::open(&path)?;
    Ok(level.seed().or_else(|| level::separate_seed(&path)))
}

/// The folder of a world that is there.
pub fn world_path(game_folder: &Path, folder: &str) -> Result<PathBuf> {
    let path = game_folder.join(SAVES).join(folder);
    if !is_single_path_component(folder) || !path.join(LEVEL).is_file() {
        return Err(ErrorCode::WorldMissing.into());
    }
    Ok(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::launcher::nbt::Tag::{Byte, Int, Long};
    use crate::launcher::nbt::{Compound, Nbt, Tag};

    /// A world as Minecraft 1.21 has it.
    pub fn make_world(game: &Path, folder: &str, name: &str, version: &str) -> PathBuf {
        let mut data = Compound::default();
        data.set("LevelName", Tag::string(name));
        data.set("GameType", Int(1));
        data.set("hardcore", Byte(0));
        data.set("Difficulty", Byte(3));
        data.set("LastPlayed", Long(1_796_083_200_000));
        data.set("SomethingOfAMod", Tag::string("kept"));
        let mut about = Compound::default();
        about.set("Name", Tag::string(version));
        data.set("Version", Tag::Compound(about));
        let mut generator = Compound::default();
        generator.set("seed", Long(-42));
        data.set("WorldGenSettings", Tag::Compound(generator));
        let path = game.join(SAVES).join(folder);
        std::fs::create_dir_all(path.join("region")).unwrap();
        std::fs::write(path.join("region/r.0.0.mca"), "chunks").unwrap();
        std::fs::write(path.join("session.lock"), "x").unwrap();
        write_level(&path, data);
        path
    }

    pub fn write_level(path: &Path, data: Compound) {
        let mut level = Nbt::new();
        level.root.set("Data", Tag::Compound(data));
        level.save(&path.join(LEVEL)).unwrap();
    }

    #[test]
    fn only_folders_with_a_level_are_worlds() {
        let game = tempfile::tempdir().unwrap();
        assert!(worlds(game.path()).is_empty());
        for (folder, file) in [
            ("b world", LEVEL),
            ("Alpha", LEVEL),
            ("other", "notes.txt"),
            (".quadrant-1.part", LEVEL),
        ] {
            let folder = game.path().join(SAVES).join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(file), "").unwrap();
        }
        assert_eq!(worlds(game.path()), ["Alpha", "b world"]);
        for wrong in ["", "..", "other", "../saves/Alpha"] {
            assert!(world_path(game.path(), wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn the_last_picture_is_of_the_world_that_was_saved_last() {
        let game = tempfile::tempdir().unwrap();
        assert_eq!(last_picture(game.path()), None);
        let mut icons = Vec::new();
        for (age, folder) in [(20, "New"), (90, "Old"), (0, "Without")] {
            let world = game.path().join(SAVES).join(folder);
            std::fs::create_dir_all(&world).unwrap();
            let level = std::fs::File::create(world.join(LEVEL)).unwrap();
            let age = std::time::Duration::from_secs(age);
            level
                .set_modified(std::time::SystemTime::now() - age)
                .unwrap();
            if folder != "Without" {
                std::fs::write(world.join(ICON), "png").unwrap();
                icons.push(world.join(ICON));
            }
        }
        assert_eq!(last_picture(game.path()).as_ref(), Some(&icons[0]));
    }

    #[test]
    fn whatever_can_be_a_world_is_named_before_it_is_lost() {
        let game = tempfile::tempdir().unwrap();
        assert!(lost_with(game.path()).unwrap().is_empty());
        let saves = game.path().join(SAVES);
        for (folder, file) in [
            ("b world", LEVEL),
            ("Alpha", OLD_LEVEL),
            ("other", "notes.txt"),
            (".quadrant-1.part", LEVEL),
        ] {
            std::fs::create_dir_all(saves.join(folder)).unwrap();
            std::fs::write(saves.join(folder).join(file), "").unwrap();
        }
        std::fs::write(saves.join("a file"), "").unwrap();
        assert_eq!(lost_with(game.path()).unwrap(), ["Alpha", "b world"]);

        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStrExt as _;
            let odd = saves.join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
            std::fs::create_dir(&odd).unwrap();
            std::fs::write(odd.join(LEVEL), "").unwrap();
            assert_eq!(lost_with(game.path()).unwrap()[2], "caf\u{fffd}");
        }

        std::fs::remove_dir_all(&saves).unwrap();
        std::fs::write(&saves, "no folder").unwrap();
        assert!(lost_with(game.path()).is_err());
    }

    #[test]
    fn a_world_is_listed_with_what_its_files_say() {
        let game = tempfile::tempdir().unwrap();
        let path = make_world(game.path(), "Hill", "Hill & top", "1.21.1");
        std::fs::write(path.join(ICON), "png").unwrap();
        let broken = game.path().join(SAVES).join("Broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join(LEVEL), "not a level").unwrap();

        let worlds = list(game.path());
        assert_eq!(worlds.len(), 2);
        let hill = &worlds[0];
        assert_eq!((&hill.folder[..], &hill.name[..]), ("Hill", "Hill & top"));
        assert_eq!(hill.mode, Some(GameMode::Creative));
        assert_eq!(hill.difficulty, Some(Difficulty::Hard));
        assert!(!hill.hardcore && hill.is_readable);
        assert_eq!(hill.last_played.unwrap().timestamp(), 1_796_083_200);
        assert_eq!(hill.version.as_deref(), Some("1.21.1"));
        assert_eq!(hill.icon, Some(path.join(ICON)));
        let level = path.join(LEVEL).metadata().unwrap().len();
        assert_eq!(hill.size, level + "chunks".len() as u64 + 1 + 3);
        assert_eq!(seed(game.path(), "Hill").unwrap(), Some(-42));

        assert_eq!(worlds[1].name, "Broken");
        assert!(!worlds[1].is_readable);
        assert!(seed(game.path(), "Broken").is_err());
    }
}
