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

/// Resolves the base directory used to derive the Minecraft folder.
fn get_config_dir() -> Result<Option<PathBuf>> {
    #[cfg(target_os = "windows")]
    {
        // The same as its config folder: the roaming one.
        Ok(data_dir())
    }
    #[cfg(target_os = "macos")]
    {
        Ok(data_dir())
    }
    #[cfg(target_os = "linux")]
    {
        Ok(home_dir())
    }
}

/// Resolves the default Minecraft folder for the current platform.
pub fn get_mc_folder() -> Result<Option<PathBuf>> {
    let mut path = get_config_dir()?;
    if path.is_none() {
        path = Some(PathBuf::from(".minecraft"));
    }
    let mut path = path.expect("mc folder path should always resolve");
    #[cfg(target_os = "macos")]
    path.push("minecraft");
    #[cfg(not(target_os = "macos"))]
    path.push(".minecraft");
    Ok(Some(path))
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
}
