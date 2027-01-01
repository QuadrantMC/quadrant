//! What happens while a sync waits for the account.

use super::*;
use crate::modpacks::items::{PackItem, delete_mods};

#[tokio::test]
async fn what_is_written_during_a_sync_joins_what_it_brings() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(None, "Base", &[]);
    one.sync().await;
    two.sync().await;
    two.write(None, "From two", &[]);
    two.sync().await;

    one.write(Some("a"), "a", &[]);
    let pack = one.open();
    cloud.with(|kept| {
        kept.meanwhile = Some(Box::new(move |_| {
            change_note(&pack, None, |note| note.text = "Meanwhile".into()).unwrap();
        }));
    });
    one.sync().await;
    assert_eq!(one.text(None), "From two\n\nMeanwhile");
}

#[tokio::test]
async fn it_starts_again_after_another_process_synced() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.like("x", 1);
    computer.sync().await;
    computer.like("y", 2);
    let memory = computer.dir.path().join("library.json");
    cloud.with(|kept| {
        kept.gets = 0;
        kept.meanwhile = Some(Box::new(move |_| std::fs::remove_file(memory).unwrap()));
    });
    computer.sync().await;
    assert_eq!(cloud.with(|kept| kept.gets), 2);
    assert_eq!(computer.favorites(), ["x", "y"]);
}

#[tokio::test]
async fn what_a_later_quadrant_wrote_is_left_to_it() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.write(Some("a"), "Mine", &[]);
    let later = json!({ "note": { "text": ["a", "b"] } });
    cloud.with(|kept| kept.put("mod", &mod_key("a"), Some(later.clone())));
    computer.sync().await;
    assert_eq!(computer.text(Some("a")), "Mine");
    assert_eq!(cloud.note(&mod_key("a")).unwrap(), later["note"]);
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
async fn a_mod_that_goes_and_comes_during_a_sync_keeps_its_note() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    computer.write(Some("a"), "Precious", &[]);
    computer.sync().await;
    computer.like("x", 1);
    let pack = computer.open();
    cloud.with(|kept| {
        kept.meanwhile = Some(Box::new(move |_| {
            let manifest = std::fs::read(pack.path().join("modConfigV2.json")).unwrap();
            let a = PackItem::of(&named_mod("a"));
            delete_mods(&pack, &[a]).unwrap();
            std::fs::write(pack.path().join("modConfigV2.json"), manifest).unwrap();
        }));
    });
    computer.sync().await;
    computer.sync().await;
    assert_eq!(computer.text(Some("a")), "Precious");
    assert!(cloud.note(&mod_key("a")).is_some());
}
