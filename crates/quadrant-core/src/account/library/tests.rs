//! What becomes of changes on several computers of one account.

mod computers;
mod limits;

use chrono::{DateTime, TimeDelta};
use serde_json::json;

use super::*;
use crate::{
    account::client::testing::{Api, MemorySecrets, client},
    favorites::Favorite,
    modpacks::notes::change_note,
    providers::Project,
    settings::Values,
};
use computers::{Cloud, Computer, NOTES, PACK, mod_key, named_mod};

#[tokio::test]
async fn what_one_computer_writes_is_on_the_other() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(None, "Pack", &["lan"]);
    one.write(Some("a"), "Mod", &[]);
    one.like("x", 1);
    let synced = one.sync().await;
    assert!(!synced.is_changed);
    assert_eq!(
        cloud.note(PACK).unwrap(),
        json!({ "text": "Pack", "tags": ["lan"] })
    );
    assert!(two.sync().await.is_changed);
    assert_eq!(
        (two.text(None), two.text(Some("a"))),
        ("Pack".into(), "Mod".into())
    );
    assert_eq!(two.favorites(), ["x"]);

    // What is deleted on one goes from the other, and only that.
    two.write(Some("a"), "", &[]);
    two.unlike("x");
    two.like("y", 2);
    two.sync().await;
    assert!(one.sync().await.is_changed);
    assert_eq!(
        (one.text(None), one.text(Some("a"))),
        ("Pack".into(), String::new())
    );
    assert_eq!(one.favorites(), ["y"]);

    // Then there is nothing to do, and the account isn't bothered.
    one.sync().await;
    two.sync().await;
    let before = cloud.with(|kept| (kept.posts, kept.gets, kept.lists));
    assert_eq!((one.sync().await, two.sync().await), Default::default());
    assert_eq!(
        cloud.with(|kept| (kept.posts, kept.gets, kept.lists)),
        before
    );
}

#[tokio::test]
async fn two_computers_that_edit_offline_lose_nothing() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(None, "Base", &["lan", "slow"]);
    one.write(Some("a"), "Base", &[]);
    one.write(Some("b"), "Base", &[]);
    one.sync().await;
    two.sync().await;

    one.write(None, "From one", &["lan"]);
    two.write(None, "From two", &["lan", "slow", "magic"]);
    // An edit against a deletion, both ways round.
    one.write(Some("a"), "", &[]);
    two.write(Some("a"), "Edited", &[]);
    one.write(Some("b"), "Edited", &[]);
    two.write(Some("b"), "", &[]);
    one.like("x", 1);
    two.like("y", 2);
    for computer in [&one, &two, &one] {
        computer.sync().await;
    }
    for computer in [&one, &two] {
        assert_eq!(computer.text(None), "From one\n\nFrom two");
        assert_eq!(computer.open().notes().pack.tags, ["lan", "magic"]);
        assert_eq!(computer.text(Some("a")), "Edited");
        assert_eq!(computer.text(Some("b")), "Edited");
        assert_eq!(computer.favorites(), ["x", "y"]);
    }
    assert_eq!(cloud.favorites().len(), 2);
}

#[tokio::test]
async fn a_first_sync_with_things_on_both_sides_keeps_all() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    for (computer, name) in [(&one, "one"), (&two, "two")] {
        computer.write(None, name, &[name]);
        computer.write(Some("a"), "Same", &[]);
        computer.like(name, 1);
        computer.like("both", 2);
    }
    two.write(Some("b"), "Only two", &[]);
    one.sync().await;
    two.sync().await;
    one.sync().await;
    for computer in [&one, &two] {
        assert_eq!(computer.text(None), "one\n\ntwo");
        assert_eq!(computer.text(Some("a")), "Same");
        assert_eq!(computer.text(Some("b")), "Only two");
        assert_eq!(computer.favorites(), ["both", "one", "two"]);
    }
    assert_eq!(cloud.favorites().len(), 3);
}

#[tokio::test]
async fn a_damaged_file_deletes_nothing_on_either_side() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.write(None, "Pack", &[]);
    computer.like("x", 1);
    computer.sync().await;
    let file = computer.pack().join(NOTES);
    let whole = std::fs::read(&file).unwrap();

    std::fs::write(&file, "{ \"pack\": {").unwrap();
    computer.like("y", 2);
    computer.sync().await;
    assert_eq!(cloud.note(PACK).unwrap()["text"], "Pack");
    assert_eq!(std::fs::read(&file).unwrap(), b"{ \"pack\": {");
    assert_eq!(cloud.favorites().len(), 2);
    // Repaired, it is the one that is remembered.
    std::fs::write(&file, &whole).unwrap();
    computer.write(None, "", &[]);
    computer.sync().await;
    assert_eq!(cloud.note(PACK), None);

    // Neither do a damaged manifest, damaged settings or a lost memory.
    computer.write(Some("a"), "Mod", &[]);
    computer.sync().await;
    let manifest = computer.pack().join("modConfigV2.json");
    std::fs::write(&manifest, "{").unwrap();
    computer.sync().await;
    assert!(cloud.note(&mod_key("a")).is_some());
    computer.have_mods(&["a", "b"]);
    computer.settings.edit(Values::clear).unwrap();
    computer.sync().await;
    assert_eq!(computer.favorites(), ["x", "y"]);
    for damaged in ["{", ""] {
        std::fs::write(computer.dir.path().join("library.json"), damaged).unwrap();
        computer.sync().await;
        assert_eq!(computer.favorites(), ["x", "y"]);
        assert_eq!(computer.text(Some("a")), "Mod");
    }
    assert_eq!(cloud.favorites().len(), 2);
}

