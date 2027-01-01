//! Copies of what another launcher plays: an instance of Prism Launcher
//! ([`from_prism`](super::from_prism)) or a profile of Minecraft Launcher
//! ([`from_minecraft`](super::from_minecraft)).
//!
//! A copy has the game folder, the Minecraft version, the loader in the version
//! it has now, and of the options only the memory and the window's size.
//! Arguments, variables and commands stay behind, since an instance runs those
//! as they are and somebody else may have made the original.

use std::{
    fmt,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};

use super::{Instance, InstanceLoader, Instances, MAX_NAME, NewInstance};
use crate::{
    Result,
    error::ErrorCode,
    export_parts::is_about_the_past,
    fs::tree::{Links, Tree},
    game_dir::{GameDir, placed},
    launcher::options::InstanceOptions,
};

/// What a launcher calls one of its own games.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GameId {
    /// The name of an instance's folder.
    Prism(String),
    /// The key of a profile.
    Minecraft(String),
}

impl GameId {
    /// What the launcher itself calls it.
    pub fn name(&self) -> &str {
        match self {
            Self::Prism(name) | Self::Minecraft(name) => name,
        }
    }

    fn launcher(&self) -> &'static str {
        match self {
            Self::Prism(_) => "Prism Launcher",
            Self::Minecraft(_) => "Minecraft Launcher",
        }
    }
}

/// Unlike any other's, whichever launcher that is of.
impl fmt::Display for GameId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Prism(name) => write!(f, "prism-{name}"),
            Self::Minecraft(name) => write!(f, "minecraft-{name}"),
        }
    }
}

/// A game of another launcher as a copy would be.
#[derive(Debug, Clone, PartialEq)]
pub struct OtherGame {
    /// `None` for one that isn't among the launcher's own, which somebody else
    /// may have made.
    pub(super) source: Option<GameId>,
    pub name: String,
    /// Without one it can't be copied.
    pub minecraft_version: Option<String>,
    pub loader: Option<InstanceLoader>,
    /// The modpack of Quadrant that is applied to it, and would be to the copy.
    pub modpack: Option<String>,
    /// Whether its game has more parts than Quadrant can install, such as a jar
    /// mod, which the copy would lack.
    pub loses_parts: bool,
    /// The name of a game that was played later in the same folder. A copy of
    /// both has the worlds twice.
    pub sharing_with: Option<String>,
    pub(super) files: GameFiles,
    pub(super) options: InstanceOptions,
    pub(super) last_played: Option<DateTime<Utc>>,
    pub(super) seconds_played: u64,
}

/// The folder a game runs in.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct GameFiles {
    pub root: PathBuf,
    /// What is in there but isn't the game's.
    pub left_out: Vec<PathBuf>,
    /// What isn't copied from anywhere, even if a link leads there.
    pub never: Vec<PathBuf>,
    /// The copy shall do without this folder, so links to there are followed.
    pub without: PathBuf,
    /// Why nothing of it may be copied.
    pub refused: Option<ErrorCode>,
}

impl OtherGame {
    /// The same for a folder that isn't the launcher's.
    pub fn from_elsewhere(self) -> Self {
        Self {
            source: None,
            ..self
        }
    }

    pub fn source(&self) -> Option<&GameId> {
        self.source.as_ref()
    }

    /// Why it can't be copied, if it can't.
    pub fn obstacle(&self) -> Option<ErrorCode> {
        let has_version = self.minecraft_version.is_some();
        let version = (!has_version).then_some(ErrorCode::GameVersionMissing);
        version.or(self.files.refused)
    }

    /// How many bytes a copy takes. `counted` hears of each file, and ends it by
    /// failing. This can take a while.
    pub fn size(&self, counted: &mut dyn FnMut(u64) -> Result<()>) -> Result<u64> {
        self.with_tree(|tree| tree.map_or(Ok(0), |tree| tree.size(counted)))
    }

    /// Hands `then` what is copied, unless the game never ran.
    fn with_tree<T>(&self, then: impl FnOnce(Option<&Tree>) -> Result<T>) -> Result<T> {
        let is_elsewhere = self.source.is_none();
        let files = &self.files;
        if let Some(refused) = files.refused {
            return Err(refused.into());
        }
        // What was unpacked could have anything of the user's copied.
        if is_elsewhere && files.root.is_symlink() {
            return Err(ErrorCode::PrismInstanceUnreadable.into());
        }
        let tree = Tree {
            root: &files.root,
            // Somebody else's record says nothing of this computer's modpacks.
            skip: &|path| {
                is_about_the_past(path)
                    || files.left_out.iter().any(|other| other == path)
                    || is_elsewhere && path == Path::new(placed::FILE)
            },
            // A modpack stays applied even if it is in there.
            links: if is_elsewhere {
                Links::Inside
            } else {
                Links::Without {
                    folder: &files.without,
                    but: self.modpack.as_ref().map(|_| Path::new("mods")),
                }
            },
            never: &files.never,
            is_lenient: false,
        };
        then(files.root.is_dir().then_some(&tree))
    }

    pub(super) fn new_instance(&self) -> Result<NewInstance> {
        let name = self
            .name
            .chars()
            .filter(|character| !character.is_control());
        let name: String = name.take(MAX_NAME).collect();
        Ok(NewInstance {
            name: if name.trim().is_empty() {
                let launcher = self.source.as_ref().map(GameId::launcher);
                launcher.unwrap_or("Minecraft").to_string()
            } else {
                name
            },
            minecraft_version: self
                .minecraft_version
                .clone()
                .ok_or(ErrorCode::GameVersionMissing)?,
            loader: self.loader.clone(),
            options: self.options.clone(),
        })
    }
}

impl Instance {
    /// The other launcher's game that it is a copy of.
    pub fn copy_of(&self) -> Option<GameId> {
        let of_prism = self.prism_instance.clone().map(GameId::Prism);
        of_prism.or_else(|| self.minecraft_profile.clone().map(GameId::Minecraft))
    }

    pub(super) fn set_copy_of(&mut self, source: Option<GameId>) {
        (self.prism_instance, self.minecraft_profile) = match source {
            None => (None, None),
            Some(GameId::Prism(id)) => (Some(id), None),
            Some(GameId::Minecraft(id)) => (None, Some(id)),
        };
    }
}

impl Instances {
    /// Makes an instance that is a copy of `game`, which stays as it is.
    /// `copied` hears of the size of each file that was copied, and gives the
    /// import up by failing. This can take a while.
    pub fn import(
        &self,
        game: &OtherGame,
        copied: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<Instance> {
        let mut instance = Instance::new(game.new_instance()?)?;
        instance.set_copy_of(game.source.clone());
        instance.last_played = game.last_played;
        instance.seconds_played = game.seconds_played;

        let partial = self.lock()?.hidden_folder()?;
        let to = GameDir::instance(&partial.folder);
        std::fs::create_dir_all(to.root())?;
        game.with_tree(|tree| tree.map_or(Ok(()), |tree| tree.copy(to.root(), copied)))?;
        self.take_in(partial, instance)
    }
}
