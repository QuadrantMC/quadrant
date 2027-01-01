//! What is missing somewhere although the user didn't delete it, and what can't
//! be read.

use super::*;
use crate::{
    models::Note,
    modpacks::{
        history,
        items::{PackItem, delete_mods},
        notes::save_note,
    },
};

#[tokio::test]
async fn a_server_brought_back_from_a_backup_gets_what_it_lost() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(None, "In the backup", &[]);
    one.like("x", 1);
    one.sync().await;
    let (items, revision) = cloud.with(|kept| (kept.items.clone(), kept.revision));
    one.like("y", 2);
    one.write(None, "Edited", &[]);
    one.write(Some("a"), "After it", &[]);
    one.sync().await;
    two.sync().await;
    cloud.with(|kept| (kept.items, kept.revision) = (items, revision));
    for computer in [&one, &two, &one] {
        computer.sync().await;
        assert_eq!(computer.favorites(), ["x", "y"]);
        assert_eq!(computer.text(Some("a")), "After it");
        assert!(computer.text(None).contains("Edited"));
    }
    assert_eq!(cloud.favorites(), ["modrinth:x", "modrinth:y"]);
}

#[tokio::test]
async fn an_etag_is_only_sent_for_its_own_account() {
    let cloud = Cloud::start();
    let mut computer = Computer::new();
    computer.sync().await;
    computer.sync().await;
    assert_eq!(cloud.with(|kept| kept.gets), 1);
    let secrets = MemorySecrets::signed_in();
    secrets.set_secret("accountToken", "another").unwrap();
    computer.account = client(&secrets).pinned().unwrap();
    computer.sync().await;
    assert_eq!(cloud.with(|kept| kept.gets), 2);
}

#[tokio::test]
async fn a_backup_that_others_wrote_to_since_deletes_nothing() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    cloud.with(|kept| kept.epoch = Some("before".into()));
    one.like("x", 1);
    one.sync().await;
    // Older than what is synced later, and not about it.
    cloud.with(|kept| kept.cleared = Some(1));
    let (items, revision) = cloud.with(|kept| (kept.items.clone(), kept.revision));
    one.like("y", 2);
    one.write(None, "Pack", &[]);
    one.sync().await;
    two.sync().await;
    cloud.with(|kept| {
        (kept.items, kept.revision) = (items, revision + 100);
        kept.epoch = Some("after".into());
    });
    for computer in [&one, &two, &one] {
        computer.sync().await;
        assert!(computer.is_on());
        assert_eq!(computer.favorites(), ["x", "y"]);
        assert_eq!(computer.text(None), "Pack");
    }
    assert_eq!(cloud.favorites().len(), 2);
}

#[tokio::test]
async fn a_backup_from_after_a_deletion_gets_what_came_later() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    cloud.with(|kept| kept.epoch = Some("before".into()));
    computer.like("x", 1);
    computer.sync().await;
    cloud.with(|kept| {
        kept.items.clear();
        kept.cleared = Some(1_000);
        kept.revision = 1_000;
        kept.epoch = Some("after".into());
    });
    assert!(computer.sync().await.why_off.is_none());
    assert!(computer.is_on());
    assert_eq!(cloud.favorites(), ["modrinth:x"]);
}

#[tokio::test]
async fn deleting_everything_during_a_sync_deletes_nothing_here() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.write(None, "Pack", &[]);
    computer.like("x", 1);
    computer.sync().await;
    computer.like("new", 2);
    cloud.with(|kept| {
        kept.meanwhile = Some(Box::new(|kept| {
            kept.revision += 1;
            kept.items.clear();
            kept.cleared = Some(kept.revision);
        }));
    });
    computer.sync().await;
    assert_eq!(computer.sync().await.why_off, Some(WhyOff::Cleared));
    assert!(!computer.is_on());
    assert_eq!(computer.favorites(), ["new", "x"]);
    assert_eq!(computer.text(None), "Pack");
}

#[tokio::test]
async fn a_computer_that_remembers_nothing_puts_nothing_back_after_a_deletion() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.like("x", 1);
    computer.sync().await;
    computer.library.forget().unwrap();
    cloud.with(|kept| {
        kept.revision += 1;
        kept.items.clear();
        kept.cleared = Some(kept.revision);
    });
    assert_eq!(computer.sync().await.why_off, Some(WhyOff::Cleared));
    assert!(cloud.favorites().is_empty() && !computer.is_on());
    assert_eq!(computer.favorites(), ["x"]);
    computer.turn_on();
    computer.sync().await;
    assert!(computer.is_on());
    assert_eq!(cloud.favorites(), ["modrinth:x"]);
    computer.sync().await;
    assert!(computer.is_on());
}

