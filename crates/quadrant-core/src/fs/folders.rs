//! Folders with everything in them: copying, moving and measuring them, and a
//! free name for one more.

use std::{
    fs::DirEntry,
    io::{Error, ErrorKind, Result},
    path::{Path, PathBuf},
    time::Duration,
};

use super::is_half_written;

/// Makes `link` lead to the folder `target`, which is an absolute path. On
/// Windows that is a junction, since a symlink needs Developer Mode or an
/// administrator there. A junction can't lead to another computer, so a folder in
/// the network still gets a symlink.
#[cfg(target_os = "windows")]
pub(crate) fn create_link(target: &Path, link: &Path) -> Result<()> {
    match create_junction(target, link) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => {
            log::info!("No junction to {}: {error}", target.display());
            std::os::windows::fs::symlink_dir(target, link)
        }
        made => made,
    }
}

#[cfg(target_os = "windows")]
fn create_junction(target: &Path, link: &Path) -> Result<()> {
    if link.symlink_metadata().is_ok() {
        return Err(ErrorKind::AlreadyExists.into());
    }
    // Windows makes one to a network drive too, and then can't open it.
    let made =
        junction::create(target, link).and_then(|()| match target.is_dir() && !link.is_dir() {
            true => Err(Error::other("it leads nowhere")),
            false => Ok(()),
        });
    if made.is_err() {
        // What is left is an empty folder or a junction.
        let _ = std::fs::remove_dir(link);
    }
    made
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn create_link(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Makes `to` a link to `target`, for a folder or a file as the link `from` is.
pub(crate) fn copy_link(from: &Path, target: &Path, to: &Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::{FileTypeExt as _, symlink_dir, symlink_file};
        // One that leads nowhere still says which of the two it is.
        let is_folder_link = |link: std::fs::Metadata| link.file_type().is_symlink_dir();
        if !from.is_dir() && !from.symlink_metadata().is_ok_and(is_folder_link) {
            return symlink_file(target, to);
        }
        // A junction can't be relative.
        if !target.is_absolute() {
            return symlink_dir(target, to);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = from;
    create_link(target, to)
}

/// Copies `from` to `to` except for the paths in it that `skip` names. A link
/// is copied as one, so a modpack or a shared folder isn't doubled.
pub(crate) fn copy_folder(from: &Path, to: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<()> {
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        std::fs::create_dir_all(to.join(&folder))?;
        for entry in std::fs::read_dir(from.join(&folder))? {
            let entry = entry?;
            let path = folder.join(entry.file_name());
            if skip(&path) {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                copy_link(&entry.path(), &entry.path().read_link()?, &to.join(&path))?;
            } else if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() {
                std::fs::copy(entry.path(), to.join(&path))?;
            }
        }
    }
    Ok(())
}

/// Moves a file, a folder or a link to `to`, where nothing is. On the same drive
/// that takes a moment whatever its size. To another one it is copied first, so
/// that it is whole in one of the two places whenever this is cut short.
pub(crate) fn move_path(from: &Path, to: &Path) -> Result<()> {
    match std::fs::rename(from, to) {
        Err(error) if error.kind() == ErrorKind::CrossesDevices => move_across(from, to),
        moved => moved,
    }
}

fn move_across(from: &Path, to: &Path) -> Result<()> {
    let partial = partial_beside(to)?;
    let copied = copy_any(from, &partial).and_then(|()| std::fs::rename(&partial, to));
    if copied.is_err() {
        let _ = remove_any(&partial);
        return copied;
    }
    remove_any(from)
}

fn copy_any(from: &Path, to: &Path) -> Result<()> {
    let kind = from.symlink_metadata()?.file_type();
    if kind.is_symlink() {
        copy_link(from, &from.read_link()?, to)
    } else if kind.is_dir() {
        copy_folder(from, to, &|_| false)
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

/// Deletes a file, a folder or a link, and nothing that a link leads to.
pub(crate) fn remove_any(path: &Path) -> Result<()> {
    let kind = path.symlink_metadata()?.file_type();
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::FileTypeExt as _;
        if kind.is_symlink_dir() {
            return std::fs::remove_dir(path);
        }
    }
    if kind.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

const PARTIAL: (&str, &str) = (".quadrant-", ".part");
/// From when on nobody works on something partial any more.
const ABANDONED: Duration = Duration::from_secs(24 * 60 * 60);

/// A new name beside `path` for something that isn't whole yet.
pub(crate) fn partial_beside(path: &Path) -> Result<PathBuf> {
    let folder = path
        .parent()
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "path has no parent"))?;
    let (before, after) = PARTIAL;
    let id = uuid::Uuid::new_v4().simple();
    Ok(folder.join(format!("{before}{id}{after}")))
}

/// Whether [`partial_beside`] made this name.
pub(crate) fn is_partial(name: &str) -> bool {
    let (before, after) = PARTIAL;
    name.starts_with(before) && name.ends_with(after)
}

/// Deletes what [`partial_beside`] named in `folder` and was cut short. Only for
/// whoever keeps everybody else from working there.
pub(crate) fn remove_partial(folder: &Path) {
    remove_named(folder, is_partial, |_| true);
}

/// [`remove_partial`] where others can work too, for files that were cut short as
/// well: only what is too old for anybody to be at it still.
pub(crate) fn remove_abandoned(folder: &Path) {
    let is_unfinished = |name: &str| is_partial(name) || is_half_written(name);
    remove_named(folder, is_unfinished, is_abandoned);
}

/// [`remove_abandoned`] in a folder of the user's own, where other programs have
/// files that are named like one cut short.
#[cfg(feature = "launcher")]
pub(crate) fn remove_abandoned_partial(folder: &Path) {
    remove_named(folder, is_partial, is_abandoned);
}

fn is_abandoned(entry: &DirEntry) -> bool {
    let changed = entry.metadata().and_then(|metadata| metadata.modified());
    changed.is_ok_and(|it| it.elapsed().is_ok_and(|age| age > ABANDONED))
}

fn remove_named(folder: &Path, is_named: impl Fn(&str) -> bool, goes: impl Fn(&DirEntry) -> bool) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if is_named(&entry.file_name().to_string_lossy())
            && goes(&entry)
            && let Err(error) = remove_any(&entry.path())
        {
            log::warn!("Couldn't delete {}: {error}", entry.path().display());
        }
    }
}

/// How many bytes the files of `path` have, without what links lead to. A file
/// that is there under two names counts once, except on Windows, which doesn't
/// say. What can't be read counts as nothing.
pub(crate) fn size_of(path: &Path) -> u64 {
    let Ok(metadata) = path.symlink_metadata() else {
        return 0;
    };
    if !metadata.is_dir() {
        return if metadata.is_file() {
            metadata.len()
        } else {
            0
        };
    }
    let mut size = 0;
    let mut seen = std::collections::HashSet::new();
    let mut is_new = |metadata: &std::fs::Metadata| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            metadata.nlink() < 2 || seen.insert((metadata.dev(), metadata.ino()))
        }
        #[cfg(not(unix))]
        {
            let _ = metadata;
            seen.insert(seen.len())
        }
    };
    let mut folders = vec![path.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(entry.path()),
                Ok(kind) if kind.is_file() => {
                    let metadata = entry.metadata().ok().filter(&mut is_new);
                    size += metadata.map_or(0, |metadata| metadata.len());
                }
                _ => {}
            }
        }
    }
    size
}

