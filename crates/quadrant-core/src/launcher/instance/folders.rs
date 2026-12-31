//! Deleting the folders of instances, which can have many GB.

use std::{
    fs::{File, FileTimes},
    io::{ErrorKind, Read as _, Write as _},
    path::{Path, PathBuf},
};

use anyhow::anyhow;

use crate::{Result, fs::folders::copy_link, models::Transfer};

/// The lock of the folder with all instances, by which it is also known to be
/// one.
pub(super) const LOCK: &str = ".instances.lock";

/// A folder that is deleted at the end, unless it got another name.
pub(super) struct Leftover {
    pub folder: PathBuf,
    /// Taken while somebody works with the folder.
    lock: Option<std::fs::File>,
}

impl Leftover {
    /// Fails when somebody has it. Whoever calls this holds the lock of the
    /// instances, so that its own lock isn't deleted before it is taken.
    pub fn take(instances: &Path, name: &str) -> std::io::Result<Self> {
        let folder = instances.join(format!(".{name}"));
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(Self::lock_path(&folder))?;
        lock.try_lock()?;
        let lock = Some(lock);
        Ok(Self { folder, lock })
    }

    fn lock_path(folder: &Path) -> PathBuf {
        let mut name = folder.file_name().unwrap_or_default().to_os_string();
        name.push(".lock");
        folder.with_file_name(name)
    }
}

impl Drop for Leftover {
    fn drop(&mut self) {
        // Links in it are deleted and not followed.
        match std::fs::remove_dir_all(&self.folder) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                log::warn!("Couldn't delete all of {}: {error}", self.folder.display());
            }
            _ => {
                self.lock = None;
                let _ = std::fs::remove_file(Self::lock_path(&self.folder));
            }
        }
    }
}

/// A folder to copy, or to find out how much there is to copy.
pub(in crate::launcher) struct Tree<'a> {
    pub root: &'a Path,
    /// Which paths in it to leave out.
    pub skip: &'a dyn Fn(&Path) -> bool,
    pub links: Links<'a>,
    /// Goes on without what can't be read, instead of failing.
    pub is_lenient: bool,
}

/// What becomes of the links in a copy.
#[derive(Clone, Copy)]
pub(in crate::launcher) enum Links<'a> {
    /// They stay as they are.
    Same,
    /// The copy shall do without `folder`, where it is copied from. So links to
    /// there are followed, and those within the copied folder lead into the
    /// copy. Only the one at `but` stays as it is.
    Without {
        folder: &'a Path,
        but: Option<&'a Path>,
    },
    /// Those within the folder lead into the copy, and all others are left out:
    /// somebody else made them, and the user doesn't know where they lead.
    Inside,
}

