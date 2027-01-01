use std::path::Path;

use super::*;
use crate::{
    error::ErrorCode,
    give_up::GiveUp,
    models::{InstalledMod, LocalModpack, ModLoader, ModSource},
    modpacks::{
        duplicate::duplicate_modpack,
        edit::{PackChange, create_modpack, delete_modpack, restore_modpack, update_modpack},
        export::{Extras, export_modpack_to},
        get_modpack,
        items::delete_mods,
    },
    recently_deleted::ModpackPlaces,
    test_support::CollectingEvents,
};

fn sodium() -> InstalledMod {
    InstalledMod {
        name: "Sodium".into(),
        ..InstalledMod::minimal(
            "AANobbMI".into(),
            ModSource::Modrinth,
            "https://cdn.modrinth.com/data/AANobbMI/versions/1/sodium.jar".into(),
        )
    }
}

fn pack_with_sodium(mc: &Path) -> PackDir {
    create_modpack(mc, "Alpha", "1.21.1", ModLoader::Fabric).unwrap();
    let pack = PackDir::open(mc, "Alpha").unwrap();
    std::fs::write(pack.path().join("sodium.jar"), "jar").unwrap();
    pack.edit(|manifest| {
        manifest.mods.push(sodium());
        Ok(())
    })
    .unwrap();
    pack
}

fn write(pack: &PackDir, item: Option<&PackItem>, text: &str, tag: &str) -> Result<Note> {
    change_note(pack, item, |note| {
        note.text = text.into();
        note.add_tags(&[tag.into()]);
    })
}

async fn listed_as(mc: &Path, name: &str) -> LocalModpack {
    get_modpack(mc, name).await.unwrap().unwrap()
}

#[tokio::test]
async fn notes_follow_the_modpack_wherever_it_goes() {
    let dir = tempfile::tempdir().unwrap();
    let mc = dir.path();
    let pack = pack_with_sodium(mc);
    let item = PackItem::of(&sodium());
    write(&pack, None, "Evenings with Lena", "friends").unwrap();
    write(&pack, Some(&item), "For the old laptop", "performance").unwrap();
    let has_both = |modpack: &LocalModpack| {
        modpack.notes.pack.text == "Evenings with Lena"
            && modpack.matches("lena")
            && modpack.matches("friend")
            && modpack.mod_tags() == ["performance"]
            && modpack.notes.of(&sodium()).unwrap().text == "For the old laptop"
    };
    assert!(has_both(&listed_as(mc, "Alpha").await));

    duplicate_modpack(mc, "Alpha", "Copy").unwrap();
    assert!(has_both(&listed_as(mc, "Copy").await));
    let rename = PackChange {
        name: Some("Beta".into()),
        ..PackChange::default()
    };
    update_modpack(mc, None, "Alpha", rename).unwrap();
    assert!(has_both(&listed_as(mc, "Beta").await));
    let deleted = delete_modpack(mc, None, "Beta", ModpackPlaces::default()).unwrap();
    assert!(get_modpack(mc, "Beta").await.unwrap().is_none());
    restore_modpack(mc, &deleted.id).unwrap();
    assert!(has_both(&listed_as(mc, "Beta").await));
}

#[tokio::test]
async fn nobody_else_gets_the_notes() {
    let dir = tempfile::tempdir().unwrap();
    let mc = dir.path();
    let pack = pack_with_sodium(mc);
    write(&pack, None, "secret words", "secret").unwrap();
    write(
        &pack,
        Some(&PackItem::of(&sodium())),
        "secret words",
        "secret",
    )
    .unwrap();

    let listed = listed_as(mc, "Alpha").await;
    let shared: crate::models::InstalledModpack = listed.into();
    assert!(!serde_json::to_string(&shared).unwrap().contains("secret"));
    let manifest = std::fs::read_to_string(pack.path().join("modConfigV2.json")).unwrap();
    assert!(!manifest.contains("secret"));
    let archive = mc.join("export.zip");
    export_modpack_to(
        mc,
        "Alpha",
        &archive,
        Extras {
            off: true,
            server: true,
        },
        &GiveUp::default(),
        &CollectingEvents::default(),
    )
    .unwrap();
    let archive = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
    assert!(
        archive
            .file_names()
            .all(|name| !name.unwrap().starts_with('.'))
    );
}

#[test]
fn a_mod_takes_its_note_with_it_when_it_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let pack = pack_with_sodium(dir.path());
    let item = PackItem::of(&sodium());
    write(&pack, Some(&item), "why", "a").unwrap();
    delete_mods(&pack, std::slice::from_ref(&item)).unwrap();
    assert!(pack.notes().is_empty());
    let gone = write(&pack, Some(&item), "why", "a").unwrap_err();
    assert_eq!(ErrorCode::classify(&gone), Some(ErrorCode::ModMissing));
}

#[test]
fn a_note_that_is_refused_leaves_the_one_there_was() {
    let dir = tempfile::tempdir().unwrap();
    let pack = pack_with_sodium(dir.path());
    write(&pack, None, "short", "a").unwrap();
    write(&pack, None, &"a".repeat(2001), "a").unwrap_err();
    assert_eq!(pack.notes().pack.text, "short");
    // The manifest has nothing to do with it.
    std::fs::write(pack.path().join("modConfigV2.json"), "{").unwrap();
    write(&pack, None, "broken since the update", "b").unwrap();
    assert_eq!(pack.notes().pack.tags, ["a", "b"]);
}

#[test]
fn what_is_in_the_file_is_only_lost_when_it_is_changed() {
    let dir = tempfile::tempdir().unwrap();
    let pack = pack_with_sodium(dir.path());
    let file = pack.path().join(".quadrantNotes.json");
    let item = PackItem::of(&sodium());
    let long = "a".repeat(5000);
    let written = serde_json::json!({
        "since": 2030,
        "pack": { "text": long, "color": "red" },
        "mods": [{ "source": "somewhere new", "id": 5, "text": "later" }],
    });
    std::fs::write(&file, written.to_string()).unwrap();
    let as_written = std::fs::read(&file).unwrap();
    assert_eq!(pack.notes().pack.text, long);

    change_note(&pack, None, |_| {}).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), as_written, "nothing changed");
    write(&pack, Some(&item), "why", "a").unwrap();
    change_note(&pack, None, |note| note.add_tags(&["b".into()])).unwrap();
    delete_mods(&pack, &[item]).unwrap();
    let mut expected = written;
    expected["pack"]["tags"] = serde_json::json!(["b"]);
    let now: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(now, expected);
}

#[test]
fn a_damaged_file_is_set_aside_and_one_that_cant_be_read_stops_the_change() {
    let dir = tempfile::tempdir().unwrap();
    let pack = pack_with_sodium(dir.path());
    let file = pack.path().join(".quadrantNotes.json");
    std::fs::write(&file, "{ \"pack\": { \"text\": \"cut o").unwrap();
    assert!(pack.notes().is_empty());
    change_note(&pack, None, |note| note.text = "again".into()).unwrap();
    assert_eq!(pack.notes().pack.text, "again");
    let aside = pack.path().join(".quadrantNotes-damaged.json");
    assert!(std::fs::read_to_string(aside).unwrap().contains("cut o"));
    change_note(&pack, None, |note| *note = Note::default()).unwrap();
    assert!(!file.exists());

    // A folder can't be read as a file.
    std::fs::create_dir(&file).unwrap();
    assert!(change_note(&pack, None, |note| note.text = "more".into()).is_err());
    assert!(delete_mods(&pack, &[PackItem::of(&sodium())]).is_err());
    assert!(file.exists() && pack.path().join("sodium.jar").exists());
}
