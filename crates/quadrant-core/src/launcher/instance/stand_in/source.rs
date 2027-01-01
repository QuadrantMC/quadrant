//! What the game of a search is copied from, and what of it is left out.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

use super::super::Instance;
use crate::{
    Result,
    error::ErrorCode,
    export_parts::{is_about_the_past, is_of_a_crash},
    fs::{folders::is_partial, tree::Tree},
    game_dir::{GameDir, placed},
    launcher::broken_mod::Suspect,
    models::{ContentKind, ModLoader},
    modpacks::needs::PackNeeds,
    on_off::read_name,
    pack_dir::{PackDir, SYNC_INFO},
};

/// What Quadrant keeps in a modpack's folder about it, such as how it was.
const OF_QUADRANT: &str = ".quadrant";

/// What mods keep about worlds outside of these, often with many GB, and what
/// only tells of the past.
const ABOUT_WORLDS: [&str; 17] = [
    "saves",
    "backups",
    "screenshots",
    "schematics",
    "recordings",
    "replay_recordings",
    "replay_videos",
    "flashback",
    "simplebackups",
    "Distant_Horizons_server_data",
    ".bobby",
    ".voxy",
    "journeymap/data",
    "xaero",
    "XaeroWorldMap",
    "XaeroWaypoints",
    "voxelmap",
];

/// The folder that an instance has its mods from.
pub(super) struct Source {
    /// The one that is applied. Without one the mods are the instance's own.
    pub pack: Option<PackDir>,
    pub folder: PathBuf,
    loader: ModLoader,
}

impl Source {
    pub fn of(instance: &Instance, game: &GameDir, mc_folder: &Path) -> Result<Self> {
        let pack = game.applied_pack(mc_folder);
        let pack = pack.map(|pack| PackDir::open(mc_folder, &pack));
        let folder = game.root().join("mods");
        if folder.is_symlink() && !folder.is_dir() {
            return Err(ErrorCode::InstanceModpackMissing.into());
        }
        Ok(Self {
            pack: pack.transpose()?,
            folder,
            loader: (instance.loader.as_ref()).map_or(ModLoader::Unknown, |loader| loader.kind),
        })
    }

    pub fn needs(&self) -> Result<PackNeeds> {
        match &self.pack {
            Some(pack) => PackNeeds::read_now(pack),
            None if !self.folder.is_dir() => Err(ErrorCode::NoModsOn.into()),
            None => PackNeeds::of_folder(&self.folder, self.loader, &[]),
        }
    }

    /// The mods that are on, whose files `to` gets, and the files of those that it
    /// doesn't get, because they are in subfolders. Only some loaders look there,
    /// and nothing else here knows of them.
    pub fn copy(&self, to: &Path) -> Result<(Vec<Suspect>, Vec<String>)> {
        let _lock = self.pack.as_ref().map(PackDir::lock).transpose()?;
        let linked = self.needs()?.linked();
        let suspects: Vec<_> = linked.into_iter().map(Suspect::from).collect();
        if suspects.is_empty() {
            return Err(ErrorCode::NoModsOn.into());
        }
        let left_out = RefCell::new(Vec::new());
        let skip = |path: &Path| {
            if is_no_mod(path) {
                return true;
            }
            let is_deep = is_in_subfolder(path);
            if is_deep {
                let path = path.to_string_lossy().into_owned();
                left_out.borrow_mut().push(path);
            }
            is_deep
        };
        Tree::followed(&self.folder, &skip).copy(to, &mut |_| Ok(()))?;
        match suspects.iter().all(|it| to.join(&it.file).is_file()) {
            true => Ok((suspects, left_out.into_inner())),
            false => Err(ErrorCode::ModFileMissing.into()),
        }
    }

    pub fn size(&self) -> Result<u64> {
        if !self.folder.is_dir() {
            return Ok(0);
        }
        let skip = |path: &Path| is_no_mod(path) || is_in_subfolder(path);
        Tree::followed(&self.folder, &skip).size(&mut |_| Ok(()))
    }
}

/// Whether `path` of a folder with mods is nothing that a game loads from there.
fn is_no_mod(path: &Path) -> bool {
    let name = path.to_string_lossy();
    !read_name(&name).1
        || name == SYNC_INFO
        || name.starts_with(OF_QUADRANT)
        || is_partial(&name)
        || ContentKind::ALL.iter().any(|kind| kind.folder() == name)
}

fn is_in_subfolder(path: &Path) -> bool {
    let is_jar = path
        .extension()
        .is_some_and(|it| it.eq_ignore_ascii_case("jar"));
    is_jar && path.components().count() > 1
}

/// Copies all of the game folder that the game of a search gets, apart from its
/// mods and worlds.
pub(super) fn copy_game(game: &GameDir, to: &Path) -> Result<()> {
    of_game(game).copy(to, &mut |_| Ok(()))
}

pub(super) fn size_of_game(game: &GameDir) -> Result<u64> {
    of_game(game).size(&mut |_| Ok(()))
}

fn of_game(game: &GameDir) -> Tree<'_> {
    Tree::followed(game.root(), &is_left_out)
}

/// Whether the game of a search goes without `path` of the game's folder.
fn is_left_out(path: &Path) -> bool {
    let name = path.to_string_lossy();
    is_about_the_past(path)
        || ABOUT_WORLDS.iter().any(|it| path == Path::new(it))
        || name == "mods"
        || name.starts_with("mods-backup-")
        || name == placed::FILE
        || is_of_a_crash(&name)
        || is_partial(&name)
}
