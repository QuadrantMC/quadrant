//! The temporary instance that a search for a broken mod is played in. Worlds
//! lose what the mods that are off put into them, so it has none of the
//! user's, or a copy of one that is made anew for each round. It has its own
//! copies of everything else too, and no link leads out of it: the instance that
//! it stands in for, and its modpack, can't change by what happens here.
//!
//! It isn't among [`InstanceList::instances`](super::InstanceList), counts no
//! time, and is erased when the search is over.

use std::{io::ErrorKind, path::Path};

use anyhow::Context as _;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use self::source::{Source, copy_game, size_of_game};
use super::{Instance, Instances, moving::SPARE};
use crate::{
    Result,
    error::ErrorCode,
    fs::{folders::free_space, write_file_atomically},
    game_dir::GameDir,
    launcher::{
        broken_mod::{Crash, Rounds},
        worlds::changes,
    },
    models::QuickPlay,
    modpacks::items::PackItem,
    on_off::switch_file,
};

mod source;

/// In its folder, how far the search is.
const FILE: &str = "search.json";
/// The version of that file. One of another version is no search.
const FORMAT: u32 = 1;
/// In its folder, a game folder with nothing but the chosen world, as it was.
const KEPT: &str = "kept";
pub(super) const NAME: &str = "mod-search";

/// A search as it is kept beside the game that it is played in.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModSearch {
    format: u32,
    /// The modpack whose mods these are, or `None` for the instance's own.
    pub modpack: Option<String>,
    /// The folder of the world that is played in, of which there is a copy.
    pub world: Option<String>,
    /// The files of the mods that no round has, as they are in subfolders.
    #[serde(default)]
    pub left_out: Vec<String>,
    /// When the last game began whose end was noted.
    #[serde(default)]
    noted: Option<DateTime<Utc>>,
    pub rounds: Rounds,
}

/// What a search takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchSize {
    pub bytes: u64,
    /// What is left on the drive, where the system says it.
    pub free: Option<u64>,
}

impl SearchSize {
    pub fn fits(&self) -> bool {
        self.free
            .is_none_or(|free| free >= self.bytes.saturating_add(SPARE))
    }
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
        // for.
        options.pre_launch = Some(String::new());
        options.post_exit = Some(String::new());
        options.open_log = Some(false);
        options.quick_play = None;
        self
    }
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
        let size = self.size_of_search(&source, &game, world)?;
        if !size.fits() {
            return Err(ErrorCode::DiskFull.into());
        }
        let partial = self.lock()?.hidden_folder()?;
        let copy = GameDir::instance(&partial.folder);
        // First, as it says whether there is anything to search.
        std::fs::create_dir_all(copy.root())?;
        let (suspects, left_out) = source.copy(&copy.root().join("mods"))?;
        copy_game(&game, copy.root())?;
        let kept = partial.folder.join(KEPT);
        let copied = world.map(|world| changes::copy_without_links(game.root(), world, &kept));
        let world = copied.transpose()?;

        let mut stand_in = instance.into_stand_in();
        stand_in.options.quick_play = (world.clone()).map(|folder| QuickPlay::World { folder });
        let search = ModSearch {
            format: FORMAT,
            modpack: source.pack.map(|pack| pack.name().to_string()),
            world,
            left_out,
            noted: None,
            rounds: Rounds::new(suspects.into()),
        };
        write(&partial.folder, &search)?;
        let stand_in = self.take_in(partial, stand_in)?;
        log::info!("Searching the mods of {id:?} in {:?}", stand_in.id());
        Ok(stand_in)
    }

    /// Reads how much [`Self::start_search`] would copy.
    pub fn search_size(
        &self,
        id: &str,
        mc_folder: &Path,
        world: Option<&str>,
    ) -> Result<SearchSize> {
        let (instance, game) = (self.get(id)?, self.game_dir(id)?);
        let source = Source::of(&instance, &game, mc_folder)?;
        self.size_of_search(&source, &game, world)
    }

    fn size_of_search(
        &self,
        source: &Source,
        game: &GameDir,
        world: Option<&str>,
    ) -> Result<SearchSize> {
        let world = world.map(|world| changes::size_without_links(game.root(), world));
        // As it was at first, and the one that is played in.
        let worlds = 2 * world.transpose()?.unwrap_or(0);
        Ok(SearchSize {
            bytes: source.size()? + size_of_game(game)? + worlds,
            free: free_space(&self.root()?).ok(),
        })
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
        self.change_search(id, |search| change(&mut search.rounds))
    }

    /// Notes that the game which began at `started` is over, with this crash if it
    /// was one. Once for each game, however often that is found out.
    pub fn end_round(&self, id: &str, started: DateTime<Utc>, crash: Option<Crash>) -> Result<()> {
        self.change_search(id, |search| {
            if search.noted.replace(started) != Some(started) {
                search.rounds.ended(crash);
            }
            Ok(())
        })?;
        Ok(())
    }

    fn change_search(
        &self,
        id: &str,
        change: impl FnOnce(&mut ModSearch) -> Result<()>,
    ) -> Result<ModSearch> {
        let _lock = self.lock()?;
        let mut search = self.search_in(id)?;
        change(&mut search)?;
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
            let id = stand_in.id();
            let followed = self.change_search(id, |search| {
                if search.modpack.as_deref() == Some(modpack) {
                    search.modpack = Some(to.to_string());
                }
                Ok(())
            });
            if let Err(error) = followed {
                log::warn!("The search in {id:?} doesn't follow its modpack: {error:#}");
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
        // One that was made in an earlier round has lost what other mods put there.
        match std::fs::remove_dir_all(game.root().join("saves")) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        if let Some(world) = &search.world {
            changes::copy(&folder.join(KEPT), world, game.root(), None)?;
        }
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
