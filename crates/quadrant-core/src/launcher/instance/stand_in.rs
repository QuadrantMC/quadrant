//! The temporary instance that a search for a broken mod is played in. Worlds
//! lose what the mods that are off put into them, so it has none of the
//! user's, or a copy of one that is made anew for each round. It has its own
//! copies of everything else too, and no link leads out of it: the instance that
//! it stands in for, and its modpack, can't change by what happens here.
//!
//! It isn't among [`InstanceList::instances`](super::InstanceList), counts no
//! time, and is erased when the search is over.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use super::{Instance, Instances};
use crate::{
    Result,
    error::ErrorCode,
    export_parts::{is_about_the_past, is_of_a_crash},
    fs::{
        folders::is_partial,
        tree::{Links, Tree},
        write_file_atomically,
    },
    game_dir::{GameDir, placed},
    launcher::{
        broken_mod::{Rounds, Suspect},
        worlds::changes,
    },
    models::{ContentKind, ModLoader, QuickPlay, WhilePlaying},
    modpacks::{items::PackItem, needs::PackNeeds},
    on_off::{read_name, switch_file},
    pack_dir::{PackDir, SYNC_INFO, history},
};

/// In its folder, how far the search is.
const FILE: &str = "search.json";
/// The version of that file. One of another version is no search.
const FORMAT: u32 = 1;
/// In its folder, a game folder with nothing but the chosen world, as it was.
const KEPT: &str = "kept";
pub(super) const NAME: &str = "mod-search";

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

/// A search as it is kept beside the game that it is played in.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModSearch {
    format: u32,
    /// The modpack whose mods these are, or `None` for the instance's own.
    pub modpack: Option<String>,
    /// The folder of the world that is played in, of which there is a copy.
    pub world: Option<String>,
    pub rounds: Rounds,
}

impl Instance {
    /// The instance whose mods are searched in this one, which is a temporary
    /// one then.
    pub fn stands_in_for(&self) -> Option<&str> {
        self.stands_in_for.as_deref()
    }

    /// Makes it a copy of itself to search in.
    fn into_stand_in(mut self) -> Self {
        self.stands_in_for = Some(std::mem::take(&mut self.id));
        self.bound_modpacks.clear();
        self.set_copy_of(None);
        let options = &mut self.options;
        // The user's commands can do things to the instance they are written
        // for, and nobody wants the app to close in the middle of a search.
        options.pre_launch = Some(String::new());
        options.post_exit = Some(String::new());
        options.while_playing = Some(WhilePlaying::default());
        options.open_log = Some(false);
        options.quick_play = None;
        self
    }
}

/// The folder that an instance has its mods from.
struct Source {
    /// The one that is applied. Without one the mods are the instance's own.
    pack: Option<PackDir>,
    folder: PathBuf,
    loader: ModLoader,
}

