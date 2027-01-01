//! The files of a history, each content once.

use std::{
    collections::{BTreeMap, HashMap},
    fs::{File, FileTimes, Metadata},
    io::{ErrorKind, Read as _},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use uuid::Uuid;

use super::{
    History,
    state::{
        Content, ContentThere, Kept, KeptFile, Known, Seen, State, There, files_there, modified,
        texts,
    },
};
use crate::{
    Result,
    error::ErrorCode,
    fs::{folders::free_space, hash_file},
    models::InstalledModpack,
    on_off::{file_of, read_name},
};

const FILES: &str = "files";
/// What a copy that is kept leaves free on the drive. A link takes nothing.
const ROOM: u64 = 512 << 20;

/// The files that are kept, as they are now.
struct Store {
    folder: PathBuf,
    files: BTreeMap<String, Metadata>,
}

impl Store {
    fn read(folder: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&folder)?;
        let mut files = BTreeMap::new();
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            files.insert(
                entry.file_name().to_string_lossy().into_owned(),
                entry.metadata()?,
            );
        }
        Ok(Self { folder, files })
    }

    /// Whether `kept` is there and nobody wrote into it, as far as the time says.
    fn has(&self, kept: &Kept) -> bool {
        self.files.get(&kept.id).is_some_and(|about| {
            about.len() == kept.size && modified(about).is_ok_and(|it| it == kept.kept_modified)
        })
    }

    /// Keeps the content of `file`, or finds it.
    fn keep(&mut self, file: &Path, size: u64) -> Result<String> {
        let about = file.metadata()?;
        for (id, kept) in &self.files {
            if kept.len() == size
                && (is_one_file(&about, kept) || has_same_bytes(file, &self.folder.join(id))?)
            {
                return Ok(id.clone());
            }
        }
        let id = Uuid::new_v4().simple().to_string();
        let to = self.folder.join(&id);
        // Cut short, it is a file that no point has.
        link_or_copy(file, &to, ROOM)?;
        self.files.insert(id.clone(), to.metadata()?);
        Ok(id)
    }
}

#[cfg(unix)]
fn is_one_file(one: &Metadata, other: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    (one.dev(), one.ino()) == (other.dev(), other.ino())
}

/// The standard library can't tell here, so the bytes do.
#[cfg(not(unix))]
fn is_one_file(_: &Metadata, _: &Metadata) -> bool {
    false
}

fn has_same_bytes(one: &Path, other: &Path) -> std::io::Result<bool> {
    let (mut one, mut other) = (File::open(one)?, File::open(other)?);
    let (mut of_one, mut of_other) = (Vec::new(), Vec::new());
    loop {
        for (file, part) in [(&mut one, &mut of_one), (&mut other, &mut of_other)] {
            part.clear();
            file.take(1 << 20).read_to_end(part)?;
        }
        if of_one != of_other || of_one.is_empty() {
            return Ok(of_one == of_other);
        }
    }
}

/// Has `to`, where nothing is, be the file `from`. Where a drive knows no hard
/// links it is a copy with the same time, unless that left less than `spare` free.
pub(super) fn link_or_copy(from: &Path, to: &Path, spare: u64) -> std::io::Result<()> {
    #[cfg(test)]
    let link = drive::hard_link;
    #[cfg(not(test))]
    let link = std::fs::hard_link::<&Path, &Path>;
    match link(from, to) {
        Ok(()) => return Ok(()),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::StorageFull) => {
            return Err(error);
        }
        Err(error) => log::debug!(
            "Copying {}, as no link can be made: {error}",
            from.display()
        ),
    }
    copy(from, to, spare)
}

/// Until it returns, `to` can be half a file.
pub(super) fn copy(from: &Path, to: &Path, spare: u64) -> std::io::Result<()> {
    let about = from.metadata()?;
    #[cfg(test)]
    let free = drive::free_space(to);
    #[cfg(not(test))]
    let free = free_space(to.parent().unwrap_or(from));
    if free? < about.len().saturating_add(spare) {
        return Err(ErrorKind::StorageFull.into());
    }
    let copied = File::create_new(to).and_then(|mut file| {
        std::io::copy(&mut File::open(from)?, &mut file)?;
        let time = UNIX_EPOCH + Duration::from_nanos(modified(&about)?);
        file.set_times(FileTimes::new().set_modified(time))?;
        file.sync_all()?;
        drop(file);
        std::fs::set_permissions(to, about.permissions())
    });
    if copied.is_err() {
        let _ = std::fs::remove_file(to);
    }
    copied
}

/// A drive that knows no links, or is full.
#[cfg(test)]
pub(super) mod drive {
    use std::{cell::Cell, io, path::Path};

