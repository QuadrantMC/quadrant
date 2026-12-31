//! Files that are turned off. One keeps its place and what is in it, and gets
//! [`OFF_SUFFIX`] after its name, so that the game doesn't load it. That name
//! is the only record of it: other launchers use the same one, and a manifest
//! that says otherwise couldn't keep the game from loading the file.
//!
//! Whoever looks for a file by the name it was installed under asks here, for
//! mods, resource packs, shaders and data packs alike.

use std::path::{Path, PathBuf};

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

/// Links count, broken ones too.
fn is_there(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_found_on_or_off() {
        let dir = tempfile::tempdir().unwrap();
        let is_on = |name| find_file(dir.path(), name).map(|file| file.is_on);
        assert_eq!(is_on("a.jar"), None);
        std::fs::write(dir.path().join(off_name("a.jar")), "").unwrap();
        assert_eq!(is_on("a.jar"), Some(false));
        std::fs::write(dir.path().join("a.jar"), "").unwrap();
        assert_eq!(is_on("a.jar"), Some(true));
        assert_eq!(read_name("a.jar.disabled"), ("a.jar", false));
        assert_eq!(read_name(".disabled"), (".disabled", true));
    }
}
