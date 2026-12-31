//! Turning a pack off without deleting it. A zip gets the ending that
//! [`on_off`](crate::on_off) gives a mod. The game takes any folder for a pack
//! whatever it is called, so in one it is the file or folder that makes it a
//! pack which gets the ending.

use std::path::Path;

use crate::{
    Result,
    error::ErrorCode,
    fs::is_single_path_component,
    game_dir::ContentKind,
    on_off::{find_file, off_name, switch_file},
};

/// What an unzipped pack of data or resources has to have.
pub(crate) const PACK_FILE: &str = "pack.mcmeta";

pub(super) fn marker(kind: ContentKind) -> &'static str {
    match kind {
        ContentKind::ResourcePack => PACK_FILE,
        ContentKind::ShaderPack => "shaders",
    }
}

/// Whether the unzipped pack at `path` is on. One without its marker is so too,
/// because Quadrant hasn't turned it off.
pub(super) fn is_folder_on(path: &Path, kind: ContentKind) -> bool {
    folder_state(path, marker(kind)) != Some(false)
}

/// Whether the folder has its marker, or `None` if it has it in no form.
pub(crate) fn folder_state(path: &Path, marker: &str) -> Option<bool> {
    if path.join(marker).exists() {
        return Some(true);
    }
    path.join(off_name(marker)).exists().then_some(false)
}

/// Turns packs on or off, and leaves those alone that are so already. Every name
/// is looked up before the first one changes.
pub fn switch_content_files(
    dir: &Path,
    kind: ContentKind,
    file_names: &[String],
    on: bool,
) -> Result<()> {
    switch_packs(dir, marker(kind), file_names, on)
}

pub(crate) fn switch_packs(
    dir: &Path,
    marker: &str,
    file_names: &[String],
    on: bool,
) -> Result<()> {
    let mut packs = Vec::new();
    for name in file_names {
        if !is_single_path_component(name) {
            return Err(ErrorCode::InvalidRequest.into());
        }
        let path = find_file(dir, name).ok_or(ErrorCode::ContentMissing)?.path;
        // What a linked folder has is also in use somewhere else.
        if path.is_dir() && (path.is_symlink() || folder_state(&path, marker).is_none()) {
            return Err(ErrorCode::NotSwitchable.into());
        }
        packs.push((name, path));
    }
    for (name, path) in packs {
        let switched = if path.is_dir() {
            switch_file(&path, marker, on)
        } else {
            switch_file(dir, name, on)
        };
        match switched {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(anyhow::Error::from(error).context(ErrorCode::NotSwitchable));
            }
            switched => switched?,
        };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::list_content_files;
    use super::*;
    use ContentKind::{ResourcePack, ShaderPack};

    fn code<T: std::fmt::Debug>(result: Result<T>) -> String {
        crate::error::user_facing(result.unwrap_err()).to_string()
    }

    #[test]
    fn packs_go_off_and_on_again() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        std::fs::write(dir.join("A.zip"), "a").unwrap();
        std::fs::create_dir_all(dir.join("Folder/assets")).unwrap();
        std::fs::write(dir.join("Folder/pack.mcmeta"), "{}").unwrap();
        std::fs::create_dir_all(dir.join("Plain")).unwrap();
        let states = || -> Vec<(String, bool)> {
            let files = list_content_files(dir, ResourcePack).into_iter();
            files.map(|file| (file.file_name, file.is_on)).collect()
        };
        let named = |names: &[&str]| names.iter().map(|it| it.to_string()).collect::<Vec<_>>();
        let expected = |on| {
            vec![
                ("A.zip".into(), on),
                ("Folder".into(), on),
                ("Plain".into(), true),
            ]
        };
        assert_eq!(states(), expected(true));
        for on in [false, false, true, true] {
            switch_content_files(dir, ResourcePack, &named(&["A.zip", "Folder"]), on).unwrap();
            assert_eq!(states(), expected(on));
            assert_eq!(dir.join("A.zip").exists(), on);
            assert_eq!(dir.join("Folder/pack.mcmeta").exists(), on);
        }

        for (names, error) in [
            (named(&["A.zip", "Plain"]), "errorNotSwitchable"),
            (named(&["A.zip", "gone.zip"]), "errorContentMissing"),
            (named(&["A.zip", "../A.zip"]), "errorInvalidRequest"),
        ] {
            let switched = switch_content_files(dir, ResourcePack, &names, false);
            assert_eq!(code(switched), error);
            assert_eq!(states(), expected(true));
        }
        std::fs::write(dir.join("A.zip.disabled"), "older").unwrap();
        let names: Vec<_> = states().into_iter().take(2).collect();
        let both = [
            ("A.zip".to_string(), true),
            ("A.zip.disabled".into(), false),
        ];
        assert_eq!(names, both);
        let switched = switch_content_files(dir, ResourcePack, &named(&["A.zip.disabled"]), true);
        assert_eq!(code(switched), "errorNotSwitchable");
    }

    #[test]
    fn an_unzipped_shader_goes_off_by_its_own_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("BSL/shaders")).unwrap();
        let names = ["BSL".to_string()];
        switch_content_files(dir.path(), ShaderPack, &names, false).unwrap();
        assert!(dir.path().join("BSL/shaders.disabled").is_dir());
        assert!(!list_content_files(dir.path(), ShaderPack)[0].is_on);
        switch_content_files(dir.path(), ShaderPack, &names, true).unwrap();
        assert!(dir.path().join("BSL/shaders").is_dir());
    }
}
