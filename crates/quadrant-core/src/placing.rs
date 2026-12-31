//! Putting a file somewhere without losing one that is there.

use std::path::Path;

use crate::{
    Result,
    error::ErrorCode,
    fs::{Hasher, copy_hashing, hash_file, write_atomically},
    on_off::{find_file, read_name},
};

/// Copies `from`, which hashes to `sha512`, into `folder` and returns the name
/// it has there: `name`, or one with a number when another file is called that.
/// One with the same bytes, turned on or off, is it already.
pub(crate) fn put_copy(from: &Path, folder: &Path, name: &str, sha512: &str) -> Result<String> {
    std::fs::create_dir_all(folder)?;
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    let mut free = name.to_string();
    let mut number = 2;
    while let Some(there) = find_file(folder, &free) {
        if hash_file(&there.path).is_ok_and(|there| there.sha512 == sha512) {
            let there = there.path.file_name().unwrap_or_default();
            return Ok(read_name(&there.to_string_lossy()).0.to_string());
        }
        free = format!("{stem}-{number}{extension}");
        number += 1;
    }
    let mut file = std::fs::File::open(from)?;
    let mut is_same = false;
    let written = write_atomically(&folder.join(&free), |to| {
        is_same = copy_hashing::<Hasher>(&mut file, to)?.sha512 == sha512;
        if is_same {
            Ok(())
        } else {
            Err(std::io::ErrorKind::InvalidData.into())
        }
    });
    match written {
        Err(error) if !is_same && error.kind() == std::io::ErrorKind::InvalidData => {
            Err(ErrorCode::LocalFileChanged.into())
        }
        written => Ok(written.map(|()| free)?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::sha512_hex;

    #[test]
    fn a_copy_never_takes_the_place_of_another_file() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("new.jar");
        let folder = dir.path().join("mods");
        std::fs::write(&from, "new").unwrap();
        let put = |name: &str| put_copy(&from, &folder, name, &sha512_hex(b"new")).unwrap();

        assert_eq!(put("a.jar"), "a.jar");
        assert_eq!(put("a.jar"), "a.jar", "it is there already");
        std::fs::write(folder.join("b.jar"), "old").unwrap();
        std::fs::write(folder.join("b-2.jar.disabled"), "older").unwrap();
        assert_eq!(put("b.jar"), "b-3.jar");
        assert_eq!(std::fs::read(folder.join("b.jar")).unwrap(), b"old");
        assert_eq!(std::fs::read(folder.join("b-3.jar")).unwrap(), b"new");
    }

    #[test]
    fn a_file_that_changed_is_not_copied() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("new.jar");
        let folder = dir.path().join("mods");
        std::fs::write(&from, "other").unwrap();
        let error = put_copy(&from, &folder, "a.jar", &sha512_hex(b"new")).unwrap_err();
        assert_eq!(
            ErrorCode::classify(&error),
            Some(ErrorCode::LocalFileChanged)
        );
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    }
}
