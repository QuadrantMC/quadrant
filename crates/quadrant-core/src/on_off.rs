//! Files that are turned off. One keeps its place and what is in it, and gets
//! [`OFF_SUFFIX`] after its name, so that the game doesn't load it. That name
//! is the only record of it: other launchers use the same one, and a manifest
//! that says otherwise couldn't keep the game from loading the file.
//!
//! Whoever looks for a file by the name it was installed under asks here, for
//! mods, resource packs, shaders and data packs alike.

use std::{
    io::{Error, ErrorKind, Result},
    path::{Path, PathBuf},
};

use crate::{
    download::download_file_name,
    models::{FileInPack, InstalledMod},
};

/// What a file that is turned off has after its name.
pub const OFF_SUFFIX: &str = ".disabled";

/// A file, or an unzipped pack's folder, where it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskFile {
    pub path: PathBuf,
    pub is_on: bool,
}

/// The name the file has while it is on, and whether it is.
pub fn read_name(file_name: &str) -> (&str, bool) {
    match file_name.strip_suffix(OFF_SUFFIX) {
        Some(name) if !name.is_empty() => (name, false),
        _ => (file_name, true),
    }
}

/// The name a file called `file_name` has while it is off.
pub fn off_name(file_name: &str) -> String {
    format!("{file_name}{OFF_SUFFIX}")
}

/// The file of this name in `folder`, on or off. With one of each, the game
/// loads the one that is on.
pub fn find_file(folder: &Path, file_name: &str) -> Option<DiskFile> {
    let path = folder.join(file_name);
    if is_there(&path) {
        let (_, is_on) = read_name(file_name);
        return Some(DiskFile { path, is_on });
    }
    let path = folder.join(off_name(file_name));
    is_there(&path).then_some(DiskFile { path, is_on: false })
}

/// The file `entry` installs into a modpack. `None` if its link names none.
pub fn file_of(entry: &InstalledMod) -> Option<FileInPack> {
    FileInPack::new(
        entry.content_type(),
        &download_file_name(&entry.download_url)?,
    )
}

/// The file that `entry` installed into the modpack's `folder`, on or off: where
/// it belongs, or at the top, where older versions put everything.
pub fn entry_file(folder: &Path, entry: &InstalledMod) -> Option<DiskFile> {
    let file = file_of(entry)?;
    find_file(&file.folder_in(folder), &file.name)
        .or_else(|| find_file(folder, &file.name).filter(|_| file.kind.is_some()))
}

/// Turns the file of this name in `folder` on or off, and returns whether it
/// had to. The caller holds whatever lock guards the folder and has checked
/// that the name is no path.
pub fn switch_file(folder: &Path, file_name: &str, on: bool) -> Result<bool> {
    let file = find_file(folder, file_name).ok_or(ErrorKind::NotFound)?;
    if file.is_on == on {
        return Ok(false);
    }
    let (name, _) = read_name(file_name);
    if on {
        let target = folder.join(name);
        if is_there(&target) {
            return Err(Error::new(
                ErrorKind::AlreadyExists,
                format!("{name} is there twice, on and off"),
            ));
        }
        std::fs::rename(&file.path, target)?;
    } else {
        let target = folder.join(off_name(name));
        set_aside(folder, name)?;
        std::fs::rename(&file.path, target)?;
    }
    Ok(true)
}

/// Gives a file called `file_name` that is off another name, still off, so
/// that the one to turn off doesn't take its place.
fn set_aside(folder: &Path, file_name: &str) -> Result<()> {
    let old = folder.join(off_name(file_name));
    if !is_there(&old) {
        return Ok(());
    }
    let (stem, extension) = match file_name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (file_name, String::new()),
    };
    let free = (2..)
        .map(|number| format!("{stem} ({number}){extension}"))
        .find(|name| find_file(folder, name).is_none())
        .expect("some number is free");
    std::fs::rename(old, folder.join(off_name(&free)))
}

/// Links count, broken ones too.
fn is_there(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ModSource, ModType};
    use std::fs;

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_file_is_found_and_switched_by_the_name_it_was_installed_under() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        fs::write(folder.join("a mod.jar"), "a").unwrap();
        let entry = InstalledMod::minimal(
            "a".into(),
            ModSource::Online,
            "https://example.invalid/a%20mod.jar".into(),
        );
        assert!(entry_file(folder, &entry).unwrap().is_on);

        assert!(switch_file(folder, "a mod.jar", false).unwrap());
        assert!(!switch_file(folder, "a mod.jar", false).unwrap());
        assert_eq!(names(folder), ["a mod.jar.disabled"]);
        let off = entry_file(folder, &entry).unwrap();
        assert_eq!(off.path, folder.join("a mod.jar.disabled"));
        assert!(!off.is_on);

        // Its name on disk is as good.
        assert!(switch_file(folder, "a mod.jar.disabled", true).unwrap());
        assert_eq!(names(folder), ["a mod.jar"]);
        assert_eq!(
            switch_file(folder, "gone.jar", true).unwrap_err().kind(),
            ErrorKind::NotFound
        );
    }

    #[test]
    fn a_packs_resource_pack_is_in_its_folder_or_where_older_versions_put_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let link = |file: &str| format!("https://example.invalid/{file}");
        let of = |mod_type: ModType, file| InstalledMod {
            mod_type: mod_type.into(),
            ..InstalledMod::minimal("a".into(), ModSource::Online, link(file))
        };
        let look = of(ModType::ResourcePack, "Look.zip");
        assert_eq!(entry_file(folder, &look), None);

        fs::write(folder.join("Look.zip.disabled"), "old").unwrap();
        let there = entry_file(folder, &look).unwrap();
        assert_eq!(there.path, folder.join("Look.zip.disabled"));
        assert!(!there.is_on);

        fs::create_dir(folder.join("resourcepacks")).unwrap();
        fs::write(folder.join("resourcepacks/Look.zip"), "new").unwrap();
        let there = entry_file(folder, &look).unwrap();
        assert_eq!(there.path, folder.join("resourcepacks/Look.zip"));

        // A mod is nowhere else.
        fs::write(folder.join("resourcepacks/mod.jar"), "no mod").unwrap();
        assert_eq!(entry_file(folder, &of(ModType::Mod, "mod.jar")), None);
    }

    #[test]
    fn a_file_of_the_same_name_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        fs::write(folder.join("mod.jar"), "new").unwrap();
        fs::write(folder.join("mod.jar.disabled"), "old").unwrap();
        fs::write(folder.join("mod (2).jar"), "other").unwrap();
        assert!(find_file(folder, "mod.jar").unwrap().is_on);
        assert!(switch_file(folder, "mod.jar.disabled", true).is_err());

        assert!(switch_file(folder, "mod.jar", false).unwrap());

        assert_eq!(
            names(folder),
            ["mod (2).jar", "mod (3).jar.disabled", "mod.jar.disabled"]
        );
        let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
        assert_eq!(read("mod.jar.disabled"), "new");
        assert_eq!(read("mod (3).jar.disabled"), "old");
    }
}
