//! Where a game can go straight into, for a short list beside its Play button.

use std::path::Path;

use super::{manifest::is_older, servers, worlds};
use crate::models::QuickPlay;

/// The first release that opens a world by itself.
pub const OPENS_WORLDS: &str = "1.20";

/// A world or server, and what the user calls it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub name: String,
    pub to: QuickPlay,
}

/// At most `count` worlds, those played last first, unless this Minecraft can't
/// open one by itself, and then as many servers, in the order of the game's
/// list.
pub fn destinations(game_folder: &Path, minecraft: &str, count: usize) -> Vec<Destination> {
    let worlds = match is_older(minecraft, OPENS_WORLDS) {
        true => Vec::new(),
        false => worlds::last_played(game_folder, count),
    };
    let worlds = worlds.into_iter().map(|(folder, name)| Destination {
        name,
        to: QuickPlay::World { folder },
    });
    let servers = servers::list(game_folder).unwrap_or_else(|error| {
        log::warn!("Can't read the servers to go straight into: {error:#}");
        Vec::new()
    });
    let servers = servers
        .into_iter()
        .filter(|server| !server.address.is_empty())
        .take(count);
    let servers = servers.map(|server| Destination {
        name: Some(server.name)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| server.address.clone()),
        to: QuickPlay::Server {
            address: server.address,
        },
    });
    worlds.chain(servers).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::{
        nbt::{Compound, Tag},
        worlds::tests::write_level,
    };

    #[test]
    fn the_last_worlds_come_first_and_then_the_first_servers() {
        let game = tempfile::tempdir().unwrap();
        assert!(destinations(game.path(), "1.21.1", 2).is_empty());
        for (folder, name, played) in [("a", "Old", 1), ("b", "", 3), ("c", "Hill", 2)] {
            let mut data = Compound::default();
            data.set("LevelName", Tag::string(name));
            data.set("LastPlayed", Tag::Long(played * 1_000));
            let world = game.path().join("saves").join(folder);
            std::fs::create_dir_all(&world).unwrap();
            write_level(&world, data);
        }
        let broken = game.path().join("saves/broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("level.dat"), "not a level").unwrap();
        for (name, address) in [
            ("Home", "home.example.org"),
            ("Other", "10.0.0.1:25570"),
            ("Third", "third.example.org"),
        ] {
            servers::add(game.path(), name, address).unwrap();
        }

        let names = |minecraft: &str| -> Vec<String> {
            let found = destinations(game.path(), minecraft, 2).into_iter();
            found.map(|found| found.name).collect()
        };
        assert_eq!(names("1.21.1"), ["b", "Hill", "Home", "Other"]);
        assert_eq!(names("1.19.4"), ["Home", "Other"]);
        let first = destinations(game.path(), "26.1", 1).remove(0);
        let to = QuickPlay::World {
            folder: "b".to_string(),
        };
        assert_eq!(first.to, to);
    }
}
