//! Making a modpack's folder what a point says. Everything that takes space or can
//! be refused is done beside the files first. From then on there are only
//! renames, which need no space to be taken back either.

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{ErrorKind, Result as IoResult, Write as _},
    path::{Component, Path, PathBuf},
};

use uuid::Uuid;

use super::{
    History,
    files::link_or_copy,
    state::{Content, ContentThere, KeptFile, Link, State, There, files_there, text, texts},
};
use crate::{
    Result,
    error::ErrorCode,
    fs::folders::copy_link,
    models::ContentKind,
    pack_dir::{LEGACY_MANIFEST, MANIFEST, MISSING_FILES, PackDir, SYNC_INFO, parse_manifest},
    rules,
};

/// What a file is called while it is on its way in or out.
const PASSING: (&str, &str) = (".quadrant-back-", ".part");

enum Step {
    /// What is at `place` goes to `aside`.
    Out { place: PathBuf, aside: PathBuf },
    /// `new` goes to `place`, where nothing is.
    In { new: PathBuf, place: PathBuf },
    /// `new` takes the place of a text, of which `old` is a copy.
    Over {
        new: PathBuf,
        place: PathBuf,
        old: PathBuf,
    },
}

impl Step {
    fn go(&self) -> IoResult<()> {
        match self {
            Self::Out { place, aside } => std::fs::rename(place, aside),
            Self::In { place, .. } if place.symlink_metadata().is_ok() => {
                Err(ErrorKind::AlreadyExists.into())
            }
            Self::In { new, place } | Self::Over { new, place, .. } => std::fs::rename(new, place),
        }
    }

    fn take_back(&self) -> IoResult<()> {
        match self {
            Self::Out { place, aside } => std::fs::rename(aside, place),
            Self::In { new, place } => std::fs::rename(place, new),
            Self::Over { old, place, .. } => std::fs::rename(old, place),
        }
    }
}

/// How far the steps got that can't all be done.
pub(super) struct Halted {
    pub error: crate::Error,
    /// Whether it is all as it was.
    pub is_undone: bool,
}

/// What is ready to become what a point says.
pub(super) struct Swap(Vec<Step>);

impl Swap {
    /// All of it, or nothing unless a file can't be moved back either.
    pub fn go(self) -> std::result::Result<(), Halted> {
        for (at, step) in self.0.iter().enumerate() {
            #[cfg(test)]
            tests::before_step(at);
            let Err(error) = step.go() else { continue };
            let mut is_undone = true;
            for step in self.0[..at].iter().rev() {
                if let Err(error) = step.take_back() {
                    log::warn!("Can't take a step back: {error}");
                    is_undone = false;
                }
            }
            let error = error.into();
            return Err(Halted { error, is_undone });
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

/// What has to go for a state, and what has to come.
pub(super) struct Difference<'s> {
    out: Vec<There>,
    /// With the file that has it.
    into: Vec<(&'s KeptFile, Option<PathBuf>)>,
}

impl History<'_> {
    /// What lies between the modpack's files and those of `target`. Fails if one
    /// of them can't be had back.
    pub(super) fn difference<'s>(&self, target: &'s State) -> Result<Difference<'s>> {
        let folder = self.pack.path();
        let manifest = texts(self.pack)?.read_manifest();
        let there = files_there(&folder, manifest.as_ref())?;
        let links = self.links(&there);
        let wanted: HashMap<_, _> = target.files.iter().map(|it| (&*it.path, it)).collect();
        let is_right = |file: &There| wanted.get(&*file.path).is_some_and(|it| it.is(file));
        let (right, out): (Vec<_>, Vec<_>) = there.into_iter().partition(is_right);
        let right: HashSet<_> = right.into_iter().map(|file| file.path).collect();
        let into = target.files.iter().filter(|it| !right.contains(&it.path));
        let into = into.map(|file| {
            let source = match &file.content {
                Content::Kept(kept) => Some(self.kept_file(kept, target)?),
                Content::Link(to) => {
                    let place = self.place_of(file)?;
                    if !links.contains(to) && !self.leads_inside(&place, to) {
                        return Err(ErrorCode::HistoryLinkOutside.into());
                    }
                    None
                }
            };
            Ok((file, source))
        });
        Ok(Difference {
            into: into.collect::<Result<_>>()?,
            out,
        })
    }

    fn place_of(&self, file: &KeptFile) -> Result<PathBuf> {
        let place = file.place_in(&self.pack.path());
        Ok(place.ok_or(ErrorCode::HistoryFileChanged)?)
    }

    /// Where the links lead that the modpack has now, or had until a way back
    /// began that isn't finished.
    fn links(&self, there: &[There]) -> HashSet<String> {
        let there = there.iter().filter_map(|file| match &file.content {
            ContentThere::Link(to) => Some(to.clone()),
            ContentThere::File { .. } => None,
        });
        let passing = passing(&self.pack.path());
        let passing = passing.iter().filter_map(|file| file.read_link().ok());
        there
            .chain(passing.map(|to| to.to_string_lossy().into_owned()))
            .collect()
    }

