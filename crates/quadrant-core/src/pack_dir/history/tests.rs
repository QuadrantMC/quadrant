use std::{collections::BTreeMap, path::Path};

use super::{back::go_back, files::drive, swap::tests::BEFORE_STEP, *};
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

/// Goes back to `point` and crashes before the step `at` of moving files.
fn crash_at(pack: &PackDir, point: u32, at: usize) {
    BEFORE_STEP.set(Some(Box::new(move |step| {
        if step == at {
            panic!("a crash");
        }
    })));
    let going = std::panic::AssertUnwindSafe(|| go_back(pack, point));
    std::panic::catch_unwind(going).unwrap_err();
    BEFORE_STEP.set(None);
    assert!(is_unfinished(pack));
}

/// Changes the pack at a point 1 in a way that takes 8 steps to go back from.
fn changed_much(pack: &PackDir) {
    let all = pack.as_one(Reason::Updated);
    install(&all, "a", "a2.jar", "a two");
    install(&all, "b", "b2.jar", "b two");
    let lock = all.lock().unwrap();
    all.change(&lock, Reason::AddedFiles);
    std::fs::write(pack.path().join("resourcepacks/New.zip"), "new").unwrap();
    std::fs::remove_file(pack.path().join("mine.jar")).unwrap();
}

/// What a pack's folders have, except for its history.
fn names_in(pack: &PackDir) -> Vec<String> {
    let mut names = Vec::new();
    for sub in ["", "resourcepacks"] {
        for entry in std::fs::read_dir(pack.path().join(sub)).unwrap() {
            names.push(entry.unwrap().file_name().into_string().unwrap());
        }
    }
    names.retain(|name| name != FOLDER);
    names.sort();
    names
}

fn is_passing(name: &str) -> bool {
    name.starts_with(".quadrant-back-")
}

#[test]
fn what_a_crash_cut_short_is_finished_later() {
    for has_links in [true, false] {
        drive::HAS_LINKS.set(has_links);
        for at in 0..7 {
            let (_dir, mc_folder, pack) = seeded();
            let (before, names) = (whole(&pack), names_in(&pack));
            changed_much(&pack);
            let changed = whole(&pack);
            crash_at(&pack, 1, at);
            assert!(names_in(&pack).iter().any(|name| is_passing(name)));
            tidy_histories(&mc_folder, |_| false).unwrap();
            assert_eq!(whole(&pack), before, "after {at} steps");
            assert_eq!(names_in(&pack), names);
            assert!(!is_unfinished(&pack));
            assert_eq!(points(&pack), [1, 2], "what was there is in those");
            go_back(&pack, 2).unwrap();
            assert_eq!(whole(&pack), changed);
        }
    }
    drive::HAS_LINKS.set(true);
}

#[test]
fn a_file_that_came_after_a_crash_is_kept_before_it_goes() {
    let (_dir, _, pack) = seeded();
    let before = whole(&pack);
    changed_much(&pack);
    crash_at(&pack, 1, 4);
    let own = pack.path().join("own.jar");
    std::fs::write(&own, "the only one").unwrap();
    finish(&pack).unwrap();
    assert_eq!(whole(&pack), before);
    assert_eq!(points(&pack), [1, 2, 3]);
    go_back(&pack, 3).unwrap();
    assert_eq!(std::fs::read_to_string(&own).unwrap(), "the only one");
}

#[test]
fn nothing_goes_or_changes_while_a_way_back_cannot_be_finished() {
    let (_dir, mc_folder, pack) = seeded();
    let before = whole(&pack);
    changed_much(&pack);
    crash_at(&pack, 1, 4);
    std::fs::write(pack.path().join("own.jar"), "the only one").unwrap();
    let mixed = whole(&pack);
    // Nothing can be kept of it.
    drive::HAS_LINKS.set(false);
    drive::FREE.set(Some(0));
    assert_eq!(
        code(finish(&pack).unwrap_err()),
        ErrorCode::HistoryUnfinished
    );
    assert_eq!(whole(&pack).mods, mixed.mods);
    assert!(pack.path().join("own.jar").is_file());

    let refused = switch_mods(&pack, &[PackItem::of(&entry("a"))], false);
    assert_eq!(code(refused.unwrap_err()), ErrorCode::HistoryUnfinished);
    let change = |name: &str, version: Option<&str>| PackChange {
        name: Some(name.into()),
        version: version.map(Into::into),
        ..PackChange::default()
    };
    let refused = update_modpack(&mc_folder, None, "alpha", change("alpha", Some("1.0")));
    assert_eq!(code(refused.unwrap_err()), ErrorCode::HistoryUnfinished);
    // Its name and its place are another matter.
    update_modpack(&mc_folder, None, "alpha", change("beta", None)).unwrap();
    let deleted = delete_modpack(&mc_folder, None, "beta", ModpackPlaces::default()).unwrap();
    restore_modpack(&mc_folder, &deleted.id).unwrap();

    drive::HAS_LINKS.set(true);
    drive::FREE.set(None);
    let pack = PackDir::open(&mc_folder, "beta").unwrap();
    finish(&pack).unwrap();
    let after = whole(&pack);
    assert_eq!(after.name, "beta");
    assert_eq!((after.mods, after.files), (before.mods, before.files));
}

