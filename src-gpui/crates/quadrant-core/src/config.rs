//! Where Minecraft's folder is by default.

use std::path::PathBuf;

use crate::Result;

/// Resolves the base directory used to derive the Minecraft folder.
pub fn get_config_dir() -> Result<Option<PathBuf>> {
    #[cfg(target_os = "windows")]
    {
        Ok(dirs::config_dir())
    }
    #[cfg(target_os = "macos")]
    {
        Ok(dirs::data_dir())
    }
    #[cfg(target_os = "linux")]
    {
        Ok(dirs::home_dir())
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