pub(in crate::launcher) enum Item {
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

impl Tree<'_> {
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
        self.walk(&mut |path, source, item| {
            let to = to.join(path);
            match item {
                Item::Folder => std::fs::create_dir_all(to)?,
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
    /// followed, or left out if it leads nowhere or around.
    pub fn walk(&self, each: &mut dyn FnMut(&Path, &Path, Item) -> Result<bool>) -> Result<()> {
        let root = self.root.canonicalize()?;
        let without = match self.links {
            Links::Same | Links::Inside => None,
            Links::Without { folder, but } => Some((folder.canonicalize()?, but)),
        };
        let mut folders = vec![Folder {
            path: PathBuf::new(),
            source: root.clone(),
            through: Vec::new(),
        }];
        while let Some(folder) = folders.pop() {
            each(&folder.path, &folder.source, Item::Folder)?;
            let entries = std::fs::read_dir(&folder.source).and_then(Iterator::collect);
            let entries: Option<Vec<_>> = self.read(&folder.source, entries)?;
            for entry in entries.into_iter().flatten() {
                let path = folder.path.join(entry.file_name());
                if (self.skip)(&path) {
                    continue;
                }
                let mut source = entry.path();
                let mut through = folder.through.clone();
                if entry.file_type()?.is_symlink() {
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
                            target(&source, &folder, &root, &root)?
                        }
                        Some((without, but)) if *but != Some(&path) => {
                            target(&source, &folder, &root, without)?
                        }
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
}

/// What a copy of `link`, which is in `folder`, has to lead to so that it does
/// without the folder `without`. `None` for a link to follow.
fn target(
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
        let up = folder.path.components().map(|_| "..");
        let up: PathBuf = std::iter::once(".").chain(up).collect();
        return Ok(Some(up.join(inside)));
    }
    if real.starts_with(without) && !folder.is_within(&real) {
        return Ok(None);
    }
    Ok(Some(if target.is_absolute() { target } else { real }))
}

/// Whether Windows doesn't let this user make links. Other programs make
/// junctions, which need no permission, and those look like links here.
fn may_not_link(error: &std::io::Error) -> bool {
    const PRIVILEGE_NOT_HELD: i32 = 1314;
    cfg!(windows) && error.raw_os_error() == Some(PRIVILEGE_NOT_HELD)
}

/// Copies a file with its time, by which screenshots and reports are ordered,
/// and reads the copy again.
pub(super) fn copy_file(
    from: &Path,
    to: &Path,
    transfer: &mut Transfer,
    report: &dyn Fn(Transfer) -> bool,
) -> Result<bool> {
    let mut original = File::open(from)?;
    let mut copy = File::options()
        .create_new(true)
        .read(true)
        .write(true)
        .open(to)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = original.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        copy.write_all(&buffer[..read])?;
        transfer.bytes_done += read as u64;
        if !report(*transfer) {
            return Ok(false);
        }
    }
    copy.sync_data()?;
    let about = original.metadata()?;
    if let Ok(modified) = about.modified() {
        copy.set_times(FileTimes::new().set_modified(modified))?;
    }
    copy.set_permissions(about.permissions())?;
    drop(copy);
    if !is_same(from, to)? {
        return Err(anyhow!(
            "{} was changed or not copied right",
            from.display()
        ));
    }
    Ok(true)
}

pub(super) fn is_same(a: &Path, b: &Path) -> std::io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let (mut of_a, mut of_b) = (Vec::new(), Vec::new());
    loop {
        for (file, part) in [(&mut a, &mut of_a), (&mut b, &mut of_b)] {
            part.clear();
            file.take(1 << 20).read_to_end(part)?;
        }
        if of_a != of_b || of_a.is_empty() {
            return Ok(of_a == of_b);
        }
    }
}

/// Shows `each` everything at and in `root`, with its path from there. Folders
/// come before what is in them, and links aren't followed.
pub(super) fn walk(root: &Path, each: &mut dyn FnMut(&Path, &Path) -> Result<()>) -> Result<()> {
    let mut left = vec![PathBuf::new()];
    while let Some(path) = left.pop() {
        let entry = match path.as_os_str().is_empty() {
            true => root.to_path_buf(),
            false => root.join(&path),
        };
        let kind = match entry.symlink_metadata() {
            Ok(entry) => entry.file_type(),
            Err(error) if error.kind() == ErrorKind::NotFound && path.as_os_str().is_empty() => {
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        each(&entry, &path)?;
        if kind.is_dir() {
            for inner in std::fs::read_dir(&entry)? {
                left.push(path.join(inner?.file_name()));
            }
        }
    }
    Ok(())
}

/// The closest folder around `path` that is there.
pub(super) fn existing(path: &Path) -> &Path {
    let there = path.ancestors().find(|folder| folder.is_dir());
    there.unwrap_or(path)
}

/// As far as it can be told without writing. A rename has the last word.
pub(super) fn is_same_drive(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let drive = |path: &Path| path.metadata().map(|folder| folder.dev()).ok();
        drive(a) == drive(b)
    }
    #[cfg(not(unix))]
    {
        let drive = |path: &Path| {
            path.components()
                .next()
                .map(|part| part.as_os_str().to_ascii_lowercase())
        };
        drive(a) == drive(b)
    }
}