#[test]
fn a_game_that_runs_keeps_a_way_back_from_being_finished() {
    let (_dir, mc_folder, pack) = seeded();
    changed_much(&pack);
    crash_at(&pack, 1, 4);
    tidy_histories(&mc_folder, |name| name == "alpha").unwrap();
    assert!(is_unfinished(&pack));
}

#[test]
fn cleaning_leaves_the_points_that_a_way_back_needs() {
    let (_dir, _, pack) = seeded();
    let before = whole(&pack);
    changed_much(&pack);
    crash_at(&pack, 1, 4);
    let history = History::of(&pack);
    let much_later = Utc::now() + TimeDelta::days(3 * DAYS_KEPT);
    history.prune(much_later, Some(1)).unwrap();
    assert_eq!(points(&pack), [1, 2]);
    finish(&pack).unwrap();
    assert_eq!(whole(&pack), before);
    history.prune(much_later, Some(1)).unwrap();
    assert!(points(&pack).is_empty());
}

#[test]
fn a_way_back_that_leads_nowhere_any_more_keeps_nobody_waiting() {
    let (_dir, _, pack) = seeded();
    changed_much(&pack);
    let changed = whole(&pack);
    crash_at(&pack, 1, 4);
    std::fs::remove_file(History::of(&pack).point_path(1)).unwrap();
    finish(&pack).unwrap();
    assert_eq!(whole(&pack), changed, "it is where it came from");

    std::fs::write(pack.path().join(".quadrantHistory/goingBack.json"), "{").unwrap();
    finish(&pack).unwrap();
    assert_eq!(whole(&pack), changed);
    assert!(!is_unfinished(&pack));
}

#[test]
fn a_cut_short_way_back_to_another_cloud_copy_gets_its_link() {
    let (_dir, mc_folder, pack) = seeded();
    set_modpack_sync_date(&mc_folder, 5, "alpha", Some("own")).unwrap();
    install(&pack.as_one(Reason::Replaced), "a", "other.jar", "other");
    set_modpack_sync_date(&mc_folder, 7, "alpha", Some("other")).unwrap();
    crash_at(&pack, 1, 2);
    assert_eq!(
        pack.sync_info().unwrap().modpack_id.as_deref(),
        Some("other")
    );
    finish(&pack).unwrap();
    let info = pack.sync_info().unwrap();
    assert_eq!(
        (info.modpack_id.as_deref(), info.last_synced),
        (Some("own"), 5)
    );
}

#[test]
fn a_full_drive_leaves_everything_as_it_was() {
    drive::HAS_LINKS.set(false);
    let (_dir, _, pack) = seeded();
    changed_much(&pack);
    // Everything is kept already, and there is room for that alone.
    history(&pack).unwrap();
    go_back(&pack, 1).unwrap();
    go_back(&pack, 2).unwrap();
    let (changed, names) = (whole(&pack), names_in(&pack));
    drive::FREE.set(Some(0));
    assert_eq!(code(go_back(&pack, 1).unwrap_err()), ErrorCode::DiskFull);
    assert_eq!((whole(&pack), names_in(&pack)), (changed, names));
    assert!(!is_unfinished(&pack));
    // No more is asked for than the files take.
    drive::FREE.set(Some(1000));
    go_back(&pack, 1).unwrap();
    drive::FREE.set(None);
    drive::HAS_LINKS.set(true);
}

#[test]
fn a_way_back_is_given_up_without_any_space() {
    for blocked_at in 0..6 {
        drive::HAS_LINKS.set(false);
        let (_dir, _, pack) = seeded();
        changed_much(&pack);
        let (changed, names) = (whole(&pack), names_in(&pack));
        let coming = ["a.jar", "b.jar.disabled", "mine.jar"].map(|it| pack.path().join(it));
        let in_the_way = coming.clone();
        BEFORE_STEP.set(Some(Box::new(move |step| {
            drive::FREE.set(Some(0));
            if step == blocked_at {
                for path in &in_the_way {
                    let _ = std::fs::create_dir(path);
                }
            }
        })));
        let went = go_back(&pack, 1);
        BEFORE_STEP.set(None);
        drive::FREE.set(None);
        drive::HAS_LINKS.set(true);
        went.unwrap_err();
        for path in &coming {
            let _ = std::fs::remove_dir(path);
        }
        assert_eq!((whole(&pack), names_in(&pack)), (changed, names));
        assert!(!is_unfinished(&pack));
    }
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

/// Writes into a file without changing its size, as no time tells by itself.
fn write_into(path: &Path, text: &str) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    std::io::Write::write_all(&mut &file, text.as_bytes()).unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(9))
        .unwrap();
}

#[test]
fn another_content_of_the_same_size_is_not_passed_off_as_the_old_one() {
    let (_dir, _, pack) = seeded();
    install(&pack, "c", "c.jar", "c");
    write_into(&pack.path().join("mine.jar"), "MINE ALONE");
    assert_eq!(
        code(go_back(&pack, 1).unwrap_err()),
        ErrorCode::HistoryFileChanged
    );
    assert!(pack.path().join("c.jar").is_file());
}