#[tokio::test]
async fn a_mod_that_comes_back_before_the_sync_brings_its_note() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(Some("a"), "Precious", &[]);
    one.write(Some("b"), "Also", &[]);
    one.sync().await;
    two.sync().await;
    let manifest = std::fs::read(one.pack().join("modConfigV2.json")).unwrap();
    let a = PackItem::of(&named_mod("a"));
    delete_mods(&one.open(), std::slice::from_ref(&a)).unwrap();
    assert_eq!(one.text(Some("a")), "");
    std::fs::write(one.pack().join("modConfigV2.json"), &manifest).unwrap();
    one.sync().await;
    two.sync().await;
    for computer in [&one, &two] {
        assert_eq!(computer.text(Some("a")), "Precious");
    }

    // Back from the history.
    delete_mods(&one.open(), &[a]).unwrap();
    let point = history::history(&one.open()).unwrap()[0].point;
    history::go_back(&one.open(), point).unwrap();
    assert_eq!(one.text(Some("a")), "");
    one.sync().await;
    two.sync().await;
    for computer in [&one, &two] {
        assert_eq!(computer.text(Some("a")), "Precious");
    }

    // Two changes of the modpack one after another, and back before both.
    let pack = one.open();
    let [both, only_b] = [vec![named_mod("a"), named_mod("b")], vec![named_mod("b")]];
    let lock = pack.lock().unwrap();
    pack.carry_rules(&lock, &both, &only_b).unwrap();
    pack.carry_rules(&lock, &only_b, &only_b).unwrap();
    drop(lock);
    assert_eq!(one.text(Some("a")), "");
    one.sync().await;
    two.sync().await;
    assert_eq!(two.text(Some("a")), "Precious");
    assert_eq!(one.text(Some("a")), "Precious");

    // Deleting the note still does.
    one.write(Some("a"), "", &[]);
    one.sync().await;
    two.sync().await;
    assert_eq!(two.text(Some("a")), "");
    assert!(cloud.note(&mod_key("a")).is_none());
}

#[tokio::test]
async fn what_came_while_somebody_wrote_stays() {
    let _cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    let note = |text: &str| Note {
        text: text.into(),
        tags: Vec::new(),
    };
    one.write(None, "Base", &[]);
    one.sync().await;
    two.sync().await;
    two.write(None, "From two", &[]);
    two.sync().await;
    one.sync().await;
    save_note(&one.open(), None, &note("Base"), &note("Mine")).unwrap();
    one.sync().await;
    two.sync().await;
    assert_eq!(two.text(None), "From two\n\nMine");
}

#[tokio::test]
async fn what_a_later_quadrant_wrote_beside_a_note_stays() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    let later = json!({ "note": { "text": "a", "color": "red" }, "later": 1 });
    cloud.with(|kept| kept.put("modpack", PACK, Some(later)));
    computer.sync().await;
    computer.write(None, "b", &["new"]);
    computer.sync().await;
    let value = cloud.with(|kept| kept.items.values().next().unwrap().0.clone());
    let expected = json!({ "note": { "text": "b", "tags": ["new"], "color": "red" }, "later": 1 });
    assert_eq!(value, expected);
}

#[tokio::test]
async fn what_cant_be_read_isnt_deleted() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.like("x", 1);
    computer.write(None, "Pack", &[]);
    computer.write(Some("a"), "Mod", &[]);
    computer.sync().await;
    let set = |favorites: serde_json::Value| {
        let edit = |values: &mut Values| drop(values.insert("favorites".into(), favorites));
        computer.settings.edit(edit).unwrap();
    };
    let stored = computer.settings.entries().unwrap()["favorites"].clone();
    let mut broken = stored.clone();
    broken[0]["name"] = json!(5);
    let file = computer.pack().join(NOTES);
    let notes = std::fs::read_to_string(&file).unwrap();
    let broken_notes = notes.replace("\"Pack\"", "5").replace("\"Mod\"", "5");
    std::fs::write(&file, broken_notes).unwrap();
    for favorites in [json!("oops"), broken, json!([5])] {
        set(favorites.clone());
        computer.sync().await;
        assert_eq!(cloud.favorites(), ["modrinth:x"]);
        assert_eq!(cloud.note(PACK).unwrap()["text"], "Pack");
        assert_eq!(cloud.note(&mod_key("a")).unwrap()["text"], "Mod");
        assert_eq!(computer.settings.entries().unwrap()["favorites"], favorites);
    }
    // One is added to what can't be read, which then is gone here.
    set(json!("oops"));
    computer.like("new", 2);
    computer.sync().await;
    assert_eq!(computer.favorites(), ["new", "x"]);
    std::fs::write(&file, notes).unwrap();
    computer.unlike("x");
    computer.sync().await;
    assert_eq!(cloud.favorites(), ["modrinth:new"]);
}