    thread_local! {
        pub static HAS_LINKS: Cell<bool> = const { Cell::new(true) };
        pub static FREE: Cell<Option<u64>> = const { Cell::new(None) };
    }

    pub fn hard_link(from: &Path, to: &Path) -> io::Result<()> {
        match HAS_LINKS.get() {
            true => std::fs::hard_link(from, to),
            false => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    pub fn free_space(file: &Path) -> io::Result<u64> {
        FREE.get()
            .map_or_else(|| super::free_space(file.parent().unwrap()), Ok)
    }
}

impl History<'_> {
    pub(super) fn files(&self) -> PathBuf {
        self.folder().join(FILES)
    }

    /// Keeps the modpack's files and returns what it is now. Those that `before`
    /// has as they are needn't be opened.
    pub(super) fn capture(&self, before: Option<&State>) -> Result<State> {
        let mut state = texts(self.pack)?;
        let manifest = state.read_manifest();
        let there = files_there(&self.pack.path(), manifest.as_ref())?;
        if there.is_empty() {
            return Ok(state);
        }
        let mut store = Store::read(self.files())?;
        let known = Known::of(before.into_iter());
        let hashes = manifest.as_ref().map(hashes_of).unwrap_or_default();
        for file in there {
            let content = match &file.content {
                ContentThere::Link(to) => Content::Link(to.clone()),
                ContentThere::File {
                    size,
                    modified: when,
                } => {
                    let id = match known.find(&file).filter(|kept| store.has(kept)) {
                        Some(kept) => kept.id.clone(),
                        None => store.keep(&file.on_disk, *size)?,
                    };
                    Content::Kept(Kept {
                        size: *size,
                        modified: *when,
                        kept_modified: modified(&store.files[&id])?,
                        sha512: hashes.get(&read_name(&file.path).0.to_lowercase()).cloned(),
                        id,
                    })
                }
            };
            state.files.push(KeptFile {
                path: file.path,
                content,
            });
        }
        Ok(state)
    }

    /// What the modpack is now, without keeping anything.
    pub(super) fn now<'s>(&self, states: impl Iterator<Item = &'s State>) -> Result<Seen> {
        let manifest = texts(self.pack)?.read_manifest();
        let known = Known::of(states);
        let there = files_there(&self.pack.path(), manifest.as_ref())?;
        let seen = |file: &There| {
            let found = known.find(file).or_else(|| {
                // It can have been installed again, which changes its time.
                let mut alike = known.alike(file);
                let is_it = |kept: &&Kept| {
                    has_same_bytes(&file.on_disk, &self.files().join(&kept.id)).unwrap_or(false)
                };
                alike.find(is_it)
            });
            file.seen(found)
        };
        let files = there.iter().map(seen).collect();
        Ok(Seen { manifest, files })
    }

    /// Where the content `kept` of a file of `state` is. Fails with
    /// [`ErrorCode::HistoryFileChanged`] when it isn't that any more.
    pub(super) fn kept_file(&self, kept: &Kept, state: &State) -> Result<PathBuf> {
        // Also what keeps an id from leading somewhere else.
        Uuid::try_parse(&kept.id)?;
        let file = self.files().join(&kept.id);
        let is_it = || -> std::io::Result<bool> {
            let about = file.symlink_metadata()?;
            if !about.is_file() || about.len() != kept.size {
                return Ok(false);
            }
            Ok(modified(&about)? == kept.kept_modified
                || match &kept.sha512 {
                    Some(sha512) => hash_file(&file)?.sha512.eq_ignore_ascii_case(sha512),
                    None => self.was_copied(state, &kept.id),
                })
        };
        match is_it() {
            Ok(true) => Ok(file),
            Ok(false) => Err(ErrorCode::HistoryFileChanged.into()),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Err(ErrorCode::HistoryFileChanged.into())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Whether the files of `state` other than `id` have other times than they
    /// had. Then the whole folder was copied, and a new time says nothing of `id`.
    fn was_copied(&self, state: &State, id: &str) -> bool {
        let mut others = state
            .files
            .iter()
            .filter_map(|file| match &file.content {
                Content::Kept(kept) if kept.id != id => Some(kept),
                _ => None,
            })
            .filter_map(|kept| {
                let about = self.files().join(&kept.id).symlink_metadata().ok()?;
                Some(modified(&about).ok()? != kept.kept_modified)
            })
            .peekable();
        others.peek().is_some() && others.all(|has_changed| has_changed)
    }
}

/// The hashes that a manifest has, by the files they are of.
fn hashes_of(manifest: &InstalledModpack) -> HashMap<String, String> {
    let mods = manifest.mods.iter();
    mods.filter_map(|entry| Some((file_of(entry)?.key(), entry.sha512.clone()?)))
        .collect()
}
