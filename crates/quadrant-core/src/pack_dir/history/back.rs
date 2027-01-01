//! Going back to a point, all of it or nothing.
//!
//! What is there now becomes a point of its own first, so that nothing is lost
//! whatever happens, and so that going back can be undone like any change. While
//! files are moved, `goingBack.json` says where to. Whoever locks the modpack
//! next and finds it there, after a crash, does the rest.

use std::{collections::HashMap, io::ErrorKind, path::Path};

use serde::{Deserialize, Serialize};

use super::{
    History, Reason,
    files::link_or_copy,
    state::{Content, ContentThere, KeptFile, State, There, files_there, texts},
};
use crate::{
    Result,
    error::ErrorCode,
    fs::{folders::copy_link, write_file_atomically},
    models::SyncInfo,
    pack_dir::{LEGACY_MANIFEST, MANIFEST, MISSING_FILES, PackDir, PacksLock, parse_manifest},
    rules,
};

const GOING_BACK: &str = "goingBack.json";

#[derive(Serialize, Deserialize)]
struct GoingBack {
    to: u32,
    link: Link,
}

/// What becomes of the tie to the cloud copy.
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
enum Link {
    /// It is the same modpack, and this an edit of it.
    Stays,
    /// It was made another one since, whose cloud copy this must not reach.
    Becomes(Option<SyncInfo>),
}

/// Makes `pack` again what it was at the point `number`, that is before the
/// change which the point was made for, and returns the point that it was at
/// until now, or `None` if it is that already. It stays tied to its cloud copy, for
/// which this is an edit.
///
/// The caller has made sure that nobody plays the modpack.
pub fn go_back(pack: &PackDir, number: u32) -> Result<Option<u32>> {
    let lock = pack.lock()?;
    go_back_locked(pack, &lock, number)
}

/// [`go_back`] from the change that the point `number` was made for, if that was
/// the last one. Fails with [`ErrorCode::ModpackChangedSince`] otherwise, as it
/// would undo the later ones too.
pub fn undo(pack: &PackDir, number: u32) -> Result<Option<u32>> {
    let lock = pack.lock()?;
    match History::of(pack).numbers()?.last() {
        Some(last) if *last == number => go_back_locked(pack, &lock, number),
        Some(last) if *last > number => Err(ErrorCode::ModpackChangedSince.into()),
        _ => Err(ErrorCode::HistoryPointMissing.into()),
    }
}

fn go_back_locked(pack: &PackDir, lock: &PacksLock, number: u32) -> Result<Option<u32>> {
    log::info!("Taking \"{}\" back to point {number}", pack.name());
    let history = History::of(pack);
    let target = history.read(number)?.state;
    for file in &target.files {
        if let Content::Kept(kept) = &file.content {
            history.kept_file(kept)?;
        }
    }
    if history
        .now(std::iter::once(&target))?
        .is_same(&target.seen())
    {
        return Ok(None);
    }
    let link = history.link_at(number)?;
    let became_another = matches!(link, Link::Becomes(_));
    let now = history.keep(Reason::WentBack, became_another)?;
    let went = history.start(lock, GoingBack { to: number, link });
    if let Err(error) = went {
        let returned = now.map_or(Ok(()), |now| {
            let link = Link::Becomes(history.read(now)?.state.link);
            history.start(lock, GoingBack { to: now, link })
        });
        if let Err(error) = returned {
            log::warn!("\"{}\" is between two points: {error:#}", pack.name());
        }
        return Err(error);
    }
    if let Err(error) = history.prune_now() {
        log::warn!("Can't delete old points: {error:#}");
    }
    Ok(now)
}

