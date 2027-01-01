//! What stays known: about a mod that is gone for a while, while nobody is
//! signed in or syncing is off, and when one modpack is in the way.

use super::{computers::Kept, *};
use crate::{
    models::ModLoader,
    modpacks::{
        edit::create_modpack,
        history,
        items::{PackItem, delete_mods},
    },
};

const SECOND: &str = "0190a0a0-0000-7000-8000-000000000002";

fn delete_and_undo(pack: &PackDir) {
    delete_mods(pack, &[PackItem::of(&named_mod("a"))]).unwrap();
    let point = history::history(pack).unwrap()[0].point;
    history::go_back(pack, point).unwrap();
}

/// The account of somebody else, which has nothing yet.
fn of_another(kept: &mut Kept) {
    kept.account = "user-2".into();
    kept.items.clear();
    kept.revision += 100;
}

#[tokio::test]
async fn a_mod_that_is_undone_during_its_first_sync_keeps_its_note() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(Some("a"), "Precious", &[]);
    let pack = one.open();
    cloud.with(|kept| kept.meanwhile = Some(Box::new(move |_| delete_and_undo(&pack))));
    for computer in [&one, &two, &one, &two] {
        computer.sync().await;
        assert_eq!(computer.text(Some("a")), "Precious");
    }
    assert!(cloud.note(&mod_key("a")).is_some());
}

#[tokio::test]
async fn what_wasnt_sent_of_a_note_comes_back_with_its_mod() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(Some("a"), "Unsent", &["t"]);
    delete_and_undo(&one.open());
    assert_eq!(one.text(Some("a")), "Unsent");
    one.sync().await;
    two.sync().await;

    one.write(Some("a"), "Edited", &["t"]);
    delete_mods(&one.open(), &[PackItem::of(&named_mod("a"))]).unwrap();
    assert_eq!(one.text(Some("a")), "");
    // Others get it, and change it while the mod is away here.
    one.sync().await;
    two.sync().await;
    assert_eq!(two.text(Some("a")), "Edited");
    two.write(Some("a"), "Edited by two", &["t"]);
    two.sync().await;
    one.sync().await;
    one.have_mods(&["a", "b"]);
    assert_eq!(one.text(Some("a")), "Edited by two");

    // And one that another computer deleted meanwhile is deleted.
    delete_mods(&one.open(), &[PackItem::of(&named_mod("a"))]).unwrap();
    two.write(Some("a"), "", &[]);
    two.sync().await;
    one.sync().await;
    one.have_mods(&["a", "b"]);
    one.sync().await;
    assert_eq!(one.text(Some("a")), "");
    assert!(cloud.note(&mod_key("a")).is_none());
}

#[tokio::test]
async fn the_same_account_again_goes_on_where_it_was() {
    let cloud = Cloud::start();
    let [one, mut two] = [Computer::new(), Computer::new()];
    one.write(None, "Base", &["old"]);
    one.like("x", 1);
    one.sync().await;
    two.sync().await;
    one.write(None, "Base, edited", &["new"]);
    one.unlike("x");
    one.sync().await;
    two.login = "again".into();
    two.settings.set(&SYNC_LIBRARY, false).unwrap();
    two.turn_on();
    two.sync().await;
    one.sync().await;
    for computer in [&one, &two] {
        assert_eq!(computer.text(None), "Base, edited");
        assert_eq!(computer.open().notes().pack.tags, ["new"]);
        assert!(computer.favorites().is_empty());
    }
    assert!(cloud.favorites().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn one_modpack_that_cant_be_written_keeps_no_other_from_syncing() {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt as _};
    let cloud = Cloud::start();
    let computer = Computer::new();
    cloud.with(|kept| kept.joined.insert(SECOND.into()));
    let mc_folder = computer.dir.path();
    create_modpack(mc_folder, "other", "1.21.1", ModLoader::Fabric).unwrap();
    let other = PackDir::open(mc_folder, "other").unwrap();
    let link = json!({ "last_synced": 1, "modpack_id": SECOND });
    std::fs::write(other.path().join("quadrantSync.json"), link.to_string()).unwrap();
    change_note(&other, None, |note| note.text = "Other".into()).unwrap();
    computer.write(None, "v1", &[]);
    computer.sync().await;

    let value = json!({ "note": { "text": "From elsewhere" } });
    cloud.with(|kept| kept.put("modpack", SECOND, Some(value)));
    let may_write = |mode| {
        std::fs::set_permissions(other.path(), Permissions::from_mode(mode)).unwrap();
    };
    may_write(0o555);
    for text in ["v2", "v3", ""] {
        computer.write(None, text, &[]);
        computer.sync().await;
        assert_eq!(computer.text(None), text);
        assert_eq!(other.notes().pack.text, "Other");
    }
    may_write(0o755);
    assert!(cloud.note(PACK).is_none());
    computer.sync().await;
    assert_eq!(other.notes().pack.text, "From elsewhere");
}

#[tokio::test]
async fn another_account_is_noticed_without_the_settings() {
    let cloud = Cloud::start();
    let mut one = Computer::new();
    one.like("x", 1);
    one.sync().await;
    // No notes yet that could tell.
    cloud.with(of_another);
    one.login = "second".into();
    one.settings.edit(Values::clear).unwrap();
    one.like("y", 2);
    assert_eq!(one.sync().await.why_off, Some(WhyOff::OtherAccount));
    assert!(cloud.favorites().is_empty());

    cloud.with(|kept| {
        of_another(kept);
        kept.account = "user-1".into();
    });
    one.turn_on();
    one.write(None, "Of the first", &[]);
    one.sync().await;
    cloud.with(of_another);
    one.login = "second".into();
    one.settings.edit(Values::clear).unwrap();
    assert_eq!(one.sync().await.why_off, Some(WhyOff::OtherAccount));
    // Nor with what was remembered.
    one.settings.edit(Values::clear).unwrap();
    one.library.forget().unwrap();
    assert_eq!(one.sync().await.why_off, Some(WhyOff::OtherAccount));
    assert!(cloud.note(PACK).is_none() && !one.is_on());
    one.turn_on();
    one.sync().await;
    one.sync().await;
    assert!(one.is_on() && cloud.note(PACK).is_some());
}

#[tokio::test]
async fn a_favorite_that_was_added_by_a_slow_clock_stays_too() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.like("x", 5);
    one.sync().await;
    one.unlike("x");
    two.like("x", 1);
    two.sync().await;
    one.sync().await;
    two.sync().await;
    assert_eq!(cloud.favorites(), ["modrinth:x"]);
    assert_eq!([&one, &two].map(Computer::favorites), [["x"], ["x"]]);
    let posts = cloud.with(|kept| kept.posts);
    for computer in [&one, &two] {
        computer.sync().await;
    }
    assert_eq!(
        cloud.with(|kept| kept.posts),
        posts,
        "nobody has more to say"
    );
}
