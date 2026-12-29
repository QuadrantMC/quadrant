//! Paths that come out of version files, archives and lists.

use std::path::{Path, PathBuf};

use anyhow::anyhow;

use crate::{Result, error::ErrorCode, fs::is_portable_file_name};

/// `path`, written with slashes, as one that can't lead out of the folder it is
/// joined to on any system.
pub(super) fn relative(path: &str) -> Result<PathBuf> {
    if !path.split('/').all(is_portable_file_name) {
        return Err(untrusted(format!("the path {path:?} is not allowed")));
    }
    Ok(path.split('/').collect())
}

/// `name` as a single file or folder name.
pub(super) fn file_name(name: &str) -> Result<&str> {
    if !is_portable_file_name(name) {
        return Err(untrusted(format!("the name {name:?} is not allowed")));
    }
    Ok(name)
}

/// Where a link in the folder of `link` leads, seen from the folder that both
/// `link` and the result are relative to. A target outside that is an error.
pub(super) fn link_target(link: &Path, target: &str) -> Result<PathBuf> {
    let refused = || untrusted(format!("a link to {target:?} is not allowed"));
    let mut resolved = link.parent().map(Path::to_path_buf).unwrap_or_default();
    for part in target.split('/') {
        match part {
            "." => {}
            ".." => {
                if !resolved.pop() {
                    return Err(refused());
                }
            }
            part if is_portable_file_name(part) => resolved.push(part),
            _ => return Err(refused()),
        }
    }
    if resolved.as_os_str().is_empty() {
        return Err(refused());
    }
    Ok(resolved)
}

/// An error about an answer or a file that doesn't make sense.
pub(super) fn untrusted(message: String) -> anyhow::Error {
    anyhow!(message).context(ErrorCode::BadResponse)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_stays_in_its_folder() {
        for path in ["a.jar", "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar"] {
            assert_eq!(relative(path).unwrap(), Path::new(path));
        }
        for path in [
            "",
            "/",
            "/etc/passwd",
            "../a",
            "a/../../b",
            "a//b",
            "a\\..\\b",
            "C:/x",
            "a/./b",
            "a/",
            "NUL",
        ] {
            assert!(relative(path).is_err(), "{path:?}");
        }
        assert!(file_name("1.14.2 Pre-Release 1").is_ok());
        assert!(file_name("a/b").is_err());
    }

    #[test]
    fn a_link_stays_in_the_folder_it_belongs_to() {
        let link = Path::new("lib/server/libjsig.so");
        for (target, leads_to) in [
            ("../libjsig.so", "lib/libjsig.so"),
            ("x.so", "lib/server/x.so"),
            ("../../bin/java", "bin/java"),
        ] {
            assert_eq!(link_target(link, target).unwrap(), Path::new(leads_to));
        }
        for target in ["../../../x", "/etc/passwd", "", "../..", "a//b", "..\\x"] {
            assert!(link_target(link, target).is_err(), "{target:?}");
        }
    }
}
