//! Going back to a point, all of it or nothing.
//!
//! What is there now becomes a point of its own first, so that nothing is lost
//! whatever happens, and so that going back can be undone like any change. While
//! files are moved, `goingBack.json` says where to. After a crash [`finish`] does
//! the rest, and until then the modpack can't be changed in any other way, as
//! [`PackDir::lock`] refuses.

use std::{collections::HashSet, io::ErrorKind, path::PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use super::{
    History, Reason,
    state::{ContentThere, Known, Link, State, files_there, texts},
    swap::{Halted, clean},
};
use crate::{
    Result,
    error::ErrorCode,
    fs::write_file_atomically,
    models::InstalledModpack,
    pack_dir::{PackDir, PacksLock, lock_packs},
};

const GOING_BACK: &str = "goingBack.json";

#[derive(Serialize, Deserialize, Clone)]
struct GoingBack {
    to: u32,
    link: Link,
    /// The point that has what was there.
    #[serde(default)]
    from: Option<u32>,
}

/// Makes `pack` again what it was at the point `number`, that is before the
/// change which the point was made for, and returns the point that it was at
/// until now, or `None` if it is that already. It stays tied to its cloud copy, for
/// which this is an edit.
///
/// The caller has made sure that nobody plays the modpack.
pub fn go_back(pack: &PackDir, number: u32) -> Result<Option<u32>> {
    finish(pack)?;
    let lock = pack.lock()?;
    go_back_locked(pack, &lock, number)
}

/// [`go_back`] from the change that the point `number` was made for, if that was
/// the last one that did anything. Fails with [`ErrorCode::ModpackChangedSince`]
/// otherwise, as it would undo the later ones too.
pub fn undo(pack: &PackDir, number: u32) -> Result<Option<u32>> {
    finish(pack)?;
    let lock = pack.lock()?;
    let history = History::of(pack);
    let mut later = history.numbers()?;
    later.retain(|it| *it >= number);
    if later.first() != Some(&number) {
        return Err(ErrorCode::HistoryPointMissing.into());
    }
    let later: Vec<_> = later[1..]
        .iter()
        .map(|number| Ok(history.read(*number)?.state))
        .collect::<Result<_>>()
        .map_err(|error| error.context(ErrorCode::ModpackChangedSince))?;
    if !later.is_empty() {
        let now = history.now(later.iter())?;
        if !later.iter().all(|state| state.seen().is_same(&now)) {
            return Err(ErrorCode::ModpackChangedSince.into());
        }
    }
    go_back_locked(pack, &lock, number)
}

fn go_back_locked(pack: &PackDir, lock: &PacksLock, number: u32) -> Result<Option<u32>> {
    log::info!("Taking \"{}\" back to point {number}", pack.name());
    let history = History::of(pack);
    let target = history.read(number)?.state;
    // Before it gets a point for nothing.
    history.difference(&target)?;
    if history
        .now(std::iter::once(&target))?
        .is_same(&target.seen())
    {
        return Ok(None);
    }
    let link = history.link_at(number)?;
    let became_another = matches!(link, Link::Becomes(_));
    let from = history.keep(Reason::WentBack, became_another)?;
    tidy_notes(pack, lock);
    let going = GoingBack {
        to: number,
        link,
        from,
    };
    if let Err(error) = history.start(lock, going) {
        log::warn!("\"{}\" can't go back: {error:#}", pack.name());
        return Err(error);
    }
    if let Err(error) = history.prune_now() {
        log::warn!("Can't delete old points: {error:#}");
    }
    tidy_notes(pack, lock);
    Ok(from)
}

/// Before and after, as a mod can have come back before it goes here, and the
/// time of its note begins anew then.
fn tidy_notes(pack: &PackDir, lock: &PacksLock) {
    if let Err(error) = pack.tidy_notes(lock, Utc::now()) {
        log::warn!("Can't tidy the notes of \"{}\": {error:#}", pack.name());
    }
}

/// Whether the modpack is on its way back since a crash.
pub fn is_unfinished(pack: &PackDir) -> bool {
    History::of(pack).note().symlink_metadata().is_ok()
}

/// Does the rest of a way back that a crash cut short, if there is one. Fails with
/// [`ErrorCode::HistoryUnfinished`] when that isn't possible yet.
///
/// The caller has made sure that nobody plays the modpack.
pub fn finish(pack: &PackDir) -> Result<()> {
    if !is_unfinished(pack) {
        return Ok(());
    }
    let lock = lock_packs(pack.mc_folder())?;
    History::of(pack).finish(&lock).map_err(|error| {
        log::warn!("\"{}\" can't go back yet: {error:#}", pack.name());
        ErrorCode::HistoryUnfinished.into()
    })
}

/// Whether trying again can't help.
fn is_final(error: &crate::Error) -> bool {
    matches!(
        ErrorCode::classify(error),
        Some(
            ErrorCode::HistoryPointMissing
                | ErrorCode::HistoryFileChanged
                | ErrorCode::HistoryLinkOutside
        )
    ) || error.is::<serde_json::Error>()
        || error.is::<uuid::Error>()
}

impl History<'_> {
    fn note(&self) -> PathBuf {
        self.folder().join(GOING_BACK)
    }

    fn going(&self) -> Result<Option<GoingBack>> {
        match std::fs::read(self.note()) {
            Ok(raw) => Ok(Some(serde_json::from_slice(&raw)?)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn needed_for_going_back(&self) -> HashSet<u32> {
        let going = self.going().ok().flatten();
        let points = going.map(|going| [Some(going.to), going.from]);
        points.into_iter().flatten().flatten().collect()
    }

    fn write_note(&self, going: &GoingBack) -> Result<()> {
        Ok(write_file_atomically(
            self.note(),
            serde_json::to_vec(going)?,
        )?)
    }

    /// Takes the modpack where `going` says, or leaves it as it is.
    fn start(&self, _lock: &PacksLock, going: GoingBack) -> Result<()> {
        // Of one that never began.
        clean(self.pack, true);
        let target = self.read(going.to)?.state;
        let swap = self.stage(&target, &going.link);
        let swap = swap.and_then(|swap| {
            self.write_note(&going)?;
            Ok(swap)
        });
        let went = swap
            .map_err(|error| Halted {
                error,
                is_undone: true,
            })
            .and_then(|swap| swap.go());
        if let Err(Halted { error, is_undone }) = went {
            if is_undone {
                let _ = std::fs::remove_file(self.note());
            }
            clean(self.pack, is_undone);
            return Err(error);
        }
        self.arrive()
    }

    fn arrive(&self) -> Result<()> {
        std::fs::remove_file(self.note())?;
        clean(self.pack, true);
        Ok(())
    }

    fn finish(&self, lock: &PacksLock) -> Result<()> {
        let name = self.pack.name();
        let going = match self.going() {
            Ok(Some(going)) => going,
            Ok(None) => return Ok(()),
            Err(error) if is_final(&error) => {
                log::warn!("Nobody knows where \"{name}\" was going: {error:#}");
                return self.arrive();
            }
            Err(error) => return Err(error),
        };
        let back = going.clone();
        let mut went = self.go_on(lock, going);
        // Then at least to where it came from.
        if went.as_ref().is_err_and(is_final)
            && let Some(from) = back.from
        {
            went = self.read(from).and_then(|record| {
                let going = GoingBack {
                    to: from,
                    link: Link::Becomes(record.state.link),
                    from: Some(back.to),
                };
                self.go_on(lock, going)
            });
        }
        match went {
            Ok(()) => log::info!("\"{name}\" is back where it was going"),
            Err(error) if is_final(&error) => {
                // Both are still in the history, and so is what comes next.
                log::warn!("\"{name}\" stays between two points: {error:#}");
            }
            Err(error) => return Err(error),
        }
        self.arrive()
    }

    /// Does what is left. A file that came since is kept before it goes.
    fn go_on(&self, _lock: &PacksLock, mut going: GoingBack) -> Result<()> {
        // They take space that this may need.
        clean(self.pack, false);
        let target = self.read(going.to)?.state;
        let from = going
            .from
            .and_then(|from| Some(self.read(from).ok()?.state));
        if !self.is_all_in(&[Some(&target), from.as_ref()])? {
            going.from = self.keep(Reason::WentBack, false)?;
            self.write_note(&going)?;
        }
        let went = self.stage(&target, &going.link)?.go();
        went.map_err(|halted| halted.error)
    }

    /// Whether everything that the modpack has is in one of `states`.
    fn is_all_in(&self, states: &[Option<&State>]) -> Result<bool> {
        let states = || states.iter().copied().flatten();
        let now = texts(self.pack)?;
        let manifest = now.read_manifest();
        let known = Known::of(states());
        let links: HashSet<_> = states().flat_map(State::links).collect();
        let there = files_there(&self.pack.path(), manifest.as_ref())?;
        let has_files = there.iter().all(|file| match &file.content {
            ContentThere::Link(to) => links.contains(&**to),
            ContentThere::File { .. } => known.find(file).is_some(),
        });
        let contents = |manifest: Option<InstalledModpack>| manifest.map(|it| it.contents());
        let now_has = contents(manifest);
        let is_readable = now.manifest.is_none() || now_has.is_some();
        Ok(has_files
            && is_readable
            && (now_has.is_none() || states().any(|it| contents(it.read_manifest()) == now_has))
            && (now.rules.is_none() || states().any(|it| it.rules == now.rules))
            && (now.missing.is_none() || states().any(|it| it.missing == now.missing)))
    }

    /// The link to the cloud that goes with the point `number`.
    fn link_at(&self, number: u32) -> Result<Link> {
        let later = self.numbers()?.into_iter().filter(|it| *it >= number);
        for number in later {
            let record = self.read(number)?;
            if !record.other_pack {
                continue;
            }
            let id = record
                .state
                .link
                .as_ref()
                .and_then(|it| it.modpack_id.clone());
            let tied_to = self.pack.sync_info().and_then(|info| info.modpack_id);
            if id == tied_to {
                break;
            }
            let packs = PackDir::all(self.pack.mc_folder())?;
            // It can have been downloaded again, and two can't sync with one.
            let is_taken = packs.iter().any(|other| {
                let linked_to = other.sync_info().and_then(|info| info.modpack_id);
                other != self.pack && id.is_some() && linked_to == id
            });
            return Ok(Link::Becomes(record.state.link.filter(|_| !is_taken)));
        }
        Ok(Link::Stays)
    }
}