#[tokio::test]
async fn what_others_wrote_comes_although_nothing_can_be_sent() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.like("x", 1);
    one.write(None, "From one", &[]);
    one.sync().await;
    two.like("y", 2);
    for status in [429, 403, 500] {
        cloud.with(|kept| kept.fail_with = Some(status));
        assert!(two.try_sync().await.unwrap().failed.is_some());
        assert_eq!(two.favorites(), ["x", "y"]);
        assert_eq!(two.text(None), "From one");
    }
    cloud.with(|kept| kept.fail_with = None);
    two.sync().await;
    assert_eq!(cloud.favorites().len(), 2);
}

#[tokio::test]
async fn what_the_account_refuses_isnt_sent_again_until_it_changes() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.write(Some("a"), "invalid", &[]);
    computer.write(Some("b"), "Fine", &[]);
    computer.sync().await;
    assert!(cloud.note(&mod_key("b")).is_some());
    let posts = cloud.with(|kept| kept.posts);
    computer.sync().await;
    assert_eq!(cloud.with(|kept| kept.posts), posts);
    computer.write(Some("a"), "Better", &[]);
    computer.sync().await;
    assert!(cloud.note(&mod_key("a")).is_some());
}

#[tokio::test]
async fn a_note_says_where_it_is() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.write(None, "Pack", &[]);
    assert_eq!(computer.place(None), Place::NotYet);
    computer.sync().await;
    assert_eq!(computer.place(None), Place::Account);
    assert_eq!(computer.place(Some("a")), Place::Account);
    computer.write(Some("a"), "Mod", &[]);
    cloud.with(|kept| kept.fail_with = Some(500));
    drop(computer.try_sync().await);
    assert_eq!(computer.place(Some("a")), Place::NotYet);

    // A copy of the folder has the same link, and only one of both is synced.
    let (mc_folder, pack) = (computer.dir.path(), computer.pack());
    let copy = pack.with_file_name("pack copy");
    std::fs::create_dir(&copy).unwrap();
    for file in ["modConfigV2.json", "quadrantSync.json", NOTES] {
        std::fs::copy(pack.join(file), copy.join(file)).unwrap();
    }
    let copy = PackDir::open(mc_folder, "pack copy").unwrap();
    let place = computer.library.place_of(mc_folder, &copy, None);
    assert_eq!(place, Place::Never);
    assert_eq!(computer.place(None), Place::Account);
}

#[tokio::test]
async fn a_tag_that_both_had_is_known_as_one() {
    let _cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(None, "One", &["lan", "old"]);
    two.write(None, "Two", &["LAN", "new"]);
    one.sync().await;
    two.sync().await;
    let tags = two.open().notes().pack.tags;
    assert_eq!(tags, ["lan", "old", "new"]);
    // So it knows what it changes, and nothing comes back.
    two.write(None, "", &[]);
    two.sync().await;
    one.sync().await;
    assert_eq!([&one, &two].map(|it| it.text(None)), ["", ""]);
}

#[tokio::test]
async fn nothing_is_left_of_a_note_that_lost_its_halves_on_two_computers() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(None, "Text", &["lan"]);
    one.sync().await;
    two.sync().await;
    one.write(None, "", &["lan"]);
    two.write(None, "Text", &[]);
    one.sync().await;
    two.sync().await;
    one.sync().await;
    assert!(cloud.note(PACK).is_none());
    assert_eq!([&one, &two].map(|it| it.text(None)), ["", ""]);
    one.write(None, "Again", &[]);
    one.sync().await;
    two.sync().await;
    assert_eq!(two.text(None), "Again");
}

#[tokio::test]
async fn turning_it_on_before_a_deletion_is_heard_of_deletes_nothing_here() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.like("x", 1);
    computer.write(None, "Pack", &[]);
    computer.sync().await;
    cloud.with(|kept| {
        kept.items.clear();
        kept.revision += 1;
        kept.cleared = Some(kept.revision);
    });
    computer.turn_on();
    assert!(computer.sync().await.why_off.is_none());
    assert!(computer.is_on());
    assert_eq!(computer.favorites(), ["x"]);
    assert_eq!(computer.text(None), "Pack");
    assert_eq!(cloud.favorites().len(), 1);
}

#[tokio::test]
async fn a_favorite_that_was_added_after_somebody_removed_it_stays() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.like("x", 1);
    one.sync().await;
    one.unlike("x");
    // It didn't know yet that the account has it.
    two.like("x", 2);
    two.sync().await;
    one.sync().await;
    two.sync().await;
    assert_eq!(cloud.favorites().len(), 1);
    assert_eq!([&one, &two].map(Computer::favorites), [["x"], ["x"]]);
}
