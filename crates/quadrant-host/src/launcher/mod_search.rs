//! Searching for the mod that breaks an instance, by playing with some of its
//! mods at a time.
//!
//! The games are those of a temporary instance that [`Launcher::start_search`]
//! makes and [`Launcher::end_search`] erases. [`Launcher::play`] with its id
//! plays the next round, and [`Launcher::stop`] and the log work with it too. A
//! round is over when its game ends, whichever process sees that, so a search
//! goes on where it was after Quadrant was closed. It waits for an answer then,
//! unless the game crashed as it did at first and said why. What was found can be looked at,
//! and the last answer taken back, until the search is ended.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use quadrant_core::{
    Result,
    error::ErrorCode,
    launcher::{
        broken_mod::{Answer, Crash, Rounds, Suspect, Verdict},
        instance::{Instance, InstanceList, Instances, ModSearch, SearchSize},
        repair::{Game, Repair},
    },
    on_off::find_file,
};

use super::{InstanceState, Launcher, Stop, slot::try_lock};
use crate::{QuadrantHost, pack_repairs::Repaired};

/// A search as a frontend shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchInfo {
    /// The id of the instance with the problem.
    pub of: String,
    /// The id of the temporary one, for [`Launcher::play`].
    pub stand_in: String,
    pub search: ModSearch,
    pub state: InstanceState,
    /// Those of [`Verdict::OneOf`] that the instance doesn't have any more as
    /// they were searched, by their places.
    pub changed: BTreeMap<usize, SuspectNow>,
}

/// What became of a mod since the search began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuspectNow {
    Off,
    /// It has another version, or is deleted.
    Gone,
}

