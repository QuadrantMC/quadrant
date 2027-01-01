use std::{collections::BTreeMap, path::Path};

use super::{back::go_back, files::drive, *};
use crate::{
    install::put_in_pack,
    models::{InstalledMod, ModLoader, ModType, modpack_path},
    modpacks::{
        duplicate::duplicate_modpack,
        edit::{
            PackChange, delete_modpack, restore_modpack, set_modpack_sync_date, update_modpack,
        },
        history::history,
        items::{PackItem, RulesChange, delete_mods, set_rules, switch_mods},
    },
    recently_deleted::ModpackPlaces,
    test_support::{content, online_mod, seed_pack, setup_mc_folder},
};

fn entry(id: &str) -> InstalledMod {
    online_mod(id, format!("https://example.invalid/{id}.jar"))
}

fn files_in(folder: &Path) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    for sub in ["", "resourcepacks", "shaderpacks"] {
        for entry in std::fs::read_dir(folder.join(sub)).into_iter().flatten() {
            let entry = entry.unwrap();
            if entry.path().is_file() {
                let name = Path::new(sub).join(entry.file_name());
                let text = std::fs::read_to_string(entry.path()).unwrap();
                files.insert(name.to_string_lossy().replace('\\', "/"), text);
            }
        }
    }
    files
}

/// All of a pack that a user can tell apart.
#[derive(Debug, Clone, PartialEq)]
struct Whole {
    name: String,
    made_for: (String, ModLoader),
    mods: Vec<InstalledMod>,
    files: BTreeMap<String, String>,
}

fn whole(pack: &PackDir) -> Whole {
    let mut files = files_in(&pack.path());
    files.remove(super::super::MANIFEST);
    files.remove(super::super::SYNC_INFO);
    let manifest = pack.manifest().unwrap().unwrap();
    Whole {
        name: manifest.name,
        made_for: (manifest.version, manifest.mod_loader),
        mods: manifest.mods,
        files,
    }
}

fn kept_files(pack: &PackDir) -> usize {
    std::fs::read_dir(pack.path().join(".quadrantHistory/files"))
        .unwrap()
        .count()
}

fn points(pack: &PackDir) -> Vec<u32> {
    History::of(pack).numbers().unwrap()
}

/// A pack of `a`, `b`, which is off, the resource pack `Look` and a jar that
/// nobody lists.
fn seeded() -> (tempfile::TempDir, PathBuf, PackDir) {
    let (dir, mc_folder) = setup_mc_folder();
    seed_pack(
        &mc_folder,
        vec![
            entry("a"),
            entry("b"),
            content(ModType::ResourcePack, "Look.zip"),
        ],
        &[
            ("a.jar", "a one"),
            ("b.jar.disabled", "b one"),
            ("mine.jar", "mine alone"),
            ("resourcepacks/Look.zip", "look"),
        ],
    );
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    (dir, mc_folder, pack)
}

fn install(pack: &PackDir, id: &str, file: &str, text: &str) {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("download");
    std::fs::write(&from, text).unwrap();
    let entry = online_mod(id, format!("https://example.invalid/{file}"));
    put_in_pack(pack, &from, file, entry).unwrap();
}

fn code(error: crate::Error) -> ErrorCode {
    ErrorCode::classify(&error).unwrap()
}

#[test]
fn every_change_goes_back_to_exactly_what_was_there_and_forth_again() {
    let (_dir, mc_folder, pack) = seeded();
    let mut states = vec![whole(&pack)];
    let mut note = |reason: Reason| {
        let now = whole(&pack);
        assert_ne!(states.last().unwrap(), &now, "{reason:?}");
        states.push(now);
        let latest = &history(&pack).unwrap()[0];
        assert_eq!(latest.reason, reason);
    };
    install(&pack, "a", "a2.jar", "a two");
    note(Reason::Updated);
    install(&pack, "c", "c.jar", "c");
    note(Reason::Installed);
    switch_mods(&pack, &[PackItem::of(&entry("b"))], true).unwrap();
    note(Reason::TurnedOn);
    delete_mods(
        &pack,
        &[
            PackItem::File("mine.jar".into()),
            PackItem::of(&content(ModType::ResourcePack, "Look.zip")),
        ],
    )
    .unwrap();
    note(Reason::Deleted);
    let change = PackChange {
        version: Some("1.21.1".into()),
        ..PackChange::default()
    };
    update_modpack(&mc_folder, None, "alpha", change).unwrap();
    note(Reason::Edited);

    // The point of a change is from before it.
    for point in (1..=5).rev() {
        let state = &states[point as usize - 1];
        let undo = go_back(&pack, point).unwrap().unwrap();
        assert_eq!(&whole(&pack), state, "point {point}");
        go_back(&pack, undo).unwrap();
        assert_eq!(&whole(&pack), states.last().unwrap());
    }
    assert!(
        history(&pack)
            .unwrap()
            .iter()
            .any(|change| change.reason == Reason::WentBack)
    );
}

