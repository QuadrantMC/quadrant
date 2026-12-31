//! Changing several mods of a pack at once: turning them on and off, deleting
//! them, and deciding which updates they get.

use std::{io::ErrorKind, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
    Result,
    download::{download_file_name, safe_download_file_name},
    error::ErrorCode,
    fs::is_single_path_component,
    jar::has_jar_extension,
    models::{InstalledMod, InstalledModpack, ModSource, PrereleaseChoice},
    modpacks::jars::{pack_jars, unlisted},
    on_off::{entry_file, find_file, read_name, switch_file},
    pack_dir::PackDir,
};

/// One of the mods in a pack's folder.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PackItem {
    /// The mod the manifest lists with this id from this provider.
    Mod { source: ModSource, id: String },
    /// The jar of this name, as [`UnknownModFile`](crate::unknown_mods::UnknownModFile)
    /// gives it, which the manifest doesn't list.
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
    let _lock = pack.lock()?;
    let manifest = pack.manifest_or_empty()?;
    let folder = pack.path();
    let mut names = Vec::new();
    for item in items {
        let name = match item {
            PackItem::Mod { .. } => {
                let entry = listed(&manifest, item)?;
                download_file_name(&entry.download_url)
                    .filter(|name| find_file(&folder, name).is_some())
                    .ok_or(ErrorCode::ModFileMissing)?
            }
            PackItem::File(name) => {
                unlisted_jar(pack, &manifest, name)?;
                name.clone()
            }
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }

    log::info!("Turning {names:?} of \"{}\" on: {on}", pack.name());
    let mut switched: Vec<&str> = Vec::new();
    for name in &names {
        match switch_file(&folder, name, on) {
            Ok(true) => switched.push(name),
            Ok(false) => {}
            Err(error) => {
                for name in switched {
                    if let Err(error) = switch_file(&folder, read_name(name).0, !on) {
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
            PackItem::Mod { .. } => drop(listed(&manifest, item)?),
            PackItem::File(name) => files.push(unlisted_jar(pack, &manifest, name)?),
        }
    }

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
        pack.write_manifest(&lock, manifest)?;
    }
    failure.map_or(Ok(()), |error| Err(error.into()))
}

/// Decides which updates of these mods are offered.
pub fn set_rules(pack: &PackDir, items: &[PackItem], change: RulesChange) -> Result<()> {
    let lock = pack.lock()?;
    let manifest = pack.manifest_or_empty()?;
    let mut rules = pack.rules();
    for item in items {
        let entry = listed(&manifest, item)?;
        let mut changed = rules.of(&entry.source, &entry.id);
        changed.locked = change.locked.unwrap_or(changed.locked);
        changed.prereleases = change.prereleases.unwrap_or(changed.prereleases);
        rules.set(&entry.source, &entry.id, changed);
    }
    pack.write_rules(&lock, rules, &manifest.mods)
}

fn listed<'a>(manifest: &'a InstalledModpack, item: &PackItem) -> Result<&'a InstalledMod> {
    let mut mods = manifest.mods.iter();
    Ok(mods
        .find(|entry| item.is(entry))
        .ok_or(ErrorCode::ModMissing)?)
}

/// Where the jar called `name` is. A jar that the manifest lists by now isn't
/// meant: whoever asked saw it without its entry.
fn unlisted_jar(pack: &PackDir, manifest: &InstalledModpack, name: &str) -> Result<PathBuf> {
    if !is_single_path_component(name) || !has_jar_extension(read_name(name).0) {
        return Err(ErrorCode::InvalidRequest.into());
    }
    let jars = unlisted(pack_jars(&pack.path())?, &manifest.mods);
    let jar = jars.into_iter().find(|jar| jar.name == name);
    Ok(jar.ok_or(ErrorCode::ModMissing)?.path)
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
/// project id or Modrinth slug, or else the jar with that name which the pack
/// doesn't list. None when it can be neither.
pub fn items_named(mods: &[InstalledMod], id: &str) -> Vec<PackItem> {
    let wanted = InstalledMod::minimal(id.to_string(), ModSource::Modrinth, String::new());
    let named: Vec<_> = mods
        .iter()
        .filter(|entry| entry.is_same_mod(&wanted))
        .map(PackItem::of)
        .collect();
    if named.is_empty() && has_jar_extension(read_name(id).0) {
        return vec![PackItem::File(id.to_string())];
    }
    named
}

/// The one of `mods` whose jar is called `file`, if they list it.
pub fn entry_of_file<'a>(mods: &'a [InstalledMod], file: &str) -> Option<&'a InstalledMod> {
    let file = read_name(file).0;
    let mut mods = mods.iter();
    mods.find(|entry| download_file_name(&entry.download_url).as_deref() == Some(file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{online_mod, read_manifest, seed_pack, setup_mc_folder};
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
        for name in ["mine.jar", "mine.jar.disabled"] {
            assert_eq!(items_named(&mods, name), [PackItem::File(name.into())]);
        }
        assert!(items_named(&mods, "lithium").is_empty());
    }
}
