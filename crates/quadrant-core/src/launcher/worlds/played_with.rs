//! What a game was whenever it was played, which says what each world was last
//! played with: `setups.json` beside the `instance.json`. A world whose mods have
//! changed since can lose what they put into it.
//!
//! Each game is in it, from its start to its end. A world that says it was
//! played at another time was played elsewhere, or while the clock was wrong, and
//! nobody knows with what.

use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::{SAVES, level::Level, worlds};
use crate::{
    Result,
    fs::{sha512_hex, write_file_atomically},
    jar::has_jar_extension,
    models::ModLoader,
};

const FILE: &str = "setups.json";
/// The most games that are remembered.
const MOST: usize = 500;
/// How deep in the mods folder some loaders look.
const DEPTH: usize = 3;

/// A game, as far as that matters to its worlds.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    minecraft_version: String,
    /// Its version isn't here: that has nothing a world could lose, and the
    /// newest one is looked for at every start.
    loader: Option<ModLoader>,
    /// Stands for the mods that are on.
    mods: String,
}

impl Setup {
    /// How the game in `game_folder` starts now. Two files of the same name and
    /// size are taken for the same mod.
    pub fn now(game_folder: &Path, minecraft_version: &str, loader: Option<ModLoader>) -> Self {
        let mut mods = Vec::new();
        find_mods(&game_folder.join("mods"), "", DEPTH, &mut mods);
        mods.sort();
        let mut mods = sha512_hex(mods.concat().as_bytes());
        mods.truncate(32);
        Self {
            minecraft_version: minecraft_version.to_string(),
            loader,
            mods,
        }
    }
}

