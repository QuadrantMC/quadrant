//! Copying a folder with links in it, whatever they lead to, and finding what
//! there is to copy. [`folders`](super::folders) has what is simpler.

use std::path::{Path, PathBuf};

use super::folders::copy_link;
use crate::Result;

/// A folder to copy, or to find out how much there is to copy.
pub(crate) struct Tree<'a> {
    pub root: &'a Path,
    /// Which paths in it to leave out.
    pub skip: &'a dyn Fn(&Path) -> bool,
    /// What no copy has, whichever link leads there. Without links in them.
    pub never: &'a [PathBuf],
    pub links: Links<'a>,
    /// Goes on without what can't be read, instead of failing.
    pub is_lenient: bool,
}

/// What becomes of the links in a copy.
#[derive(Clone, Copy)]
pub(crate) enum Links<'a> {
    /// They stay as they are.
    Same,
    /// The copy shall do without `folder`, where it is copied from. So links to
    /// there are followed, and those within the copied folder lead into the
    /// copy. Only the one at `but` stays as it is.
    Without {
        folder: &'a Path,
        but: Option<&'a Path>,
    },
    /// The copy has what they lead to.
    Followed,
    /// Those within the folder lead into the copy, and all others are left out:
    /// somebody else made them, and the user doesn't know where they lead.
    Inside,
}

pub(crate) enum Item {
    Folder,
    /// With its size.
    File(u64),
    /// With what it has to lead to in a copy.
    Link(PathBuf),
}

struct Folder {
    /// In the tree.
    path: PathBuf,
    /// Without links in it.
    source: PathBuf,
    /// The folders with the links that were followed to get here.
    through: Vec<PathBuf>,
}

impl Folder {
    /// Whether following a link in it to `real` would never end.
    fn is_within(&self, real: &Path) -> bool {
        let mut came_from = self.through.iter().chain([&self.source]);
        came_from.any(|folder| folder.starts_with(real))
    }
}

impl<'a> Tree<'a> {
    /// All of `root` but what `skip` names, with what links lead to and not the
    /// links.
    pub fn followed(root: &'a Path, skip: &'a dyn Fn(&Path) -> bool) -> Self {
        Self {
            root,
            skip,
            never: &[],
            links: Links::Followed,
            is_lenient: false,
        }
    }

    /// How many bytes its files have. `counted` hears of each, and ends it by
    /// failing.
    pub fn size(&self, counted: &mut dyn FnMut(u64) -> Result<()>) -> Result<u64> {
        let mut size = 0;
        self.walk(&mut |_, _, item| {
            if let Item::File(bytes) = item {
                size += bytes;
                counted(bytes)?;
            }
            Ok(true)
        })?;
        Ok(size)
    }

    /// Copies it to `to`. `copied` hears of the size of each file that was, and
    /// ends it by failing.
    pub fn copy(&self, to: &Path, copied: &mut dyn FnMut(u64) -> Result<()>) -> Result<()> {
        let mut copy = None;
        self.walk(&mut |path, source, item| {
            // It can be in there, and would have itself without an end.
            if copy.as_deref() == Some(source) {
                return Ok(false);
            }
            let to = to.join(path);
            match item {
                Item::Folder => {
                    std::fs::create_dir_all(&to)?;
                    if copy.is_none() {
                        copy = Some(to.canonicalize()?);
                    }
                }
                Item::Link(target) => match copy_link(source, &target, &to) {
                    Err(error) if may_not_link(&error) => return Ok(false),
                    linked => linked?,
                },
                Item::File(bytes) => {
                    std::fs::copy(source, to)?;
                    copied(bytes)?;
                }
            }
            Ok(true)
        })
    }

