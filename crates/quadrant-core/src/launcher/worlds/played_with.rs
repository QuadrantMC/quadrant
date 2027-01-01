//! What a game was whenever it was played, which says what each world was last
//! played with: `setups.json` beside the `instance.json`. A world whose mods have
//! changed since can lose what they put into it.
//!
//! It is noted when a game starts and not when it ends, as Quadrant can be
//! closed by then, and a world made meanwhile counts too. Only the changes are
//! kept, so that this stays small however often somebody plays.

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
/// The most changes that are remembered.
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
    #[serde(flatten)]
    setup: Setup,
}

/// How a game has been played.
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
        let Self(mut known) = Self::read(folder);
        if known.last().is_some_and(|last| last.setup == setup) {
            return Ok(());
        }
        known.push(Since { since: now, setup });
        let old = known.len().saturating_sub(MOST);
        known.drain(..old);
        Ok(write_file_atomically(
            folder.join(FILE),
            serde_json::to_vec(&known)?,
        )?)
    }

    fn at(&self, time: DateTime<Utc>) -> Option<&Setup> {
        let mut latest = self.0.iter().rev();
        latest.find(|it| it.since <= time).map(|it| &it.setup)
    }

    /// The worlds of the game in `game_folder` that were last played with
    /// something else than `now`. One that Minecraft can't open isn't among
    /// them.
    pub fn changed(&self, game_folder: &Path, now: &Setup) -> Vec<String> {
        let has_changed = |folder: &String| {
            let Ok(level) = Level::open(&game_folder.join(SAVES).join(folder)) else {
                return false;
            };
            let played = level.last_played().unwrap_or_default();
            match self.at(played) {
                Some(then) => then != now,
                // From before this was noted, or from elsewhere.
                None => {
                    let version = level.version();
                    version.is_some_and(|version| version != now.minecraft_version)
                        || have_mods_changed(game_folder, played)
                }
            }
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
    fn only_changes_are_kept_and_not_all_of_them() {
        let game = Game::new();
        let path = game.0.path();
        for version in 0..MOST + 9 {
            for _ in 0..2 {
                let setup = Setup::now(path, &version.to_string(), None);
                Setups::note(path, setup, Utc::now()).unwrap();
            }
        }
        let Setups(known) = Setups::read(path);
        assert_eq!(known.len(), MOST);
        assert_eq!(known[0].setup.minecraft_version, "9");
        std::fs::write(path.join(FILE), "broken").unwrap();
        assert!(Setups::read(path).0.is_empty());
    }
}