#[tokio::test]
async fn an_answer_that_fails_changes_nothing_here() {
    let computer = {
        let cloud = Cloud::start();
        let computer = Computer::new();
        computer.write(None, "Pack", &[]);
        computer.like("x", 1);
        computer.sync().await;
        drop(cloud);
        computer
    };
    for (status, body) in [
        (200, ""),
        (200, "{}"),
        (200, "{\"items\":[\"secret"),
        (204, ""),
        (500, ""),
    ] {
        let api = Api::start();
        api.mock(|when, then| {
            when.path("/quadrant/library");
            then.status(status).body(body);
        });
        let error = computer.try_sync().await.unwrap_err();
        assert!(!format!("{error:#}").contains("secret"));
        assert_ne!(
            ErrorCode::classify(&error),
            Some(ErrorCode::LibraryUnavailable)
        );
        assert_eq!(computer.text(None), "Pack");
        assert_eq!(computer.favorites(), ["x"]);
    }
    // The list of the modpacks fails, which is asked for once a note is gone.
    let cloud = Cloud::start();
    cloud.api.reset();
    cloud.api.mock(|when, then| {
        when.path("/quadrant/library");
        then.status(200).json_body(json!({
            "account_id": "user-1", "revision": 9, "items": [],
        }));
    });
    assert!(computer.try_sync().await.is_err());
    assert_eq!(computer.text(None), "Pack");
}

#[tokio::test]
async fn an_api_without_the_library_is_known_as_such() {
    let api = Api::start();
    api.mock(|when, then| {
        when.path("/quadrant/library");
        then.status(404).body("Not found");
    });
    let computer = Computer::new();
    computer.like("x", 1);
    let error = computer.try_sync().await.unwrap_err();
    assert_eq!(
        ErrorCode::classify(&error),
        Some(ErrorCode::LibraryUnavailable)
    );
    assert!(!computer.dir.path().join("library.json").exists());
}

#[tokio::test]
async fn a_sync_that_was_cut_off_is_made_up_for() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(None, "Base", &[]);
    one.write(Some("a"), "Gone soon", &[]);
    one.sync().await;
    two.sync().await;
    one.write(None, "From one", &[]);
    one.sync().await;

    // The account has the changes, and this computer never hears of it.
    two.write(None, "From two", &[]);
    two.write(Some("a"), "", &[]);
    cloud.with(|kept| kept.cut_answers = 1);
    assert!(two.try_sync().await.is_err());
    assert_eq!(two.text(None), "From two");
    two.sync().await;
    one.sync().await;
    for computer in [&one, &two] {
        assert_eq!(computer.text(None), "From one\n\nFrom two");
        assert_eq!(computer.text(Some("a")), "");
    }

    // The notes are written here and what they were isn't.
    let memory = std::fs::read(two.dir.path().join("library.json")).unwrap();
    one.write(None, "Next", &[]);
    one.sync().await;
    two.sync().await;
    std::fs::write(two.dir.path().join("library.json"), memory).unwrap();
    two.sync().await;
    assert_eq!(two.text(None), "Next");
}

#[tokio::test]
async fn a_change_during_a_sync_stays() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(None, "Base", &[]);
    one.like("x", 1);
    one.sync().await;
    two.sync().await;
    two.write(None, "From two", &[]);
    two.write(Some("b"), "b", &[]);
    two.sync().await;

    // While one sends something, its user writes and somebody else syncs.
    one.write(Some("a"), "a", &[]);
    let (pack, settings) = (one.open(), one.settings.clone());
    cloud.with(|kept| {
        kept.meanwhile = Some(Box::new(move |kept| {
            change_note(&pack, None, |note| note.text = "Meanwhile".into()).unwrap();
            settings
                .edit(|values| drop(values.remove("favorites")))
                .unwrap();
            kept.put(
                "mod",
                &mod_key("a"),
                Some(json!({ "note": { "text": "c" } })),
            );
        }));
    });
    one.sync().await;
    assert_eq!(one.text(Some("a")), "c\n\na");
    assert_eq!(one.text(Some("b")), "b");
    one.sync().await;
    assert_eq!(one.text(None), "From two\n\nMeanwhile");
    assert_eq!(cloud.note(PACK).unwrap()["text"], "From two\n\nMeanwhile");
    assert!(cloud.favorites().is_empty() && one.favorites().is_empty());
}

