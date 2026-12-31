//! The jars in a modpack's folder, on and off, and which of them its manifest
//! names.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
    time::SystemTime,
};

use crate::{
    download::download_file_name,
    fs::hash_file,
    jar::has_jar_extension,
    models::{InstalledMod, ModSource, ModState},
    on_off::{entry_file, read_name},
    pack_dir::PackDir,
};

/// A jar in a pack's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PackJar {
    /// What it is called while it is on. One that is off beside another of its
    /// name goes by the name it has on disk, since the other one is loaded.
    pub name: String,
    pub path: PathBuf,
    pub is_on: bool,
}

/// The jars in a pack's folder.
pub(crate) fn pack_jars(folder: &Path) -> std::io::Result<Vec<PackJar>> {
    let names: HashSet<String> = std::fs::read_dir(folder)?
        .flatten()
        .filter(|entry| !entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| has_jar_extension(read_name(name).0))
        .collect();
    Ok(names
        .iter()
        .map(|on_disk| {
            let (name, is_on) = read_name(on_disk);
            let is_second = !is_on && names.contains(name);
            PackJar {
                name: if is_second { on_disk } else { name }.to_string(),
                path: folder.join(on_disk),
                is_on,
            }
        })
        .collect())
}

/// The `jars` none of `mods` put there: a pack's unknown mods, which a listing
/// announces and identification looks up. An uploaded entry is named by its
/// file's hash, so a jar rebuilt over an uploaded one is unknown again: the
/// entry would install the old build.
pub(crate) fn unlisted(mut jars: Vec<PackJar>, mods: &[InstalledMod]) -> Vec<PackJar> {
    let listed: HashMap<String, &InstalledMod> = mods
        .iter()
        .filter_map(|mod_| Some((download_file_name(&mod_.download_url)?, mod_)))
        .collect();
    jars.retain(|jar| {
        listed
            .get(&jar.name)
            .is_none_or(|entry| is_changed_upload(entry, &jar.path))
    });
    jars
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
        let mut names: Vec<_> = unlisted(pack_jars(&folder).unwrap(), &listed.mods)
            .into_iter()
            .map(|jar| (jar.name, jar.is_on))
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                ("mine.jar".into(), false),
                ("on.jar.disabled".into(), false)
            ]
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
            let jars = pack_jars(dir.path()).unwrap();
            assert_eq!(unlisted(jars, &[entry.clone()]).len(), unknown);
        }
    }
}
