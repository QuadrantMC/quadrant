use std::{collections::BTreeMap, path::Path};

use super::{back::go_back, *};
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
fn each_content_is_kept_once_and_takes_no_space_while_the_pack_has_it() {
    let (_dir, _, pack) = seeded();
    install(&pack, "a", "a2.jar", "a two");
    assert_eq!(kept_files(&pack), 4);
    install(&pack, "a", "a3.jar", "a one");
    // What came back is kept already, under whatever name and time it has.
    install(&pack, "c", "c.jar", "c");
    assert_eq!(kept_files(&pack), 5);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let mine = pack.path().join("mine.jar").metadata().unwrap();
        assert_eq!(mine.nlink(), 2);
        // Also once it was put back.
        delete_mods(&pack, &[PackItem::File("mine.jar".into())]).unwrap();
        undo(&pack, *points(&pack).last().unwrap()).unwrap();
        let again = pack.path().join("mine.jar").metadata().unwrap();
        assert_eq!((again.ino(), again.nlink()), (mine.ino(), 2));
    }
}

#[test]
fn old_points_go_with_the_files_that_only_they_need() {
    let (_dir, _, pack) = seeded();
    for number in 0..40 {
        install(&pack, "a", "a.jar", &format!("a number {number}"));
    }
    assert_eq!(points(&pack), (11..=40).collect::<Vec<_>>());
    assert_eq!(kept_files(&pack), 30 + 3);
    let history = History::of(&pack);
    history.prune(Utc::now(), Some(1)).unwrap();
    assert_eq!(points(&pack).len(), POINTS_KEPT_THEN);
    assert_eq!(kept_files(&pack), POINTS_KEPT_THEN + 3);
    let in_a_month = Utc::now() + TimeDelta::days(DAYS_KEPT);
    history
        .prune(in_a_month - TimeDelta::hours(1), None)
        .unwrap();
    assert_eq!(points(&pack).len(), POINTS_KEPT_THEN);
    history
        .prune(in_a_month + TimeDelta::hours(1), None)
        .unwrap();
    assert_eq!((points(&pack).len(), kept_files(&pack)), (0, 0));
    assert!(pack.path().join("mine.jar").is_file());
}

/// Stops going back to point 1 after `steps` files, as a crash would.
fn crash_after(pack: &PackDir, steps: usize) {
    let history = History::of(pack);
    history.keep(Reason::WentBack, false).unwrap();
    let note = r#"{"to":1,"link":"stays"}"#;
    std::fs::write(history.folder().join("goingBack.json"), note).unwrap();
    for name in ["a2.jar", "b2.jar.disabled", "resourcepacks/New.zip"]
        .into_iter()
        .take(steps)
    {
        std::fs::remove_file(pack.path().join(name)).unwrap();
    }
}

#[test]
fn what_a_crash_cut_short_is_finished_by_whoever_comes_next() {
    for steps in 0..=3 {
        let (_dir, mc_folder, pack) = seeded();
        let before = whole(&pack);
        let all = pack.as_one(Reason::Updated);
        install(&all, "a", "a2.jar", "a two");
        install(&all, "b", "b2.jar", "b two");
        let lock = all.lock().unwrap();
        all.change(&lock, Reason::AddedFiles);
        std::fs::write(pack.path().join("resourcepacks/New.zip"), "new").unwrap();
        drop(lock);
        crash_after(&pack, steps);
        tidy_histories(&mc_folder).unwrap();
        assert_eq!(whole(&pack), before, "after {steps} steps");
        assert!(!pack.path().join(".quadrantHistory/goingBack.json").exists());
        // And it can still be undone.
        go_back(&pack, 2).unwrap();
        assert!(pack.path().join("a2.jar").is_file());
    }
}

#[test]
fn a_way_back_that_fails_leaves_the_pack_as_it_was() {
    let (_dir, _, pack) = seeded();
    delete_mods(
        &pack,
        &[PackItem::of(&entry("a")), PackItem::File("mine.jar".into())],
    )
    .unwrap();
    // Something else has the place of a file that comes back.
    std::fs::create_dir(pack.path().join("mine.jar")).unwrap();
    std::fs::write(pack.path().join("mine.jar/x"), "x").unwrap();
    let before = whole(&pack);
    go_back(&pack, 1).unwrap_err();
    assert_eq!(whole(&pack), before);
    assert_eq!(history(&pack).unwrap().len(), 1);
    std::fs::remove_dir_all(pack.path().join("mine.jar")).unwrap();
    go_back(&pack, 1).unwrap();
    assert!(pack.path().join("mine.jar").is_file());
}

#[test]
fn a_file_that_somebody_wrote_into_is_not_passed_off_as_the_old_one() {
    let (_dir, _, pack) = seeded();
    install(&pack, "c", "c.jar", "c");
    std::fs::write(pack.path().join("a.jar"), "longer than it was").unwrap();
    let before = whole(&pack);
    assert_eq!(
        code(go_back(&pack, 1).unwrap_err()),
        ErrorCode::HistoryFileChanged
    );
    assert_eq!(whole(&pack), before);
    // What it is now is kept as that.
    install(&pack, "a", "a2.jar", "a two");
    undo(&pack, 2).unwrap();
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

#[test]
fn a_copy_where_no_link_can_be_made_is_known_again() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("a.jar"), dir.path().join("kept"));
    std::fs::write(&from, "a").unwrap();
    files::copy(&from, &to).unwrap();
    let time = |path: &Path| path.metadata().unwrap().modified().unwrap();
    assert_eq!(time(&from), time(&to));
    std::fs::write(&from, "b").unwrap();
    assert_eq!(std::fs::read_to_string(to).unwrap(), "a");
}

/// What it costs to keep a big modpack, for `--nocapture`. Only the first point
/// makes its files.
#[test]
fn three_hundred_mods_are_kept_without_reading_them() {
    let (_dir, mc_folder) = setup_mc_folder();
    let mods: Vec<_> = (0..300).map(|number| entry(&number.to_string())).collect();
    seed_pack(&mc_folder, mods, &[]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    for number in 0..300_u64 {
        // Sparse, as big as a mod is and each of another size.
        let file = std::fs::File::create(pack.path().join(format!("{number}.jar"))).unwrap();
        file.set_len((2 << 20) + number).unwrap();
    }
    for number in 0..3 {
        let started = std::time::Instant::now();
        switch_mods(&pack, &[PackItem::of(&entry("7"))], number % 2 == 1).unwrap();
        println!("change {number} took {:?}", started.elapsed());
    }
    let started = std::time::Instant::now();
    let changes = history(&pack).unwrap();
    println!("the history took {:?}", started.elapsed());
    assert_eq!((changes.len(), kept_files(&pack)), (3, 300));
}