impl Launcher {
    /// Begins to search the instance `id`, with a copy of `world` to play in.
    /// This copies most of its game folder, which can take a while. Fails with
    /// `NoModsOn` if there is nothing to search, and with `DiskFull` before it
    /// copies anything.
    pub async fn start_search(&self, id: &str, world: Option<String>) -> Result<SearchInfo> {
        self.require_quadrant_id()?;
        // Before looking, as another Quadrant can begin one too.
        let slot = self.claim(id).await?;
        if self.search_of(id)?.is_some() {
            return Err(ErrorCode::InvalidRequest.into());
        }
        // There can be one that can't be read.
        self.end_search(id).await?;
        let mc_folder = self.inner.config.minecraft_folder()?;
        let instances = self.inner.instances.clone();
        let of = id.to_string();
        let started = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            instances.start_search(&of, &mc_folder, world.as_deref())
        });
        self.describe_search(&started.await??)
    }

    /// What [`Self::start_search`] would take. This reads the size of every file.
    pub async fn search_size(&self, id: &str, world: Option<String>) -> Result<SearchSize> {
        let mc_folder = self.inner.config.minecraft_folder()?;
        let (instances, id) = (self.inner.instances.clone(), id.to_string());
        let size = tokio::task::spawn_blocking(move || {
            instances.search_size(&id, &mc_folder, world.as_deref())
        });
        size.await?
    }

    /// The search among the mods of the instance `id`, if there is one.
    pub fn search_of(&self, id: &str) -> Result<Option<SearchInfo>> {
        let list = self.inner.instances.list()?;
        let mut searches = self.searches(&list).into_iter();
        Ok(searches.find(|search| search.of == id))
    }

    /// Those of instances that are there.
    pub(super) fn searches(&self, list: &InstanceList) -> Vec<SearchInfo> {
        let is_there = |it: &&Instance| !is_lost(it, list);
        let described = list.stand_ins.iter().filter(is_there).map(|stand_in| {
            self.describe_search(stand_in)
                .inspect_err(|error| log::warn!("Can't read {:?}: {error:#}", stand_in.id()))
        });
        described.flatten().collect()
    }

    fn describe_search(&self, stand_in: &Instance) -> Result<SearchInfo> {
        let id = stand_in.id().to_string();
        let of = stand_in.stands_in_for().unwrap_or_default().to_string();
        // First, since it can note the end of a game.
        let state = self.state(&id)?;
        let search = self.inner.instances.search_in(&id)?;
        Ok(SearchInfo {
            changed: self.changed_since(&of, &search)?,
            of,
            search,
            state,
            stand_in: id,
        })
    }

    fn changed_since(&self, of: &str, search: &ModSearch) -> Result<BTreeMap<usize, SuspectNow>> {
        let search = search.rounds.search();
        let Some(Verdict::OneOf { mods, .. }) = search.verdict() else {
            return Ok(BTreeMap::new());
        };
        let folder = self.game_folder(of)?.join("mods");
        let changed = mods.iter().filter_map(|place| {
            let file = &search.suspects().get(*place)?.file;
            match find_file(&folder, file) {
                Some(file) if file.is_on => None,
                Some(_) => Some((*place, SuspectNow::Off)),
                None => Some((*place, SuspectNow::Gone)),
            }
        });
        Ok(changed.collect())
    }

    fn needed_search(&self, id: &str) -> Result<SearchInfo> {
        let search = self.search_of(id)?;
        search.ok_or_else(|| ErrorCode::InvalidRequest.into())
    }

    /// Says whether the problem was there in the last game of the search among
    /// the mods of `id`.
    pub async fn answer_round(&self, id: &str, answer: Answer) -> Result<SearchInfo> {
        self.go_on(id, |rounds| rounds.answer(answer)).await
    }

    /// Takes the last answer back, also one that a crash gave.
    pub async fn undo_answer(&self, id: &str) -> Result<SearchInfo> {
        self.go_on(id, Rounds::undo).await
    }

    async fn go_on(
        &self,
        id: &str,
        change: impl FnOnce(&mut Rounds) -> Result<()>,
    ) -> Result<SearchInfo> {
        let mut info = self.needed_search(id)?;
        let _slot = self.claim(&info.stand_in).await?;
        let instances = &self.inner.instances;
        info.search = instances.go_on_searching(&info.stand_in, change)?;
        info.changed = self.changed_since(&info.of, &info.search)?;
        Ok(info)
    }

    /// Ends the search among the mods of `id`, with its game if that runs, and
    /// erases all that it took. There being none is no error.
    pub async fn end_search(&self, id: &str) -> Result<()> {
        // One whose file can't be read has to go too.
        let list = self.inner.instances.list()?;
        for stand_in in list.stand_ins {
            if stand_in.stands_in_for() == Some(id) {
                // There is no world to save.
                self.stop(stand_in.id(), Stop::ByForce).await?;
                // It has no search of its own, and this would never end.
                Box::pin(self.erase(stand_in.id())).await?;
            }
        }
        Ok(())
    }

    /// Ends the search among the mods of `id` after something was done about what
    /// it found, unless there are others that it can be.
    async fn end_search_if_sure(&self, id: &str) {
        let search = self.search_of(id).ok().flatten();
        let goes_on = search.is_some_and(|it| {
            let verdict = it.search.rounds.search().verdict();
            matches!(verdict, Some(Verdict::OneOf { .. }))
        });
        if !goes_on {
            self.try_to_end_search(id).await;
        }
    }

    /// [`Self::end_search`] after something that is done either way.
    pub(super) async fn try_to_end_search(&self, id: &str) {
        if let Err(error) = self.end_search(id).await {
            log::warn!("The search among the mods of {id:?} is still there: {error:#}");
        }
    }

    /// Gives the game of a search the mods of its round.
    pub(super) async fn prepare_round(&self, instance: &Instance) -> Result<()> {
        if instance.stands_in_for().is_none() {
            return Ok(());
        }
        let (instances, id) = (self.inner.instances.clone(), instance.id().to_string());
        tokio::task::spawn_blocking(move || instances.prepare_round(&id)).await?
    }

    /// Notes that the game of `id` that began at `started` is over, if that is the
    /// one of a search. Only for whoever has the instance.
    pub(super) fn round_ended(&self, id: &str, started: DateTime<Utc>, has_crashed: bool) {
        let instances = &self.inner.instances;
        let is_search = instances
            .get(id)
            .is_ok_and(|it| it.stands_in_for().is_some());
        if !is_search {
            return;
        }
        let crash = has_crashed.then(|| {
            let why = self.explain_last_crash(id);
            let why = why.inspect_err(|error| log::warn!("Can't read the crash: {error:#}"));
            Crash {
                error: why.ok().and_then(|why| why.exception),
            }
        });
        if let Err(error) = instances.end_round(id, started, crash) {
            log::warn!("Couldn't note the end of a round in {id:?}: {error:#}");
        }
    }
}

