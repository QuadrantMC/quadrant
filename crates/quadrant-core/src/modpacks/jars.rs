//! Which of the files in a modpack's folder its manifest names, and how those
//! are there.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use crate::{
    fs::remembered_sha512,
    models::{InstalledMod, ModSource, ModState},
    on_off::entry_file,
    pack_dir::{PackDir, files::FileThere},
};

/// The `files` of `pack_folder` that none of `mods` put there: a pack's unknown
/// mods, which a listing announces and identification looks up. An uploaded
/// entry is named by its file's hash, so a jar rebuilt over an uploaded one is
/// unknown again: the entry would install the old build.
pub(crate) fn unlisted(
    pack_folder: &Path,
    mut files: Vec<FileThere>,
    mods: &[InstalledMod],
) -> Vec<FileThere> {
    let listed: HashMap<PathBuf, &InstalledMod> = mods
        .iter()
        .filter_map(|entry| Some((entry_file(pack_folder, entry)?.path, entry)))
        .collect();
    files.retain(|there| {
        listed
            .get(&there.path)
            .is_none_or(|entry| is_changed_upload(entry, &there.path))
    });
    files
}

/// How those of `mods` are here that aren't as usual.
pub(crate) fn mod_states(pack: &PackDir, mods: &[InstalledMod]) -> Vec<ModState> {
    let (folder, rules) = (pack.path(), pack.rules());
    mods.iter()
        .filter_map(|entry| {
            let rules = rules.of(&entry.source, &entry.id);
            let state = ModState {
                source: entry.source.clone(),
                id: entry.id.clone(),
                is_off: entry_file(&folder, entry).is_some_and(|file| !file.is_on),
                locked: rules.locked,
                prereleases: rules.prereleases,
            };
            (state != ModState::usual(entry)).then_some(state)
        })
        .collect()
}

/// Whether `file`, the jar of `entry`, is another build than the one uploaded.
fn is_changed_upload(entry: &InstalledMod, file: &Path) -> bool {
    entry.source == ModSource::Quadrant
        && remembered_sha512(file).is_ok_and(|sha512| sha512 != entry.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::{ModType, UnlistedFile},
        modpacks::get_modpack,
        pack_dir::files::pack_files,
        test_support::{hashed, online_mod, seed_pack, setup_mc_folder},
    };

    #[tokio::test]
    async fn a_jar_that_is_off_is_the_mod_its_entry_names() {
        let (_dir, mc_folder) = setup_mc_folder();
        let entry = online_mod("on", "https://example.invalid/on.jar".into());
        let off = online_mod("off", "https://example.invalid/off.jar".into());
        seed_pack(
            &mc_folder,
            vec![entry.clone(), off.clone()],
            &[("on.jar", "on"), ("off.jar.disabled", "off")],
        );
        let folder = mc_folder.join("modpacks/alpha");

        let listed = get_modpack(&mc_folder, "alpha").await.unwrap().unwrap();
        assert!(!listed.unknown_mods);
        assert!(!listed.state_of(&entry).is_off);
        assert_eq!(listed.mods_off().collect::<Vec<_>>(), [&off]);

        // Files that no entry names, one of them beside an older build.
        std::fs::write(folder.join("mine.jar.disabled"), "mine").unwrap();
        std::fs::write(folder.join("on.jar.disabled"), "older").unwrap();
        std::fs::write(folder.join("notes.txt.disabled"), "notes").unwrap();
        let listed = get_modpack(&mc_folder, "alpha").await.unwrap().unwrap();
        assert!(listed.unknown_mods);
        let named = |name: &str| UnlistedFile {
            name: name.into(),
            mod_type: ModType::Mod,
            is_off: true,
        };
        assert_eq!(
            listed.unlisted,
            [named("mine.jar"), named("on.jar.disabled")]
        );
    }

    #[test]
    fn another_build_of_an_upload_is_unknown_while_it_is_off_too() {
        let dir = tempfile::tempdir().unwrap();
        let entry = hashed(
            online_mod("", "https://example.invalid/up.jar".into()),
            b"uploaded",
        );
        let entry = InstalledMod {
            id: entry.sha512.clone().unwrap(),
            source: ModSource::Quadrant,
            ..entry
        };
        for (contents, unknown) in [("uploaded", 0), ("rebuilt", 1)] {
            std::fs::write(dir.path().join("up.jar.disabled"), contents).unwrap();
            let files = pack_files(dir.path()).unwrap();
            let entry = std::slice::from_ref(&entry);
            assert_eq!(unlisted(dir.path(), files, entry).len(), unknown);
        }
    }
}
