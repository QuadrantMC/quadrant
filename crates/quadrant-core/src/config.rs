//! Where Minecraft's folder is by default, and the user's folders it and the
//! other launchers' are looked for in.

use std::path::PathBuf;

use crate::Result;

#[cfg(not(any(test, feature = "test-support")))]
use ::dirs as user;
#[cfg(any(test, feature = "test-support"))]
use nobody as user;

pub(crate) use user::data_dir;
#[cfg(any(not(target_os = "macos"), feature = "launcher"))]
pub(crate) use user::home_dir;

/// A user without Minecraft, for tests. A test's settings go with its folder,
/// and what it started may still run then and ask for the default folders:
/// "Stop using" did, and unapplied the modpack of whoever ran the tests.
#[cfg(any(test, feature = "test-support"))]
mod nobody {
    use std::path::PathBuf;

    pub(crate) fn home_dir() -> Option<PathBuf> {
        Some(std::env::temp_dir().join("quadrant-tests-nobody"))
    }

    pub(crate) fn data_dir() -> Option<PathBuf> {
        let folder = if cfg!(target_os = "macos") {
            "Library/Application Support"
        } else {
            "data"
        };
        home_dir().map(|home| home.join(folder))
    }
}

/// The folder that Minecraft's is in.
fn parent_of_mc_folder() -> Option<PathBuf> {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        // On Windows the same as its config folder: the roaming one.
        data_dir()
    }
    #[cfg(target_os = "linux")]
    {
        home_dir()
    }
}

/// Resolves the default Minecraft folder for the current platform.
pub fn get_mc_folder() -> Result<Option<PathBuf>> {
    Ok(Some(mc_folder_in(parent_of_mc_folder())))
}

/// Seen from the working folder when the system names no `parent`.
fn mc_folder_in(parent: Option<PathBuf>) -> PathBuf {
    let name = if cfg!(target_os = "macos") {
        "minecraft"
    } else {
        ".minecraft"
    };
    parent.unwrap_or_default().join(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mc_folder_resolves_to_minecraft_path() {
        let mc_folder = get_mc_folder().unwrap().unwrap();
        // Not that of whoever runs the tests.
        assert!(mc_folder.starts_with(std::env::temp_dir()));
        #[cfg(target_os = "macos")]
        assert!(
            mc_folder
                .to_string_lossy()
                .ends_with("/Library/Application Support/minecraft")
        );
        #[cfg(not(target_os = "macos"))]
        assert!(mc_folder.to_string_lossy().ends_with(".minecraft"));
    }

    #[test]
    fn without_a_home_folder_the_name_is_there_once() {
        assert_eq!(mc_folder_in(None).components().count(), 1);
    }
}
