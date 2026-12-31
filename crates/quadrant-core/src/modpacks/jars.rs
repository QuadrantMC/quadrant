//! The files in a modpack's folder, on and off, and which of them its manifest
//! names. An unzipped resource pack or shader isn't one.

use std::{
    collections::{HashMap, HashSet},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
    time::SystemTime,
};

use crate::{
    fs::hash_file,
    jar::has_jar_extension,
    models::{ContentKind, FileInPack, InstalledMod, ModSource, ModState, ModType},
    on_off::{entry_file, read_name},
    pack_dir::PackDir,
};

/// A file that is in a pack's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileThere {
    /// What it is called while it is on. One that is off beside another of its
    /// name goes by the name it has on disk, since the other one is loaded.
    pub file: FileInPack,
    pub path: PathBuf,
    pub is_on: bool,
}

/// The jars, resource packs and shaders in a pack's folder.
pub(crate) fn pack_files(pack_folder: &Path) -> std::io::Result<Vec<FileThere>> {
    let mut files = files_of(pack_folder, ModType::Mod)?;
    for kind in ContentKind::ALL {
        match files_of(pack_folder, kind.mod_type()) {
            Ok(more) => files.extend(more),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(files)
}

fn files_of(pack_folder: &Path, mod_type: ModType) -> std::io::Result<Vec<FileThere>> {
    let folder = match ContentKind::of(mod_type) {
        Some(kind) => pack_folder.join(kind.folder()),
        None => pack_folder.to_path_buf(),
    };
    let names: HashSet<String> = std::fs::read_dir(&folder)?
        .flatten()
        .filter(|entry| !entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| is_of_a_pack(mod_type, name))
        .collect();
    let files = names.iter().filter_map(|on_disk| {
        let (name, is_on) = read_name(on_disk);
        let is_second = !is_on && names.contains(name);
        Some(FileThere {
            file: FileInPack::new(mod_type, if is_second { on_disk } else { name })?,
            path: folder.join(on_disk),
            is_on,
        })
    });
    Ok(files.collect())
}

/// Whether a file of this name, on or off, is one where files of `mod_type`
/// are in a pack: a jar at the top, a zip archive in the other folders.
pub(crate) fn is_of_a_pack(mod_type: ModType, name: &str) -> bool {
    let (name, _) = read_name(name);
    match ContentKind::of(mod_type) {
        Some(_) => !name.starts_with('.') && name.to_lowercase().ends_with(".zip"),
        None => has_jar_extension(name),
    }
}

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
        && cached_sha512(file).is_ok_and(|sha512| sha512 != entry.id)
}

/// A file's SHA-512, remembered until the file's size or modification
/// time changes: every listing of a pack asks for its uploaded jars.
fn cached_sha512(file: &Path) -> std::io::Result<String> {
    type Hashed = (u64, SystemTime, String);
    static HASHES: LazyLock<Mutex<HashMap<PathBuf, Hashed>>> = LazyLock::new(Default::default);
    let hashes = || HASHES.lock().unwrap_or_else(PoisonError::into_inner);

    let metadata = std::fs::metadata(file)?;
    let (size, modified) = (metadata.len(), metadata.modified()?);
    if let Some((known_size, known_modified, sha512)) = hashes().get(file)
        && (*known_size, *known_modified) == (size, modified)
    {
        return Ok(sha512.clone());
    }
    let sha512 = hash_file(file)?.sha512;
    hashes().insert(file.to_path_buf(), (size, modified, sha512.clone()));
    Ok(sha512)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::UnlistedFile,
        modpacks::get_modpack,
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
