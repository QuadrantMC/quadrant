//! Changing several mods, resource packs and shaders of a pack at once: turning
//! them on and off, deleting them, and deciding which updates they get.

use std::{io::ErrorKind, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
    Result,
    download::safe_download_file_name,
    error::ErrorCode,
    models::{FileInPack, InstalledMod, InstalledModpack, ModSource, PrereleaseChoice},
    modpacks::jars::unlisted,
    on_off::{entry_file, file_of, read_name, switch_file},
    pack_dir::{
        PackDir,
        files::{is_of_a_pack, pack_files},
        history::Reason,
        notes::{Writing, now},
    },
};

/// One of the mods, resource packs or shaders in a pack's folder.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PackItem {
    /// The mod the manifest lists with this id from this provider.
    Mod { source: ModSource, id: String },
    /// The file of this name, as [`UnlistedFile`](crate::models::UnlistedFile)
    /// gives it, which the manifest doesn't list. It is a [`FileInPack`] as text.
    File(String),
}

impl PackItem {
    pub fn of(entry: &InstalledMod) -> Self {
        Self::Mod {
            source: entry.source.clone(),
            id: entry.id.clone(),
        }
    }

    pub(crate) fn is(&self, entry: &InstalledMod) -> bool {
        matches!(self, Self::Mod { source, id } if *id == entry.id && *source == entry.source)
    }
}

/// Which updates of a mod are offered. `None` keeps what was decided.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RulesChange {
    pub locked: Option<bool>,
    pub prereleases: Option<PrereleaseChoice>,
}

/// Turns mods of a pack on or off, all of them or, if one can't be, none.
/// Returns how many it had to change.
pub fn switch_mods(pack: &PackDir, items: &[PackItem], on: bool) -> Result<usize> {
    let lock = pack.lock()?;
    let manifest = pack.manifest_or_empty()?;
    let folder = pack.path();
    let mut files: Vec<(PathBuf, String)> = Vec::new();
    for item in items {
        let file = match item {
            PackItem::Mod { .. } => {
                let there = entry_file(&folder, listed(&manifest.mods, item)?);
                there.ok_or(ErrorCode::ModFileMissing)?.path
            }
            PackItem::File(name) => unlisted_file(pack, &manifest, name)?,
        };
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let file = (
            file.parent().unwrap_or(&folder).to_path_buf(),
            name.into_owned(),
        );
        if !files.contains(&file) {
            files.push(file);
        }
    }

    log::info!("Turning {files:?} of \"{}\" on: {on}", pack.name());
    pack.change(
        &lock,
        if on {
            Reason::TurnedOn
        } else {
            Reason::TurnedOff
        },
    );
    let mut switched: Vec<&(PathBuf, String)> = Vec::new();
    for file in &files {
        match switch_file(&file.0, &file.1, on) {
            Ok(true) => switched.push(file),
            Ok(false) => {}
            Err(error) => {
                for (folder, name) in switched {
                    if let Err(error) = switch_file(folder, read_name(name).0, !on) {
                        log::warn!("Couldn't turn {name} back: {error}");
                    }
                }
                return Err(match error.kind() {
                    ErrorKind::AlreadyExists => ErrorCode::ModFileTwice.into(),
                    _ => error.into(),
                });
            }
        }
    }
    Ok(switched.len())
}

/// Deletes mods from a pack, with their files. One whose file can't be deleted
/// stays listed, and the first such failure is returned once the others are
/// gone.
pub fn delete_mods(pack: &PackDir, items: &[PackItem]) -> Result<()> {
    log::info!("Deleting {items:?} from modpack \"{}\"", pack.name());
    let lock = pack.lock()?;
    let mut manifest = pack.manifest_or_empty()?;
    let mut files = Vec::new();
    for item in items {
        match item {
            PackItem::Mod { .. } => drop(listed(&manifest.mods, item)?),
            PackItem::File(name) => files.push(unlisted_file(pack, &manifest, name)?),
        }
    }

    // Before anything is deleted, so that a failure changes nothing.
    let mut notes = pack.notes_to_change(&lock)?;
    let now = now();
    // One that was away before has been back since.
    notes.keep_only(&manifest.mods, &Writing::of(pack, &manifest), now);
    let changing = pack.change(&lock, Reason::Deleted);
    let mut failure = None;
    let mut keep_first = |error: std::io::Error| {
        failure.get_or_insert(error);
    };
    let listed = manifest.mods.len();
    manifest.mods.retain(|entry| {
        if !items.iter().any(|item| item.is(entry)) {
            return true;
        }
        match delete_file_of(pack, entry) {
            Ok(()) => false,
            Err(error) => {
                keep_first(error);
                true
            }
        }
    });
    for file in files {
        if let Err(error) = std::fs::remove_file(file) {
            keep_first(error);
        }
    }
    if manifest.mods.len() < listed {
        pack.write_rules(&lock, pack.rules(), &manifest.mods)?;
        notes.keep_only(&manifest.mods, &Writing::ours(), now);
        pack.write_notes(&lock, notes)?;
        pack.write_manifest(&changing, manifest)?;
    }
    failure.map_or(Ok(()), |error| Err(error.into()))
}