impl PackDir {
    /// Does the rest of a way back that a crash cut short.
    pub(in crate::pack_dir) fn finish_going_back(&self, lock: &PacksLock) {
        let history = History::of(self);
        let note = history.folder().join(GOING_BACK);
        let going = match std::fs::read(&note) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(crate::Error::from),
            Err(error) if error.kind() == ErrorKind::NotFound => return,
            Err(error) => Err(error.into()),
        };
        let finished = going.and_then(|going| history.go(lock, going));
        match finished {
            Ok(()) => log::info!("\"{}\" is back where it was going", self.name()),
            // Nothing leads there any more, and it never will.
            Err(error) if ErrorCode::classify(&error) == Some(ErrorCode::HistoryPointMissing) => {
                log::warn!("\"{}\" was going to a point that is gone", self.name());
                let _ = std::fs::remove_file(note);
            }
            Err(error) => log::warn!("\"{}\" can't go back yet: {error:#}", self.name()),
        }
    }
}

impl History<'_> {
    /// Notes where the modpack goes, and takes it there.
    fn start(&self, lock: &PacksLock, going: GoingBack) -> Result<()> {
        let note = self.folder().join(GOING_BACK);
        write_file_atomically(note, serde_json::to_vec(&going)?)?;
        self.go(lock, going)
    }

    fn go(&self, lock: &PacksLock, going: GoingBack) -> Result<()> {
        let target = self.read(going.to)?.state;
        self.put(lock, &target, going.link)?;
        Ok(std::fs::remove_file(self.folder().join(GOING_BACK))?)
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

    /// Makes the modpack what `target` says. Done again, it does what is left.
    /// Every file that goes is in the history.
    fn put(&self, lock: &PacksLock, target: &State, link: Link) -> Result<()> {
        let folder = self.pack.path();
        let now = texts(self.pack)?.read_manifest();
        let wanted: HashMap<_, _> = target.files.iter().map(|it| (&*it.path, it)).collect();
        let mut there = std::collections::HashSet::new();
        // All of these first: where case doesn't count, one of them can have the
        // name of one that comes.
        for file in files_there(&folder, now.as_ref())? {
            if wanted.get(&*file.path).is_some_and(|it| it.is(&file)) {
                there.insert(file.path);
            } else {
                std::fs::remove_file(&file.on_disk)?;
            }
        }
        for file in target.files.iter().filter(|it| !there.contains(&it.path)) {
            self.put_file(file, &folder)?;
        }
        set_text(&folder.join(rules::FILE), target.rules.as_deref())?;
        set_text(&folder.join(MISSING_FILES), target.missing.as_deref())?;
        match &link {
            Link::Stays => {}
            Link::Becomes(Some(info)) => self.pack.set_sync_info(lock, info)?,
            Link::Becomes(None) => self.pack.forget_sync_info(lock)?,
        }
        let manifest = target.manifest.as_ref().map(|raw| {
            match parse_manifest(raw.as_bytes(), self.pack.name()) {
                // It can have got another name since.
                Ok(manifest) => self.pack.manifest_text(manifest),
                Err(_) => Ok(raw.clone()),
            }
        });
        set_text(&folder.join(MANIFEST), manifest.transpose()?.as_deref())?;
        set_text(&folder.join(LEGACY_MANIFEST), None)?;
        Ok(())
    }

    fn put_file(&self, file: &KeptFile, folder: &Path) -> Result<()> {
        let to = file.place_in(folder).ok_or(ErrorCode::HistoryFileChanged)?;
        if let Some(folder) = to.parent() {
            std::fs::create_dir_all(folder)?;
        }
        match &file.content {
            Content::Kept(kept) => link_or_copy(&self.kept_file(kept)?, &to)?,
            Content::Link(target) => copy_link(&to, Path::new(target), &to)?,
        }
        Ok(())
    }
}

impl KeptFile {
    /// Whether the file is there already as it is to be.
    fn is(&self, there: &There) -> bool {
        match (&self.content, &there.content) {
            (Content::Link(to), ContentThere::Link(is)) => to == is,
            (Content::Kept(kept), ContentThere::File { size, modified }) => {
                kept.size == *size && [kept.modified, kept.kept_modified].contains(modified)
            }
            _ => false,
        }
    }
}

/// Writes a file, or deletes it when it is to have no text.
fn set_text(path: &Path, text: Option<&str>) -> std::io::Result<()> {
    let Some(text) = text else {
        return match std::fs::remove_file(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    };
    write_file_atomically(path, text)
}