#[test]
fn one_change_of_many_mods_makes_one_point_and_one_that_fails_none() {
    let (_dir, _, pack) = seeded();
    let all = pack.as_one(Reason::Repaired);
    assert_eq!(all.point(), None);
    install(&all, "a", "a2.jar", "a two");
    install(&all, "b", "b2.jar", "b two");
    switch_mods(&all, &[PackItem::of(&entry("b"))], true).unwrap();
    assert_eq!(all.point(), Some(1));
    assert_eq!(points(&pack), [1]);
    let changes = history(&pack).unwrap();
    assert_eq!(changes[0].reason, Reason::Repaired);
    assert_eq!(changes[0].changed.changed.len(), 2);

    switch_mods(&pack, &[PackItem::of(&entry("gone"))], true).unwrap_err();
    // It is on already, so this changes nothing.
    switch_mods(&pack, &[PackItem::of(&entry("b"))], true).unwrap();
    assert_eq!(history(&pack).unwrap().len(), 1);
    switch_mods(&pack, &[PackItem::of(&entry("b"))], false).unwrap();
    assert_eq!(
        points(&pack),
        [1, 3],
        "the one that changed nothing is gone"
    );
}

#[test]
fn the_same_file_again_is_no_change() {
    let (_dir, _, pack) = seeded();
    let again = pack.as_one(Reason::Updated);
    install(&pack, "a", "a2.jar", "a two");
    install(&again, "a", "a2.jar", "a two");
    assert_eq!(again.point(), None);
    assert_eq!(history(&pack).unwrap().len(), 1);
    install(&again, "a", "a2.jar", "a owt");
    assert_eq!(again.point(), Some(2));
    assert_eq!(history(&pack).unwrap().len(), 2);
}

#[test]
fn steps_keep_what_somebody_else_did_between_them() {
    let (_dir, _, pack) = seeded();
    let (one, other) = (pack.as_one(Reason::Updated), pack.as_one(Reason::Synced));
    install(&one, "a", "a2.jar", "a two");
    install(&other, "c", "c.jar", "c one");
    let both = whole(&pack);
    install(&one, "c", "c2.jar", "c two");
    assert_eq!(points(&pack), [1, 2, 3]);
    assert_eq!((one.point(), other.point()), (None, Some(2)));
    go_back(&pack, 3).unwrap();
    assert_eq!(whole(&pack), both);

    // Somebody who keeps no points.
    let (_dir, _, pack) = seeded();
    let one = pack.as_one(Reason::Updated);
    install(&one, "a", "a2.jar", "a two");
    std::fs::write(pack.path().join("c.jar"), "by hand").unwrap();
    install(&one, "c", "c.jar", "c");
    go_back(&pack, 2).unwrap();
    let c = std::fs::read_to_string(pack.path().join("c.jar")).unwrap();
    assert_eq!(c, "by hand");
}

#[test]
fn turning_mods_on_and_off_is_one_change() {
    let (_dir, _, pack) = seeded();
    let before = whole(&pack);
    let switch = |id: &str, on| switch_mods(&pack, &[PackItem::of(&entry(id))], on).unwrap();
    switch("a", false);
    assert_eq!(history(&pack).unwrap()[0].reason, Reason::TurnedOff);
    for _ in 0..40 {
        switch("b", true);
        switch("b", false);
    }
    switch("b", true);
    let changes = history(&pack).unwrap();
    assert_eq!((changes.len(), changes[0].reason), (1, Reason::Switched));
    let off = whole(&pack);
    go_back(&pack, changes[0].point).unwrap();
    assert_eq!(whole(&pack), before);
    go_back(&pack, *points(&pack).last().unwrap()).unwrap();
    assert_eq!(whole(&pack), off);

    // A file that came in between, or some time, makes another one.
    switch("a", true);
    let count = points(&pack).len();
    std::fs::write(pack.path().join("new.jar"), "new").unwrap();
    switch("a", false);
    assert_eq!(points(&pack).len(), count + 1);
    let history = History::of(&pack);
    let last = *points(&pack).last().unwrap();
    let mut record = history.read(last).unwrap();
    record.made -= SWITCHING;
    let record = serde_json::to_vec(&record).unwrap();
    std::fs::write(history.point_path(last), record).unwrap();
    switch("b", false);
    assert_eq!(points(&pack).len(), count + 2);
}

#[test]
fn a_change_that_came_to_nothing_does_not_keep_the_last_one_from_being_undone() {
    let (_dir, _, pack) = seeded();
    let before = whole(&pack);
    install(&pack, "a", "a2.jar", "a two");
    install(&pack, "a", "a2.jar", "a two");
    assert_eq!(points(&pack), [1, 2]);
    undo(&pack, 1).unwrap();
    assert_eq!(whole(&pack), before);
}