fn find_mods(folder: &Path, within: &str, depth: usize, mods: &mut Vec<String>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = format!("{within}{}", entry.file_name().to_string_lossy());
        // One that a link leads to counts as well.
        let Ok(about) = entry.path().metadata() else {
            continue;
        };
        if about.is_dir() && depth > 1 {
            find_mods(&entry.path(), &format!("{name}/"), depth - 1, mods);
        } else if about.is_file() && has_jar_extension(&name) {
            mods.push(format!("{name}\0{}\n", about.len()));
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Since {
    since: DateTime<Utc>,
    /// Older versions of Quadrant didn't note it, and nobody can have seen it.
    /// Then it lasted until the next one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<DateTime<Utc>>,
    #[serde(flatten)]
    setup: Setup,
}

/// How an instance has been played, the last game last.
#[derive(Debug, Clone, Default)]
pub struct Setups(Vec<Since>);

impl Setups {
    /// Those of the instance in `folder`. What can't be read isn't known.
    pub fn read(folder: &Path) -> Self {
        let text = std::fs::read(folder.join(FILE));
        let known = text
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok());
        Self(known.unwrap_or_default())
    }

    /// Notes that the game in the instance's `folder` is played as `setup` from
    /// `now` on.
    pub fn note(folder: &Path, setup: Setup, now: DateTime<Utc>) -> Result<()> {
        let mut setups = Self::read(folder);
        setups.0.push(Since {
            since: now,
            until: None,
            setup,
        });
        let old = setups.0.len().saturating_sub(MOST);
        setups.0.drain(..old);
        setups.write(folder)
    }

    /// Notes when the last game of the instance in `folder` ended.
    pub fn note_end(folder: &Path, end: DateTime<Utc>) -> Result<()> {
        let mut setups = Self::read(folder);
        match setups.0.last_mut() {
            Some(last) if last.until.is_none() => last.until = Some(end),
            _ => return Ok(()),
        }
        setups.write(folder)
    }

    fn write(&self, folder: &Path) -> Result<()> {
        let text = serde_json::to_vec(&self.0)?;
        Ok(write_file_atomically(folder.join(FILE), text)?)
    }

    /// Whether what was last played at `time` was played with `setup`. `None`
    /// for a time from before anything was noted.
    fn was_with(&self, setup: &Setup, time: DateTime<Utc>, now: DateTime<Utc>) -> Option<bool> {
        // A world has no more than that.
        let time = time.timestamp_millis();
        let starts = self.0.iter().map(|it| it.since.timestamp_millis());
        if starts.clone().min().is_none_or(|first| time < first) {
            return None;
        }
        let next = starts.clone().skip(1).map(Some).chain([None]);
        let mut games = self.0.iter().zip(starts).zip(next);
        let mut then = Vec::new();
        for ((game, start), next) in &mut games {
            let end = game.until.map(|end| end.timestamp_millis()).or(next);
            if start <= time && end.is_none_or(|end| time <= end) {
                then.push(&game.setup);
            }
        }
        let is_known = !then.is_empty() && time <= now.timestamp_millis();
        // With a clock that was set back it can be in several.
        Some(is_known && then.into_iter().all(|then| then == setup))
    }

    /// The worlds of the game in `game_folder` that were last played with
    /// something else than `setup`, or nobody knows with what. One that Minecraft can't open isn't among
    /// them.
    pub fn changed(&self, game_folder: &Path, setup: &Setup) -> Vec<String> {
        let has_changed = |folder: &String| {
            let Ok(level) = Level::open(&game_folder.join(SAVES).join(folder)) else {
                return false;
            };
            let played = level.last_played().unwrap_or_default();
            let was_same = self.was_with(setup, played, Utc::now());
            !was_same.unwrap_or_else(|| {
                let version = level.version();
                version.is_none_or(|version| version == setup.minecraft_version)
                    && !have_mods_changed(game_folder, played)
            })
        };
        let mut worlds = worlds(game_folder);
        worlds.retain(has_changed);
        worlds
    }
}

/// Whether the folder of the mods says that one came or went since, or that it
/// is another one's since.
fn have_mods_changed(game_folder: &Path, since: DateTime<Utc>) -> bool {
    let mods = game_folder.join("mods");
    let times = [mods.symlink_metadata(), mods.metadata()];
    let mut times = times.into_iter().filter_map(|it| it.ok()?.modified().ok());
    times.any(|time| DateTime::<Utc>::from(time) > since)
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;
    use tempfile::{TempDir, tempdir};

    use super::{
        super::tests::{make_world, write_level},
        *,
    };
    use crate::launcher::nbt::{Compound, Tag};

    struct Game(TempDir);

    impl Game {
        fn new() -> Self {
            let game = Self(tempdir().unwrap());
            std::fs::create_dir(game.0.path().join("mods")).unwrap();
            game
        }

        /// Plays `world` at `time` as the game is then.
        fn play(&self, world: &str, time: DateTime<Utc>) {
            Setups::note(self.0.path(), self.setup(), time).unwrap();
            self.was_played(world, time + TimeDelta::minutes(1));
            Setups::note_end(self.0.path(), time + TimeDelta::minutes(2)).unwrap();
        }

        fn was_played(&self, world: &str, time: DateTime<Utc>) {
            let path = make_world(self.0.path(), world, world, "1.21.1");
            let mut data = Compound::default();
            data.set("LastPlayed", Tag::Long(time.timestamp_millis()));
            write_level(&path, data);
        }

        fn setup(&self) -> Setup {
            Setup::now(self.0.path(), "1.21.1", Some(ModLoader::Fabric))
        }

        fn mods(&self, name: &str, contents: &str) {
            std::fs::write(self.0.path().join("mods").join(name), contents).unwrap();
        }

        fn changed(&self) -> Vec<String> {
            Setups::read(self.0.path()).changed(self.0.path(), &self.setup())
        }
    }

    #[test]
    fn each_world_goes_by_what_it_was_played_with() {
        let game = Game::new();
        let start = Utc::now() - TimeDelta::days(9);
        let day = |days| start + TimeDelta::days(days);
        game.mods("a.jar", "1");
        game.play("Old", day(0));
        game.play("Both", day(0));
        assert!(game.changed().is_empty());

        game.mods("b.jar", "1");
        assert_eq!(game.changed(), ["Both", "Old"]);
        game.play("Both", day(1));
        assert_eq!(game.changed(), ["Old"]);

        // As it was when the other one was played.
        std::fs::remove_file(game.0.path().join("mods/b.jar")).unwrap();
        assert_eq!(game.changed(), ["Both"]);
        // A start alone plays no world.
        Setups::note(game.0.path(), game.setup(), day(2)).unwrap();
        assert_eq!(game.changed(), ["Both"]);
    }

    #[test]
    fn only_the_games_of_this_instance_say_what_a_world_was_played_with() {
        let game = Game::new();
        let start = Utc::now() - TimeDelta::days(9);
        game.play("Here", start);
        game.was_played("Elsewhere", start + TimeDelta::days(1));
        assert_eq!(game.changed(), ["Elsewhere"]);
        game.play("Elsewhere", start + TimeDelta::days(2));
        assert!(game.changed().is_empty());

        // The clock was ahead while this was played, and then it wasn't.
        game.play("Ahead", Utc::now() + TimeDelta::days(30));
        assert_eq!(game.changed(), ["Ahead"]);
        game.play("Here", start + TimeDelta::days(3));
        assert_eq!(game.changed(), ["Ahead"]);
    }

    #[test]
    fn a_game_nobody_saw_the_end_of_lasts_until_the_next() {
        let game = Game::new();
        let start = Utc::now() - TimeDelta::days(9);
        // As older versions of Quadrant wrote it.
        Setups::note(game.0.path(), game.setup(), start).unwrap();
        let text = std::fs::read_to_string(game.0.path().join(FILE)).unwrap();
        assert!(!text.contains("until"), "{text}");
        game.was_played("Home", start + TimeDelta::days(1));
        assert!(game.changed().is_empty());
        game.mods("a.jar", "1");
        game.play("Other", start + TimeDelta::days(2));
        assert_eq!(game.changed(), ["Home"]);
    }

    #[test]
    fn versions_loaders_and_mods_that_are_on_count() {
        let game = Game::new();
        let path = game.0.path();
        game.mods("a.jar", "1");
        game.mods("b.jar.disabled", "1");
        game.mods("notes.txt", "1");
        let first = game.setup();
        game.mods("notes.txt", "22");
        game.mods("b.jar.disabled", "22");
        assert_eq!(game.setup(), first);
        assert_ne!(Setup::now(path, "1.21.2", Some(ModLoader::Fabric)), first);
        assert_ne!(Setup::now(path, "1.21.1", Some(ModLoader::Quilt)), first);
        assert_ne!(Setup::now(path, "1.21.1", None), first);
        game.mods("a.jar", "22");
        let second = game.setup();
        assert_ne!(second, first);
        std::fs::create_dir(path.join("mods/1.21.1")).unwrap();
        game.mods("1.21.1/c.jar", "1");
        assert_ne!(game.setup(), second);
    }

    #[test]
    fn a_world_from_before_goes_by_its_version_and_the_mods_folder() {
        let game = Game::new();
        let later = Utc::now() + TimeDelta::minutes(1);
        game.was_played("Since", later);
        game.was_played("Before", Utc::now() - TimeDelta::days(1));
        // Has no time, but a version.
        make_world(game.0.path(), "Other", "Other", "1.20.1");
        std::fs::create_dir_all(game.0.path().join("saves/Broken")).unwrap();
        std::fs::write(game.0.path().join("saves/Broken/level.dat"), "no level").unwrap();
        assert_eq!(game.changed(), ["Before", "Other"]);
    }

    #[test]
    fn not_every_game_is_remembered() {
        let game = Game::new();
        let path = game.0.path();
        for version in 0..MOST + 9 {
            let setup = Setup::now(path, &version.to_string(), None);
            Setups::note(path, setup, Utc::now()).unwrap();
        }
        let Setups(known) = Setups::read(path);
        assert_eq!(known.len(), MOST);
        assert_eq!(known[0].setup.minecraft_version, "9");
        std::fs::write(path.join(FILE), "broken").unwrap();
        assert!(Setups::read(path).0.is_empty());
    }
}
