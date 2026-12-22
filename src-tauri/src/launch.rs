//! What Quadrant hands to quadrant-host to run once per data folder: where
//! the folder is, what a second launch forwards, and whether this copy is an
//! install.

use std::{ffi::OsString, path::PathBuf};

/// Flags that take a value, which isn't a link.
const VALUE_FLAGS: [&str; 1] = ["--api-url"];

/// The data folder Tauri's `app_data_dir` resolves to, found before the app
/// is built so a second launch can hand over without starting.
pub fn data_dir(identifier: &str) -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join(identifier))
}

/// The links among a launch's arguments: every argument that isn't a flag
/// or a flag's value.
pub fn links(args: &[OsString]) -> Vec<String> {
    let mut links = Vec::new();
    let mut args = args.iter().map(|arg| arg.to_string_lossy());
    while let Some(arg) = args.next() {
        if VALUE_FLAGS.contains(&arg.as_ref()) {
            args.next();
        } else if !arg.starts_with('-') {
            links.push(arg.into_owned());
        }
    }
    links
}

/// Whether this is an installed copy.
pub fn installed() -> bool {
    !tauri::is_dev() && tauri::utils::platform::bundle_type().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn links_skip_flags_and_their_values() {
        assert_eq!(
            links(&args(&[
                "--autostart",
                "--api-url",
                "https://api.test",
                "modrinth://mod/sodium",
                "--noupdater",
            ])),
            ["modrinth://mod/sodium"]
        );
        assert!(links(&[]).is_empty());
    }
}