#[tokio::test]
async fn a_modpack_that_the_account_leaves_keeps_its_notes_here() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.write(None, "Pack", &[]);
    computer.write(Some("a"), "Mod", &[]);
    computer.sync().await;
    cloud.with(|kept| kept.leave(PACK));
    assert!(!computer.sync().await.is_changed);
    assert_eq!(computer.text(None), "Pack");
    assert!(computer.library.is_not_ours(PACK));
    computer.write(None, "Pack 2", &[]);
    computer.sync().await;
    assert_eq!(cloud.note(PACK), None);

    // As a member again it has the notes of this computer.
    cloud.with(|kept| kept.joined.insert(PACK.into()));
    computer.sync().await;
    assert!(!computer.library.is_not_ours(PACK));
    assert_eq!(cloud.note(PACK).unwrap()["text"], "Pack 2");

    // Also when it left and came back without this computer seeing it.
    cloud.with(|kept| {
        kept.leave(PACK);
        kept.joined.insert(PACK.into());
    });
    computer.sync().await;
    assert_eq!(computer.text(Some("a")), "Mod");
    assert!(cloud.note(&mod_key("a")).is_some());
}

#[tokio::test]
async fn a_modpack_that_comes_back_gets_its_notes() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.write(None, "Old", &[]);
    computer.write(Some("a"), "Mod", &[]);
    computer.sync().await;
    let old = std::fs::read(computer.pack().join(NOTES)).unwrap();
    computer.write(None, "New", &[]);
    computer.sync().await;

    // Deleted and installed again before anybody synced.
    std::fs::remove_dir_all(computer.pack()).unwrap();
    computer.install();
    computer.sync().await;
    assert_eq!(computer.text(None), "New");
    assert_eq!(computer.text(Some("a")), "Mod");

    // A backup from before is no edit, so nothing newer goes for it.
    std::fs::write(computer.pack().join(NOTES), old).unwrap();
    computer.sync().await;
    assert_eq!(computer.text(None), "New\n\nOld");

    // A mod that was away for a while has its note still.
    computer.have_mods(&["b"]);
    computer.write(Some("b"), "b", &[]);
    computer.sync().await;
    assert!(cloud.note(&mod_key("a")).is_some());
    computer.have_mods(&["a", "b"]);
    computer.sync().await;
    assert_eq!(computer.text(Some("a")), "Mod");
}

#[tokio::test]
async fn another_account_gets_what_is_here_and_deletes_nothing() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.write(None, "First", &[]);
    computer.like("x", 1);
    computer.like("y", 2);
    computer.sync().await;
    computer.unlike("y");
    cloud.with(|kept| {
        kept.account = "user-2".into();
        kept.items.clear();
        let favorite = Favorite::new(&Project::from(&named_mod("z")), DateTime::UNIX_EPOCH);
        kept.put("favorite", "modrinth:z", Some(json!(favorite)));
        kept.cleared = Some(kept.revision);
    });
    let synced = computer.sync().await;
    assert!(!synced.is_cleared);
    assert_eq!(computer.favorites(), ["x", "z"]);
    assert_eq!(computer.text(None), "First");
    assert_eq!(cloud.favorites().len(), 2);

    // Whoever signs out while it runs gets nothing of it.
    cloud.with(|kept| kept.put("favorite", "modrinth:x", None));
    let sync = computer
        .library
        .sync(&computer.account, computer.sync_for(false));
    let error = sync.await.unwrap_err();
    assert!(crate::error::is_signed_out(&error));
    assert_eq!(computer.favorites(), ["x", "z"]);
}

#[tokio::test]
async fn deleting_everything_stops_every_computer_and_leaves_what_it_has() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(None, "Pack", &[]);
    one.like("x", 1);
    one.sync().await;
    two.sync().await;
    one.library
        .clear(&one.account, &one.settings)
        .await
        .unwrap();
    assert!(!one.settings.get(&SYNC_LIBRARY).unwrap());
    assert!(cloud.with(|kept| kept.items.is_empty()));
    two.write(Some("a"), "New", &[]);
    assert!(two.sync().await.is_cleared);
    assert!(!two.settings.get(&SYNC_LIBRARY).unwrap());
    assert!(cloud.with(|kept| kept.items.is_empty()));
    for computer in [&one, &two] {
        assert_eq!(computer.text(None), "Pack");
        assert_eq!(computer.favorites(), ["x"]);
    }
    // Turned on again, it is there again.
    assert!(!two.sync().await.is_cleared);
    assert_eq!(cloud.favorites(), ["modrinth:x"]);
}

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