#[test]
fn a_copied_minecraft_folder_still_goes_back() {
    let (_dir, _, pack) = seeded();
    delete_mods(&pack, &[PackItem::File("mine.jar".into())]).unwrap();
    for entry in std::fs::read_dir(pack.path().join(".quadrantHistory/files")).unwrap() {
        let file = std::fs::File::options()
            .write(true)
            .open(entry.unwrap().path());
        let now = std::time::SystemTime::now() + std::time::Duration::from_secs(9);
        file.unwrap().set_modified(now).unwrap();
    }
    // Which gives those that the pack has a point with their new times.
    install(&pack, "c", "c.jar", "c");
    go_back(&pack, 1).unwrap();
    assert!(pack.path().join("mine.jar").is_file());
}

#[test]
fn only_what_has_to_come_back_is_looked_at() {
    drive::HAS_LINKS.set(false);
    let (_dir, _, pack) = seeded();
    delete_mods(&pack, &[PackItem::of(&entry("a"))]).unwrap();
    let history = History::of(&pack);
    let kept = history.read(1).unwrap().state;
    let mine = kept.files.into_iter().find(|it| it.path == "mine.jar");
    let mine = history.files().join(mine.unwrap().into_id().unwrap());
    write_into(&mine, "MINE ALONE");
    undo(&pack, 1).unwrap();
    assert!(pack.path().join("a.jar").is_file());
    delete_mods(&pack, &[PackItem::File("mine.jar".into())]).unwrap();
    assert_eq!(
        code(go_back(&pack, 1).unwrap_err()),
        ErrorCode::HistoryFileChanged
    );
    drive::HAS_LINKS.set(true);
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
fn a_damaged_point_goes_when_it_is_old() {
    let (_dir, _, pack) = seeded();
    for number in 1..=4 {
        install(&pack, "a", "a.jar", &format!("a number {number}"));
    }
    let history = History::of(&pack);
    std::fs::write(history.point_path(2), "{").unwrap();
    let in_a_month = Utc::now() + TimeDelta::days(DAYS_KEPT);
    history
        .prune(in_a_month - TimeDelta::hours(1), None)
        .unwrap();
    assert_eq!(points(&pack), [1, 2, 3, 4]);
    history
        .prune(in_a_month + TimeDelta::hours(1), None)
        .unwrap();
    assert_eq!((points(&pack).len(), kept_files(&pack)), (0, 0));
}

#[cfg(unix)]
#[test]
fn a_link_out_of_the_minecraft_folder_is_only_made_again_if_it_was_there() {
    use std::os::unix::fs::symlink;

    let (_dir, mc_folder, pack) = seeded();
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("dev.jar");
    std::fs::write(&secret, "x").unwrap();
    let link = pack.path().join("dev.jar");
    symlink(&secret, &link).unwrap();
    symlink("../../shared.jar", pack.path().join("in.jar")).unwrap();
    std::fs::write(mc_folder.join("shared.jar"), "x").unwrap();
    switch_mods(&pack, &[PackItem::File("dev.jar".into())], false).unwrap();
    assert!(!link.exists());
    // Also when it was on its way.
    crash_at(&pack, 1, 1);
    finish(&pack).unwrap();
    assert_eq!(link.read_link().unwrap(), secret);

    delete_mods(&pack, &[PackItem::File("in.jar".into())]).unwrap();
    undo(&pack, *points(&pack).last().unwrap()).unwrap();
    assert!(pack.path().join("in.jar").is_symlink());

    std::fs::remove_file(&link).unwrap();
    assert_eq!(
        code(go_back(&pack, 1).unwrap_err()),
        ErrorCode::HistoryLinkOutside
    );
    assert!(!link.is_symlink());
    symlink(&secret, pack.path().join("dev.jar.disabled")).unwrap();
    go_back(&pack, 1).unwrap();
    assert!(link.is_symlink());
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
    files::copy(&from, &to, 0).unwrap();
    // Also one that nobody may write to.
    let mut read_only = from.metadata().unwrap().permissions();
    read_only.set_readonly(true);
    std::fs::set_permissions(&from, read_only.clone()).unwrap();
    let again = dir.path().join("again");
    files::copy(&from, &again, 0).unwrap();
    assert!(again.metadata().unwrap().permissions().readonly());
    std::fs::remove_file(&from).unwrap();
    std::fs::write(&from, "a").unwrap();
    let time = |path: &Path| path.metadata().unwrap().modified().unwrap();
    assert_eq!(time(&again), time(&to));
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
        install(&pack, "7", "7.jar", &format!("7 number {number}"));
        println!("change {number} took {:?}", started.elapsed());
    }
    let started = std::time::Instant::now();
    let changes = history(&pack).unwrap();
    println!("the history took {:?}", started.elapsed());
    assert_eq!((changes.len(), kept_files(&pack)), (3, 302));
}