#[test]
fn only_the_last_change_is_undone() {
    let (_dir, _, pack) = seeded();
    install(&pack, "a", "a2.jar", "a two");
    install(&pack, "c", "c.jar", "c");
    assert_eq!(
        code(undo(&pack, 1).unwrap_err()),
        ErrorCode::ModpackChangedSince
    );
    assert_eq!(
        code(undo(&pack, 9).unwrap_err()),
        ErrorCode::HistoryPointMissing
    );
    assert_eq!(
        code(go_back(&pack, 9).unwrap_err()),
        ErrorCode::HistoryPointMissing
    );
    assert_eq!(undo(&pack, 2).unwrap(), Some(3));
    assert!(!pack.path().join("c.jar").exists());
    assert_eq!(go_back(&pack, 2).unwrap(), None, "it is that already");
}

#[test]
fn rules_go_back_too() {
    let (_dir, _, pack) = seeded();
    let lock = |locked| RulesChange {
        locked: Some(locked),
        ..RulesChange::default()
    };
    let item = [PackItem::of(&entry("a"))];
    set_rules(&pack, &item, lock(true)).unwrap();
    assert!(points(&pack).is_empty());
    delete_mods(&pack, &item).unwrap();
    assert!(!pack.rules_of(&entry("a")).locked);
    undo(&pack, 1).unwrap();
    assert!(pack.rules_of(&entry("a")).locked);
}

#[test]
fn a_change_happens_even_if_nothing_can_be_kept() {
    let (_dir, _, pack) = seeded();
    std::fs::write(pack.path().join(FOLDER), "in the way").unwrap();
    let all = pack.as_one(Reason::Updated);
    install(&all, "a", "a2.jar", "a two");
    assert_eq!(all.point(), None);
    assert!(pack.path().join("a2.jar").is_file());
}

#[test]
fn history_goes_where_its_modpack_goes_and_no_copy_has_it() {
    let (_dir, mc_folder, pack) = seeded();
    let before = whole(&pack);
    install(&pack, "a", "a2.jar", "a two");
    duplicate_modpack(&mc_folder, "alpha", "copy").unwrap();
    assert!(!modpack_path(&mc_folder, "copy").join(FOLDER).exists());

    let change = PackChange {
        name: Some("beta".into()),
        ..PackChange::default()
    };
    update_modpack(&mc_folder, None, "alpha", change).unwrap();
    let pack = PackDir::open(&mc_folder, "beta").unwrap();
    assert_eq!(history(&pack).unwrap().len(), 1, "a new name is no change");
    let deleted = delete_modpack(&mc_folder, None, "beta", ModpackPlaces::default()).unwrap();
    restore_modpack(&mc_folder, &deleted.id).unwrap();
    go_back(&pack, 1).unwrap();
    let after = whole(&pack);
    assert_eq!(after.name, "beta");
    assert_eq!((after.mods, after.files), (before.mods, before.files));
}

#[test]
fn going_back_is_an_edit_of_the_cloud_copy_it_belongs_to() {
    let (_dir, mc_folder, pack) = seeded();
    let linked = || pack.sync_info().and_then(|info| info.modpack_id);
    install(&pack, "a", "a2.jar", "a two");
    // Synced for the first time after that.
    set_modpack_sync_date(&mc_folder, 5, "alpha", Some("own")).unwrap();
    go_back(&pack, 1).unwrap();
    assert_eq!(linked().as_deref(), Some("own"));
    assert!(pack.changed_since_sync().unwrap());
    set_modpack_sync_date(&mc_folder, 6, "alpha", Some("own")).unwrap();
    assert!(!pack.changed_since_sync().unwrap());

    // Another modpack takes its place, with a cloud copy of its own.
    let replaced = pack.as_one(Reason::Replaced);
    install(&replaced, "a", "other.jar", "other");
    set_modpack_sync_date(&mc_folder, 7, "alpha", Some("other")).unwrap();
    let at = go_back(&pack, 1).unwrap().unwrap();
    assert_eq!(linked().as_deref(), Some("own"));
    assert_eq!(pack.sync_info().unwrap().last_synced, 6);
    go_back(&pack, at).unwrap();
    assert_eq!(linked().as_deref(), Some("other"));
    assert!(pack.path().join("other.jar").is_file());

    // The first one is here again by another name.
    seed_pack(&mc_folder, vec![], &[]);
    install(&pack, "a", "x.jar", "x");
    crate::test_support::seed_pack_named(&mc_folder, "again", vec![], &[]);
    set_modpack_sync_date(&mc_folder, 8, "again", Some("own")).unwrap();
    go_back(&pack, 1).unwrap();
    assert_eq!(linked(), None);
}

mod going_back;
mod kept_files;
