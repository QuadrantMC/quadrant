//! Which files a history has, for how long, and whether they are still what they were.

use super::*;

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
