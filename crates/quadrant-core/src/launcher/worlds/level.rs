//! `level.dat`, which has what a world is. Minecraft 26.1 moved some of it to
//! other names and files.

use std::path::Path;

use anyhow::Context as _;
use chrono::{DateTime, Utc};

use super::{Difficulty, GameMode, LEVEL};
use crate::{
    Result,
    error::ErrorCode,
    launcher::nbt::{Compound, List, Nbt, Tag},
};

const DATA: &str = "Data";
const NAME: &str = "LevelName";
const DATA_PACKS: &str = "DataPacks";
const DISABLED: &str = "Disabled";

pub(crate) struct Level(Nbt);

impl Level {
    pub fn open(world: &Path) -> Result<Self> {
        Self::new(Nbt::open(&world.join(LEVEL)))
    }

    /// The contents of such a file.
    pub fn read(raw: &[u8]) -> Result<Self> {
        Self::new(Nbt::read(raw))
    }

    fn new(level: Result<Nbt>) -> Result<Self> {
        let level = level.context(ErrorCode::WorldUnreadable)?;
        if level.root.compound(DATA).is_none() {
            return Err(ErrorCode::WorldUnreadable.into());
        }
        Ok(Self(level))
    }

    pub fn save(&self, world: &Path) -> Result<()> {
        self.0.save(&world.join(LEVEL))
    }

    fn data(&self) -> &Compound {
        self.0
            .root
            .compound(DATA)
            .expect("checked when it was read")
    }

    pub fn name(&self) -> Option<String> {
        self.data()
            .text(NAME)
            .filter(|name| !name.trim().is_empty())
    }

    pub fn rename(&mut self, name: &str) {
        if let Some(data) = self.0.root.compound_mut(DATA) {
            data.set(NAME, Tag::string(name));
        }
    }

    pub fn mode(&self) -> Option<GameMode> {
        Some(match self.data().number("GameType")? {
            0 => GameMode::Survival,
            1 => GameMode::Creative,
            2 => GameMode::Adventure,
            3 => GameMode::Spectator,
            _ => return None,
        })
    }

    pub fn is_hardcore(&self) -> bool {
        let data = self.data();
        let since_26 = data.compound("difficulty_settings");
        data.is_on("hardcore") || since_26.is_some_and(|settings| settings.is_on("hardcore"))
    }

    pub fn difficulty(&self) -> Option<Difficulty> {
        let since_26 = self.data().compound("difficulty_settings");
        if let Some(name) = since_26.and_then(|settings| settings.text("difficulty")) {
            return Some(match &name[..] {
                "peaceful" => Difficulty::Peaceful,
                "easy" => Difficulty::Easy,
                "normal" => Difficulty::Normal,
                "hard" => Difficulty::Hard,
                _ => return None,
            });
        }
        Some(match self.data().number("Difficulty")? {
            0 => Difficulty::Peaceful,
            1 => Difficulty::Easy,
            2 => Difficulty::Normal,
            3 => Difficulty::Hard,
            _ => return None,
        })
    }

    pub fn last_played(&self) -> Option<DateTime<Utc>> {
        let played = self.data().number("LastPlayed")?;
        DateTime::from_timestamp_millis(played).filter(|played| played.timestamp() > 0)
    }

    pub fn version(&self) -> Option<String> {
        self.data().compound("Version")?.text("Name")
    }

    pub fn seed(&self) -> Option<i64> {
        let data = self.data();
        let since_1_16 = data.compound("WorldGenSettings");
        since_1_16
            .and_then(|settings| settings.number("seed"))
            .or_else(|| data.number("RandomSeed"))
    }

    /// The data packs that were turned off in the game, such as `file/a.zip`.
    pub fn disabled_data_packs(&self) -> Vec<String> {
        let packs = self.data().compound(DATA_PACKS);
        let disabled = packs.map_or(&[][..], |packs| packs.list(DISABLED));
        disabled.iter().filter_map(Tag::text).collect()
    }

    fn data_packs_mut(&mut self, list: &str) -> Option<&mut List> {
        let data = self.0.root.compound_mut(DATA)?;
        data.compound_mut(DATA_PACKS)?.list_mut(list)
    }

    /// Has the game load the data pack `id` the next time it finds it. Returns
    /// whether that needed a change.
    pub fn forget_disabled(&mut self, id: &str) -> bool {
        let Some(List { values, .. }) = self.data_packs_mut(DISABLED) else {
            return false;
        };
        let before = values.len();
        values.retain(|value| value.text().as_deref() != Some(id));
        values.len() != before
    }

    /// Gives the data pack `old` the name `new` in its place among the others.
    /// Returns whether the game knew it.
    pub fn rename_data_pack(&mut self, old: &str, new: &str) -> bool {
        let mut has_changed = false;
        for list in ["Enabled", DISABLED] {
            let values = self.data_packs_mut(list).map(|list| &mut list.values);
            for value in values.into_iter().flatten() {
                if value.text().as_deref() == Some(old) {
                    *value = Tag::string(new);
                    has_changed = true;
                }
            }
        }
        has_changed
    }

    #[cfg(test)]
    pub fn set_data_packs(&mut self, packs: Compound) {
        let data = self.0.root.compound_mut(DATA).unwrap();
        data.set(DATA_PACKS, Tag::Compound(packs));
    }
}

/// The seed as Minecraft has it since 26.1, in a file of its own.
pub fn separate_seed(world: &Path) -> Option<i64> {
    let path = world.join("data/minecraft/world_gen_settings.dat");
    let settings = Nbt::open(&path).ok()?;
    settings.root.compound("data")?.number("seed")
}

#[cfg(test)]
mod tests {
    use super::super::tests::write_level;
    use super::*;

    #[test]
    fn a_world_of_26_1_says_it_elsewhere() {
        let world = tempfile::tempdir().unwrap();
        let mut data = Compound::default();
        let mut settings = Compound::default();
        settings.set("difficulty", Tag::string("easy"));
        settings.set("hardcore", Tag::Byte(1));
        data.set("difficulty_settings", Tag::Compound(settings));
        write_level(world.path(), data);
        let level = Level::open(world.path()).unwrap();
        assert_eq!(level.difficulty(), Some(Difficulty::Easy));
        assert!(level.is_hardcore());
        assert_eq!((level.seed(), level.name()), (None, None));
        assert_eq!(separate_seed(world.path()), None);

        let mut settings = Nbt::new();
        let mut data = Compound::default();
        data.set("seed", Tag::Long(7));
        settings.root.set("data", Tag::Compound(data));
        let folder = world.path().join("data/minecraft");
        std::fs::create_dir_all(&folder).unwrap();
        settings
            .save(&folder.join("world_gen_settings.dat"))
            .unwrap();
        assert_eq!(separate_seed(world.path()), Some(7));
    }

    #[test]
    fn a_level_without_data_is_none() {
        let world = tempfile::tempdir().unwrap();
        Nbt::new().save(&world.path().join(LEVEL)).unwrap();
        let error = Level::open(world.path()).err().unwrap();
        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorWorldUnreadable"
        );
    }
}