/// How many bytes can still be written to the drive that `folder` is on.
#[cfg(unix)]
pub(crate) fn free_space(folder: &Path) -> Result<u64> {
    let drive = rustix::fs::statvfs(folder)?;
    Ok(drive.f_bavail.saturating_mul(drive.f_frsize))
}

#[cfg(target_os = "windows")]
pub(crate) fn free_space(folder: &Path) -> Result<u64> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let name: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: `name` ends with a zero, and the two amounts not wanted may be null.
    let asked = unsafe {
        GetDiskFreeSpaceExW(
            name.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if asked == 0 {
        return Err(Error::last_os_error());
    }
    Ok(free)
}

/// `name` in `folder`, or with the lowest number that makes it a name nothing
/// there has. `numbered` puts the number into it.
pub(crate) fn free_path(
    folder: &Path,
    name: &str,
    numbered: impl Fn(&str, u32) -> String,
) -> PathBuf {
    std::iter::once(name.to_string())
        .chain((2..).map(|number| numbered(name, number)))
        .map(|name| folder.join(name))
        .find(|path| path.symlink_metadata().is_err())
        .expect("the numbers don't end")
}

/// `World (2)`, and `Pack (2).zip` for a file.
pub(crate) fn numbered(name: &str, number: u32) -> String {
    const ENDINGS: [&str; 4] = [".zip.disabled", ".zip", ".png", ".disabled"];
    let lowercase = name.to_ascii_lowercase();
    let ending = ENDINGS
        .iter()
        .find(|ending| lowercase.ends_with(*ending) && lowercase.len() > ending.len());
    let (stem, ending) = name.split_at(name.len() - ending.map_or(0, |ending| ending.len()));
    format!("{stem} ({number}){ending}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_name_gets_a_number_before_its_ending() {
        let dir = tempfile::tempdir().unwrap();
        for (name, then) in [
            ("World", "World (2)"),
            ("Pack.zip", "Pack (2).zip"),
            ("Pack.ZIP.disabled", "Pack (2).ZIP.disabled"),
            ("v1.2", "v1.2 (2)"),
            (".zip", ".zip (2)"),
        ] {
            let free = |name: &str| free_path(dir.path(), name, numbered);
            assert_eq!(free(name), dir.path().join(name));
            std::fs::write(dir.path().join(name), "").unwrap();
            assert_eq!(free(name), dir.path().join(then));
            std::fs::create_dir(dir.path().join(then)).unwrap();
            assert!(free(name).to_string_lossy().contains("(3)"));
        }
    }

    #[test]
    fn moving_to_another_drive_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("world");
        std::fs::create_dir_all(from.join("region")).unwrap();
        std::fs::write(from.join("region/r.0.0.mca"), "chunks").unwrap();
        assert_eq!(size_of(&from), 6);
        let to = dir.path().join("there");
        move_across(&from, &to).unwrap();
        assert!(!from.exists());
        assert_eq!(
            std::fs::read(to.join("region/r.0.0.mca")).unwrap(),
            b"chunks"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        // Nowhere to put it: it stays, and nothing half done is left.
        let file = to.join("level.dat");
        std::fs::write(&file, "level").unwrap();
        let nowhere = file.join("there");
        assert!(move_across(&to, &nowhere).is_err());
        assert!(to.join("region/r.0.0.mca").is_file());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_link_to_a_folder_needs_no_permission_and_replaces_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("Мій пак");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("mod.jar"), "jar").unwrap();
        let link = dir.path().join("mods");
        #[cfg(target_os = "windows")]
        create_junction(&target, &link).unwrap();
        #[cfg(not(target_os = "windows"))]
        create_link(&target, &link).unwrap();
        assert!(link.is_symlink() && link.join("mod.jar").is_file());
        assert_eq!(link.read_link().unwrap(), target);
        assert!(create_link(&target, &link).is_err());
        assert!(link.join("mod.jar").is_file());

        // A copy of a link whose folder is gone is such a link too.
        std::fs::rename(&target, dir.path().join("gone")).unwrap();
        let copy = dir.path().join("copy");
        copy_link(&link, &target, &copy).unwrap();
        std::fs::rename(dir.path().join("gone"), &target).unwrap();
        assert!(copy.join("mod.jar").is_file());
        remove_any(&link).unwrap();
        remove_any(&copy).unwrap();
        assert!(target.join("mod.jar").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_removed_copied_and_measured_as_one() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("mine.txt"), "mine").unwrap();
        let link = dir.path().join("link");
        create_link(&elsewhere, &link).unwrap();
        assert_eq!(size_of(&link), 0);
        std::fs::hard_link(elsewhere.join("mine.txt"), elsewhere.join("again.txt")).unwrap();
        assert_eq!(size_of(&elsewhere), 4);
        std::fs::remove_file(elsewhere.join("again.txt")).unwrap();
        let copy = dir.path().join("copy");
        copy_any(&link, &copy).unwrap();
        assert_eq!(copy.read_link().unwrap(), elsewhere);
        remove_any(&link).unwrap();
        assert!(!link.is_symlink() && elsewhere.join("mine.txt").is_file());
    }

    #[test]
    fn a_drive_says_what_is_free() {
        let dir = tempfile::tempdir().unwrap();
        assert!(free_space(dir.path()).unwrap() > 0);
        assert!(free_space(&dir.path().join("missing")).is_err());
    }
}