    /// Whether a link at `place` stays within the Minecraft folder. Whoever gave
    /// somebody a modpack with its history could otherwise have any file read.
    fn leads_inside(&self, place: &Path, to: &str) -> bool {
        let root = self.pack.mc_folder();
        let to = place.parent().unwrap_or(root).join(to);
        match (to.canonicalize(), root.canonicalize()) {
            (Ok(to), Ok(root)) => to.starts_with(root),
            _ => without_dots(&to).starts_with(without_dots(root)),
        }
    }

    /// Puts everything that `target` has and the modpack hasn't beside where it
    /// belongs. Nothing else changes until the swap goes.
    pub(super) fn stage(&self, target: &State, link: &Link) -> Result<Swap> {
        let folder = self.pack.path();
        let Difference { out, into } = self.difference(target)?;
        let mut steps = Vec::new();
        // All of these first: where case doesn't count, one of them can have the
        // name of one that comes.
        for file in out {
            let aside = passing_beside(&file.on_disk)?;
            steps.push(Step::Out {
                place: file.on_disk,
                aside,
            });
        }
        for (file, source) in into {
            let place = self.place_of(file)?;
            if let Some(folder) = place.parent() {
                std::fs::create_dir_all(folder)?;
            }
            let new = passing_beside(&place)?;
            match (&file.content, source) {
                (_, Some(source)) => link_or_copy(&source, &new, 0)?,
                (Content::Link(to), None) => {
                    copy_link(&place.with_file_name(to), Path::new(to), &new)?;
                }
                (Content::Kept(_), None) => unreachable!("its file was looked for"),
            }
            steps.push(Step::In { new, place });
        }
        let sync_info = match link {
            Link::Stays => text(&folder.join(SYNC_INFO))?,
            Link::Becomes(info) => info
                .as_ref()
                .map(serde_json::to_string_pretty)
                .transpose()?,
        };
        let manifest = target.manifest.as_ref().map(|raw| {
            match parse_manifest(raw.as_bytes(), self.pack.name()) {
                // It can have got another name since.
                Ok(manifest) => self.pack.manifest_text(manifest),
                Err(_) => Ok(raw.clone()),
            }
        });
        for (name, text) in [
            (rules::FILE, target.rules.clone()),
            (MISSING_FILES, target.missing.clone()),
            (SYNC_INFO, sync_info),
            (MANIFEST, manifest.transpose()?),
            (LEGACY_MANIFEST, None),
        ] {
            steps.extend(stage_text(folder.join(name), text.as_deref())?);
        }
        Ok(Swap(steps))
    }
}

fn stage_text(place: PathBuf, new: Option<&str>) -> Result<Option<Step>> {
    let old = text(&place)?;
    if old.as_deref() == new {
        return Ok(None);
    }
    let write = |text: &str| -> IoResult<PathBuf> {
        let path = passing_beside(&place)?;
        let mut file = File::create_new(&path)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(path)
    };
    Ok(match (new, old) {
        (None, None) => None,
        (None, Some(_)) => Some(Step::Out {
            aside: passing_beside(&place)?,
            place,
        }),
        (Some(new), None) => Some(Step::In {
            new: write(new)?,
            place,
        }),
        (Some(new), Some(old)) => Some(Step::Over {
            new: write(new)?,
            old: write(&old)?,
            place,
        }),
    })
}

fn passing_beside(place: &Path) -> IoResult<PathBuf> {
    let folder = place.parent().ok_or(ErrorKind::InvalidInput)?;
    let (before, after) = PASSING;
    let id = Uuid::new_v4().simple();
    Ok(folder.join(format!("{before}{id}{after}")))
}

/// The files in `pack`, the folder of a modpack, that were on their way when it
/// was cut short. Each is in a point too, except for links.
fn passing(pack: &Path) -> Vec<PathBuf> {
    let (before, after) = PASSING;
    let folders = ContentKind::ALL.map(|kind| pack.join(kind.folder()));
    let entries = [pack.to_path_buf()]
        .into_iter()
        .chain(folders)
        .filter_map(|folder| std::fs::read_dir(folder).ok());
    let names = entries.flatten().flatten().filter(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name.starts_with(before) && name.ends_with(after)
    });
    names.map(|entry| entry.path()).collect()
}

/// Deletes what a way back left beside the files. The links stay while it isn't
/// finished, as nothing else says that the modpack had them.
pub(super) fn clean(pack: &PackDir, is_finished: bool) {
    for file in passing(&pack.path()) {
        if (is_finished || !file.is_symlink())
            && let Err(error) = std::fs::remove_file(&file)
        {
            log::warn!("Can't delete {}: {error}", file.display());
        }
    }
}

fn without_dots(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => drop(plain.pop()),
            part => plain.push(part),
        }
    }
    plain
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::RefCell;

    type Hook = Box<dyn FnMut(usize)>;

    thread_local! {
        /// Runs before each step. A panic in it is a crash there.
        pub static BEFORE_STEP: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    pub fn before_step(at: usize) {
        BEFORE_STEP.with_borrow_mut(|hook| {
            if let Some(hook) = hook {
                hook(at);
            }
        });
    }
}