    /// Hands `each` the path of everything in it, a folder before what is in
    /// that, and where it is now. A link for which `each` answers `false` is
    /// followed, or left out if it leads nowhere or around. A folder for which
    /// it does is left out.
    pub fn walk(&self, each: &mut dyn FnMut(&Path, &Path, Item) -> Result<bool>) -> Result<()> {
        let root = self.root.canonicalize()?;
        let without = match self.links {
            Links::Same | Links::Followed | Links::Inside => None,
            Links::Without { folder, but } => Some((folder.canonicalize()?, but)),
        };
        let mut folders = vec![Folder {
            path: PathBuf::new(),
            source: root.clone(),
            through: Vec::new(),
        }];
        while let Some(folder) = folders.pop() {
            if !each(&folder.path, &folder.source, Item::Folder)? {
                continue;
            }
            let entries = std::fs::read_dir(&folder.source).and_then(Iterator::collect);
            let entries: Option<Vec<_>> = self.read(&folder.source, entries)?;
            for entry in entries.into_iter().flatten() {
                let path = folder.path.join(entry.file_name());
                if (self.skip)(&path) {
                    continue;
                }
                let mut source = entry.path();
                let is_never = |path: &Path| self.never.iter().any(|never| path.starts_with(never));
                let is_link = entry.file_type()?.is_symlink();
                let leads_to = || source.canonicalize();
                if is_never(&source) || is_link && leads_to().is_ok_and(|real| is_never(&real)) {
                    continue;
                }
                let mut through = folder.through.clone();
                if is_link {
                    if matches!(self.links, Links::Inside)
                        && !source
                            .canonicalize()
                            .is_ok_and(|real| real.starts_with(&root))
                    {
                        log::warn!("Leaving out the link {}", source.display());
                        continue;
                    }
                    let target = match &without {
                        None if matches!(self.links, Links::Inside) => {
                            self.target(&source, &folder, &root, &root)?
                        }
                        Some((without, but)) if *but != Some(&path) => {
                            self.target(&source, &folder, &root, without)?
                        }
                        None if matches!(self.links, Links::Followed) => None,
                        _ => Some(source.read_link()?),
                    };
                    if let Some(target) = target
                        && each(&path, &source, Item::Link(target))?
                    {
                        continue;
                    }
                    let real = source.canonicalize().ok();
                    let Some(real) = real.filter(|real| !folder.is_within(real)) else {
                        log::warn!("Leaving out the link {}", source.display());
                        continue;
                    };
                    source = real;
                    through.push(folder.source.clone());
                }
                let Some(found) = self.read(&source, source.symlink_metadata())? else {
                    continue;
                };
                if found.is_dir() {
                    folders.push(Folder {
                        path,
                        source,
                        through,
                    });
                } else if found.is_file() {
                    each(&path, &source, Item::File(found.len()))?;
                }
            }
        }
        Ok(())
    }

    /// What was read of `path`. An error says which file it is about, since only
    /// the user can do something about it.
    fn read<T>(&self, path: &Path, result: std::io::Result<T>) -> Result<Option<T>> {
        match result {
            Ok(read) => Ok(Some(read)),
            Err(error) if self.is_lenient => {
                log::warn!("Going on without {}: {error}", path.display());
                Ok(None)
            }
            Err(error) => Err(anyhow::Error::from(error).context(path.display().to_string())),
        }
    }

    /// What a copy of `link`, which is in `folder`, has to lead to so that it does
    /// without the folder `without`. `None` for a link to follow.
    fn target(
        &self,
        link: &Path,
        folder: &Folder,
        root: &Path,
        without: &Path,
    ) -> std::io::Result<Option<PathBuf>> {
        let target = link.read_link()?;
        let Ok(real) = link.canonicalize() else {
            // It leads nowhere, which is for the copy to show too.
            return Ok(Some(target));
        };
        if let Ok(inside) = real.strip_prefix(root) {
            // The copy won't have what it leads to.
            if inside.ancestors().any(|path| (self.skip)(path)) && !folder.is_within(&real) {
                return Ok(None);
            }
            let up = folder.path.components().map(|_| "..");
            let up: PathBuf = std::iter::once(".").chain(up).collect();
            return Ok(Some(up.join(inside)));
        }
        if real.starts_with(without) && !folder.is_within(&real) {
            return Ok(None);
        }
        Ok(Some(if target.is_absolute() { target } else { real }))
    }
}

/// Whether Windows doesn't let this user make links. Other programs make
/// junctions, which need no permission, and those look like links here.
fn may_not_link(error: &std::io::Error) -> bool {
    const PRIVILEGE_NOT_HELD: i32 = 1314;
    cfg!(windows) && error.raw_os_error() == Some(PRIVILEGE_NOT_HELD)
}