/// Decides which updates of these mods are offered.
pub fn set_rules(pack: &PackDir, items: &[PackItem], change: RulesChange) -> Result<()> {
    let lock = pack.lock()?;
    let manifest = pack.manifest_or_empty()?;
    let mut rules = pack.rules();
    for item in items {
        let entry = listed(&manifest.mods, item)?;
        let mut changed = rules.of(&entry.source, &entry.id);
        changed.locked = change.locked.unwrap_or(changed.locked);
        changed.prereleases = change.prereleases.unwrap_or(changed.prereleases);
        rules.set(&entry.source, &entry.id, changed);
    }
    pack.write_rules(&lock, rules, &manifest.mods)
}

pub(super) fn listed<'a>(mods: &'a [InstalledMod], item: &PackItem) -> Result<&'a InstalledMod> {
    let mut mods = mods.iter();
    Ok(mods
        .find(|entry| item.is(entry))
        .ok_or(ErrorCode::ModMissing)?)
}

/// Where the file called `name` is. One that the manifest lists by now isn't
/// meant: whoever asked saw it without its entry.
fn unlisted_file(pack: &PackDir, manifest: &InstalledModpack, name: &str) -> Result<PathBuf> {
    let file = named_file(name).ok_or(ErrorCode::InvalidRequest)?;
    let folder = pack.path();
    let files = unlisted(&folder, pack_files(&folder)?, &manifest.mods);
    let there = files.into_iter().find(|there| there.file == file);
    Ok(there.ok_or(ErrorCode::ModMissing)?.path)
}

fn named_file(name: &str) -> Option<FileInPack> {
    FileInPack::read(name).filter(|file| is_of_a_pack(file.mod_type(), &file.name))
}

/// An entry whose download URL fails the current policy, from an old or edited
/// manifest, can still be deleted. Only its file is left alone.
fn delete_file_of(pack: &PackDir, entry: &InstalledMod) -> std::io::Result<()> {
    if let Err(error) = safe_download_file_name(&entry.download_url, &entry.source) {
        log::warn!(
            "Removing {} from \"{}\" without deleting its file: {error}",
            entry.id,
            pack.name()
        );
        return Ok(());
    }
    match entry_file(&pack.path(), entry) {
        Some(file) => std::fs::remove_file(file.path),
        None => Ok(()),
    }
}

/// The items that `id` names in a pack that lists `mods`: the entries with that
/// project id or Modrinth slug, or else the file with that name which the pack
/// doesn't list. None when it can be neither.
pub fn items_named(mods: &[InstalledMod], id: &str) -> Vec<PackItem> {
    let wanted = InstalledMod::minimal(id.to_string(), ModSource::Modrinth, String::new());
    let named: Vec<_> = mods
        .iter()
        .filter(|entry| entry.is_same_mod(&wanted))
        .map(PackItem::of)
        .collect();
    if named.is_empty() && named_file(id).is_some() {
        return vec![PackItem::File(id.to_string())];
    }
    named
}