impl Source {
    fn of(instance: &Instance, game: &GameDir, mc_folder: &Path) -> Result<Self> {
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

    fn needs(&self) -> Result<PackNeeds> {
        match &self.pack {
            Some(pack) => PackNeeds::read_now(pack),
            None if !self.folder.is_dir() => Err(ErrorCode::NoModsOn.into()),
            None => PackNeeds::of_folder(&self.folder, self.loader, &[]),
        }
    }

    /// The mods that are on, whose files `to` gets.
    fn copy(&self, to: &Path) -> Result<Vec<Suspect>> {
        let _lock = self.pack.as_ref().map(PackDir::lock).transpose()?;
        let linked = self.needs()?.linked();
        let suspects: Vec<_> = linked.into_iter().map(Suspect::from).collect();
        if suspects.is_empty() {
            return Err(ErrorCode::NoModsOn.into());
        }
        let is_left_out = |path: &Path| {
            let name = path.to_string_lossy();
            !read_name(&name).1
                || name == SYNC_INFO
                || name == history::FOLDER
                || is_partial(&name)
                || ContentKind::ALL.iter().any(|kind| kind.folder() == name)
        };
        copy_all(&self.folder, to, &is_left_out)?;
        match suspects.iter().all(|it| to.join(&it.file).is_file()) {
            true => Ok(suspects),
            false => Err(ErrorCode::ModFileMissing.into()),
        }
    }
}

/// Copies what links lead to, and not the links.
fn copy_all(from: &Path, to: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<()> {
    let tree = Tree {
        root: from,
        skip,
        never: &[],
        links: Links::Followed,
        is_lenient: false,
    };
    tree.copy(to, &mut |_| Ok(()))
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

impl Instances {
    /// Makes a temporary instance to search the mods of the instance `id` in,
    /// with a copy of `world` if there is one. This can take a while. Whoever
    /// calls it sees to it that its game doesn't run and that there is only one.
    pub fn start_search(
        &self,
        id: &str,
        mc_folder: &Path,
        world: Option<&str>,
    ) -> Result<Instance> {
        let (instance, game) = (self.get(id)?, self.game_dir(id)?);
        let source = Source::of(&instance, &game, mc_folder)?;
        let partial = self.lock()?.hidden_folder()?;
        let copy = GameDir::instance(&partial.folder);
        // First, as it says whether there is anything to search.
        std::fs::create_dir_all(copy.root())?;
        let suspects = source.copy(&copy.root().join("mods"))?;
        copy_all(game.root(), copy.root(), &is_left_out)?;
        let kept = partial.folder.join(KEPT);
        let copied = world.map(|world| changes::copy_without_links(game.root(), world, &kept));
        let world = copied.transpose()?;

        let mut stand_in = instance.into_stand_in();
        stand_in.options.quick_play = (world.clone()).map(|folder| QuickPlay::World { folder });
        let search = ModSearch {
            format: FORMAT,
            modpack: source.pack.map(|pack| pack.name().to_string()),
            world,
            rounds: Rounds::new(suspects.into()),
        };
        write(&partial.folder, &search)?;
        let stand_in = self.take_in(partial, stand_in)?;
        log::info!("Searching the mods of {id:?} in {:?}", stand_in.id());
        Ok(stand_in)
    }

    /// The search that is played in the temporary instance `id`.
    pub fn search_in(&self, id: &str) -> Result<ModSearch> {
        let text = std::fs::read(self.folder(id)?.join(FILE))?;
        let search: ModSearch =
            serde_json::from_slice(&text).context(ErrorCode::InstanceUnreadable)?;
        match search.format {
            FORMAT => Ok(search),
            _ => Err(ErrorCode::InstanceUnreadable.into()),
        }
    }

    /// Goes on with a search, unless `change` fails. Only for whoever keeps
    /// others away from the instance.
    pub fn go_on_searching(
        &self,
        id: &str,
        change: impl FnOnce(&mut Rounds) -> Result<()>,
    ) -> Result<ModSearch> {
        let _lock = self.lock()?;
        let mut search = self.search_in(id)?;
        change(&mut search.rounds)?;
        write(&self.folder(id)?, &search)?;
        Ok(search)
    }

    /// Has the searches among the mods of `modpack` know that it is called `to`
    /// now.
    pub fn follow_searches(&self, modpack: &str, to: &str) -> Result<()> {
        if !self.root()?.is_dir() {
            return Ok(());
        }
        for stand_in in self.list()?.stand_ins {
            let _lock = self.lock()?;
            let mut search = self.search_in(stand_in.id())?;
            if search.modpack.as_deref() == Some(modpack) {
                search.modpack = Some(to.to_string());
                write(&self.folder(stand_in.id())?, &search)?;
            }
        }
        Ok(())
    }

    /// Gives the game of a search the mods of the next round, and its world as it
    /// was at first.
    pub fn prepare_round(&self, id: &str) -> Result<()> {
        let search = self.search_in(id)?;
        let of_round = search.rounds.search();
        let round = of_round.round().ok_or(ErrorCode::InvalidRequest)?;
        let (folder, game) = (self.folder(id)?, self.game_dir(id)?);
        let mods = game.root().join("mods");
        for (place, suspect) in of_round.suspects().iter().enumerate() {
            switch_file(&mods, &suspect.file, round.on.contains(&place))
                .with_context(|| suspect.file.clone())
                .context(ErrorCode::ModFileMissing)?;
        }
        let Some(world) = &search.world else {
            return Ok(());
        };
        match std::fs::remove_dir_all(game.root().join("saves")) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        changes::copy(&folder.join(KEPT), world, game.root(), None)?;
        Ok(())
    }

    /// Turns mods of an instance without a modpack off, with those that need
    /// them. Returns the names of all.
    pub fn turn_off_own_mods(
        &self,
        id: &str,
        mc_folder: &Path,
        items: &[PackItem],
    ) -> Result<Vec<String>> {
        let source = Source::of(&self.get(id)?, &self.game_dir(id)?, mc_folder)?;
        if source.pack.is_some() {
            return Err(ErrorCode::InvalidRequest.into());
        }
        let needs = source.needs()?;
        let needing = needs.needing(items).into_iter().map(|it| it.item);
        let mut names = Vec::new();
        for item in items.iter().cloned().chain(needing) {
            let jar = needs.jar_of(&item).ok_or(ErrorCode::ModMissing)?;
            let file = jar.path.file_name().unwrap_or_default();
            switch_file(&source.folder, &file.to_string_lossy(), false)?;
            names.push(jar.name.to_string());
        }
        Ok(names)
    }
}

fn write(folder: &Path, search: &ModSearch) -> Result<()> {
    let text = serde_json::to_vec_pretty(search)?;
    Ok(write_file_atomically(folder.join(FILE), text)?)
}

#[cfg(test)]
mod tests;
