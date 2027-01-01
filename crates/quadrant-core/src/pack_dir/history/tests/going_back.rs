//! What is left of a modpack when going back is cut short or fails.

use super::{super::swap::tests::BEFORE_STEP, *};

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
