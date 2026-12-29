//! The worlds of a game folder, which are lost when it is deleted.

use std::path::Path;

/// The folders of `game_folder`'s worlds, by their names. One that can't be
/// read has none.
pub fn worlds(game_folder: &Path) -> Vec<String> {
    let saves = std::fs::read_dir(game_folder.join("saves"));
    let mut worlds: Vec<_> = saves
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().join("level.dat").is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    worlds.sort_by_key(|world| world.to_lowercase());
    worlds
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_folders_with_a_level_are_worlds() {
        let game = tempfile::tempdir().unwrap();
        assert!(worlds(game.path()).is_empty());
        for (folder, file) in [
            ("b world", "level.dat"),
            ("Alpha", "level.dat"),
            ("other", "notes.txt"),
        ] {
            let folder = game.path().join("saves").join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(file), "").unwrap();
        }
        assert_eq!(worlds(game.path()), ["Alpha", "b world"]);
    }
}