/// Whether the instance that `stand_in` is for is gone.
fn is_lost(stand_in: &Instance, list: &InstanceList) -> bool {
    let of = stand_in.stands_in_for();
    !list.ids().any(|id| Some(id) == of)
}

/// Erases the temporary instances that nobody can go on with: what they are for
/// was deleted while they couldn't be, or how far they are can't be read.
pub(super) fn erase_lost(instances: &Instances) {
    let Ok(list) = instances.list() else {
        return;
    };
    let is_unreadable = |stand_in: &Instance| {
        let search = instances.search_in(stand_in.id());
        search
            .is_err_and(|error| ErrorCode::classify(&error) == Some(ErrorCode::InstanceUnreadable))
    };
    let lost = list.stand_ins.iter();
    for stand_in in lost.filter(|it| is_lost(it, &list) || is_unreadable(it)) {
        let id = stand_in.id();
        let free = instances
            .run_folder(id)
            .and_then(|folder| try_lock(&folder));
        // Windows doesn't move a folder with an open file in it.
        let is_free = free.is_ok_and(|lock| lock.is_some());
        if is_free && let Err(error) = instances.erase(id) {
            log::warn!("Couldn't erase {id:?}: {error:#}");
        }
    }
}

impl QuadrantHost {
    /// Turns off the mod at `place` among the suspects of the search of `id`,
    /// with those that need it, and ends the search unless it can be another one
    /// too. Returns the names of all that it turned off.
    pub async fn turn_off_found(&self, id: &str, place: usize) -> Result<Vec<String>> {
        let launcher = self.launcher();
        let (found, modpack) = self.found(id, place)?;
        let items = vec![found.item];
        let names = match modpack {
            Some(modpack) => {
                let needing = self.mod_needs(&modpack).await?.needing(&items);
                let names = std::iter::once(found.name);
                let names = names
                    .chain(needing.iter().map(|it| it.name.clone()))
                    .collect();
                let all = items
                    .into_iter()
                    .chain(needing.into_iter().map(|it| it.item));
                self.switch_mods(&modpack, all.collect(), false).await?;
                names
            }
            None => {
                let slot = launcher.claim(id).await?;
                let mc_folder = launcher.inner.config.minecraft_folder()?;
                let instances = launcher.inner.instances.clone();
                let id = id.to_string();
                let turned_off = tokio::task::spawn_blocking(move || {
                    let _slot = slot;
                    instances.turn_off_own_mods(&id, &mc_folder, &items)
                });
                turned_off.await??
            }
        };
        launcher.end_search_if_sure(id).await;
        Ok(names)
    }

    /// Looks for another version of the mod at `place`, and ends the search like
    /// [`Self::turn_off_found`] if there is one. Only a modpack's mods can have one.
    pub async fn replace_found(&self, id: &str, place: usize) -> Result<Repaired> {
        let launcher = self.launcher();
        let (found, modpack) = self.found(id, place)?;
        let modpack = modpack.ok_or(ErrorCode::ModpackRequired)?;
        let instance = launcher.get(id)?.instance;
        let game = Game {
            minecraft: instance.minecraft_version,
            loader: instance.loader.map(|loader| loader.kind),
        };
        let repair = Repair::Change { file: found.file };
        let mut repaired = self.repair_mods(&modpack, &[repair], &game, &[]).await?;
        let repaired = repaired.pop().ok_or(ErrorCode::ModMissing)??;
        if !matches!(repaired, Repaired::Lacks(_)) {
            launcher.end_search_if_sure(id).await;
        }
        Ok(repaired)
    }

    /// A suspect with the modpack it is of. Fails if the instance has other mods
    /// by now.
    fn found(&self, id: &str, place: usize) -> Result<(Suspect, Option<String>)> {
        let ModSearch {
            modpack, rounds, ..
        } = self.launcher().needed_search(id)?.search;
        let suspect = rounds.search().suspects().get(place).cloned();
        if self.launcher().get(id)?.modpack != modpack {
            return Err(ErrorCode::ModMissing.into());
        }
        Ok((suspect.ok_or(ErrorCode::ModMissing)?, modpack))
    }
}