/// The one of `mods` whose file is `file`, a [`FileInPack`] as text, if they list
/// it.
pub fn entry_of_file<'a>(mods: &'a [InstalledMod], file: &str) -> Option<&'a InstalledMod> {
    let file = FileInPack::read(read_name(file).0)?;
    let mut mods = mods.iter();
    mods.find(|entry| file_of(entry).as_ref() == Some(&file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ModType;
    use crate::test_support::{content, online_mod, read_manifest, seed_pack, setup_mc_folder};
    use std::path::Path;

    fn entry(id: &str) -> InstalledMod {
        online_mod(id, format!("https://example.invalid/{id}.jar"))
    }

    fn alpha(mc_folder: &Path) -> PackDir {
        PackDir::open(mc_folder, "alpha").unwrap()
    }

    fn files(mc_folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(mc_folder.join("modpacks/alpha"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".jar"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn mods_and_unlisted_jars_are_turned_off_and_on_together() {
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(
            &mc_folder,
            vec![entry("a"), entry("b")],
            &[("a.jar", "a"), ("b.jar", "b"), ("mine.jar", "mine")],
        );
        let pack = alpha(&mc_folder);
        let before = pack.contents().unwrap();
        let items = [PackItem::of(&entry("a")), PackItem::File("mine.jar".into())];

        assert_eq!(switch_mods(&pack, &items, false).unwrap(), 2);
        assert_eq!(
            files(&mc_folder),
            ["a.jar.disabled", "b.jar", "mine.jar.disabled"]
        );
        // Sync has nothing to push: the pack holds what it held.
        assert_eq!(pack.contents().unwrap(), before);
        assert_eq!(switch_mods(&pack, &items, false).unwrap(), 0);
        assert_eq!(switch_mods(&pack, &items, true).unwrap(), 2);
        assert_eq!(files(&mc_folder), ["a.jar", "b.jar", "mine.jar"]);
    }

    #[test]
    fn a_jar_has_the_entry_that_it_was_downloaded_for() {
        let mods = [entry("a"), entry("b")];
        assert_eq!(entry_of_file(&mods, "b.jar"), Some(&mods[1]));
        assert_eq!(entry_of_file(&mods, "b.jar.disabled"), Some(&mods[1]));
        assert_eq!(entry_of_file(&mods, "mine.jar"), None);
    }

    #[test]
    fn resource_packs_and_shaders_are_switched_and_deleted_in_their_folders() {
        let (_dir, mc_folder) = setup_mc_folder();
        let look = content(ModType::ResourcePack, "Look.zip");
        let glow = content(ModType::ShaderPack, "Glow.zip");
        let gone = content(ModType::ShaderPack, "gone.zip");
        seed_pack(
            &mc_folder,
            vec![entry("a"), look.clone(), glow.clone(), gone.clone()],
            &[
                ("a.jar", "a"),
                ("resourcepacks/Look.zip", "look"),
                // Where an older version put it.
                ("Glow.zip", "glow"),
                ("resourcepacks/mine.zip", "mine"),
                ("shaderpacks/mine.zip", "another"),
                ("shaderpacks/Glow.txt", "its settings"),
                ("resourcepacks/Unzipped/pack.mcmeta", "{}"),
                ("mine.zip", "no mod"),
            ],
        );
        let pack = alpha(&mc_folder);
        let is_there = |file: &str| pack.path().join(file).exists();
        let mine = |name: &str| PackItem::File(name.into());
        let items = [
            PackItem::of(&look),
            PackItem::of(&glow),
            mine("resourcepacks/mine.zip"),
        ];

        assert_eq!(switch_mods(&pack, &items, false).unwrap(), 3);
        for file in [
            "resourcepacks/Look.zip",
            "Glow.zip",
            "resourcepacks/mine.zip",
        ] {
            assert!(is_there(&format!("{file}.disabled")) && !is_there(file));
        }
        assert!(is_there("shaderpacks/mine.zip"));
        assert_eq!(switch_mods(&pack, &items, true).unwrap(), 3);

        for name in ["mine.zip", "resourcepacks/Unzipped", "shaderpacks/Glow.txt"] {
            let error = delete_mods(&pack, &[mine(name)]).unwrap_err();
            assert_eq!(error.downcast_ref(), Some(&ErrorCode::InvalidRequest));
        }
        delete_mods(&pack, &items).unwrap();
        delete_mods(&pack, &[PackItem::of(&gone)]).unwrap();
        for file in [
            "resourcepacks/Look.zip",
            "Glow.zip",
            "resourcepacks/mine.zip",
        ] {
            assert!(!is_there(file), "{file}");
        }
        for file in [
            "a.jar",
            "mine.zip",
            "shaderpacks/mine.zip",
            "shaderpacks/Glow.txt",
            "resourcepacks/Unzipped/pack.mcmeta",
        ] {
            assert!(is_there(file), "{file}");
        }
        assert_eq!(read_manifest(&mc_folder, "alpha").mods, [entry("a")]);
    }

    #[test]
    fn nothing_changes_when_one_of_them_cannot() {
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(
            &mc_folder,
            vec![entry("a"), entry("gone")],
            &[
                ("a.jar", "a"),
                ("twice.jar", "on"),
                ("twice.jar.disabled", "off"),
            ],
        );
        let pack = alpha(&mc_folder);
        let a = PackItem::of(&entry("a"));

        for (other, code) in [
            (PackItem::of(&entry("gone")), ErrorCode::ModFileMissing),
            (PackItem::of(&entry("never")), ErrorCode::ModMissing),
            (PackItem::File("a.jar".into()), ErrorCode::ModMissing),
            (
                PackItem::File("../../a.jar".into()),
                ErrorCode::InvalidRequest,
            ),
            (
                PackItem::File("modConfigV2.json".into()),
                ErrorCode::InvalidRequest,
            ),
        ] {
            let error = switch_mods(&pack, &[a.clone(), other.clone()], false).unwrap_err();
            assert_eq!(error.downcast_ref(), Some(&code), "{other:?}");
            // A mod whose file is gone can still be deleted.
            if code != ErrorCode::ModFileMissing {
                assert!(delete_mods(&pack, &[a.clone(), other]).is_err());
            }
        }

        // The second one fails while the files are being renamed.
        switch_mods(&pack, std::slice::from_ref(&a), false).unwrap();
        let items = [a, PackItem::File("twice.jar.disabled".into())];
        assert!(switch_mods(&pack, &items, true).is_err());
        assert_eq!(
            files(&mc_folder),
            ["a.jar.disabled", "twice.jar", "twice.jar.disabled"]
        );
    }

    #[test]
    fn deleting_several_mods_takes_their_files_on_or_off_and_their_rules() {
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(
            &mc_folder,
            vec![entry("a"), entry("b"), entry("c")],
            &[
                ("a.jar", "a"),
                ("b.jar.disabled", "b"),
                ("c.jar", "c"),
                ("mine.jar", "mine"),
            ],
        );
        let pack = alpha(&mc_folder);
        let items =
            |ids: &[&str]| -> Vec<_> { ids.iter().map(|id| PackItem::of(&entry(id))).collect() };
        let lock = RulesChange {
            locked: Some(true),
            ..RulesChange::default()
        };
        set_rules(&pack, &items(&["a", "c"]), lock).unwrap();

        let mut gone = items(&["a", "b"]);
        gone.push(PackItem::File("mine.jar".into()));
        delete_mods(&pack, &gone).unwrap();

        assert_eq!(files(&mc_folder), ["c.jar"]);
        assert_eq!(read_manifest(&mc_folder, "alpha").mods, [entry("c")]);
        let left: Vec<_> = pack.rules().ids().map(String::from).collect();
        assert_eq!(left, ["c"]);
    }

    #[test]
    fn a_mod_whose_file_cannot_be_deleted_stays_and_the_others_go() {
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, vec![entry("a"), entry("b")], &[("b.jar", "b")]);
        // Something that no file deletion removes.
        std::fs::create_dir(mc_folder.join("modpacks/alpha/a.jar")).unwrap();
        let pack = alpha(&mc_folder);

        let items = [PackItem::of(&entry("a")), PackItem::of(&entry("b"))];
        assert!(delete_mods(&pack, &items).is_err());

        assert_eq!(read_manifest(&mc_folder, "alpha").mods, [entry("a")]);
        assert_eq!(files(&mc_folder), ["a.jar"]);
    }

    #[test]
    fn a_rule_changes_without_the_other() {
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, vec![entry("a")], &[]);
        let pack = alpha(&mc_folder);
        let items = [PackItem::of(&entry("a"))];
        let change = |locked, prereleases| RulesChange {
            locked,
            prereleases,
        };

        set_rules(&pack, &items, change(Some(true), None)).unwrap();
        set_rules(&pack, &items, change(None, Some(PrereleaseChoice::Always))).unwrap();
        let rules = pack.rules_of(&entry("a"));
        assert!(rules.locked);
        assert_eq!(rules.prereleases, PrereleaseChoice::Always);

        let none = change(Some(false), Some(PrereleaseChoice::AsInSettings));
        set_rules(&pack, &items, none).unwrap();
        assert_eq!(pack.rules().ids().count(), 0);
    }

    #[test]
    fn an_id_a_slug_or_a_file_name_says_which_mods_are_meant() {
        let sodium = |id: &str, source| InstalledMod {
            source,
            slug: "sodium".into(),
            ..entry(id)
        };
        let mods = [
            sodium("394468", ModSource::CurseForge),
            sodium("AANobbMI", ModSource::Modrinth),
            sodium("394468", ModSource::Modrinth),
        ];
        assert_eq!(items_named(&mods, "394468").len(), 2);
        assert_eq!(items_named(&mods[..2], "sodium"), [PackItem::of(&mods[1])]);
        for name in ["mine.jar", "mine.jar.disabled", "shaderpacks/Glow.zip"] {
            assert_eq!(items_named(&mods, name), [PackItem::File(name.into())]);
        }
        assert!(items_named(&mods, "../mine.jar").is_empty());
        assert!(items_named(&mods, "lithium").is_empty());
    }
}
