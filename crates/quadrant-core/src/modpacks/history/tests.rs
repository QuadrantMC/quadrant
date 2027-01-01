use super::*;
use crate::{
    models::ModType,
    modpacks::{
        edit::{PackChange, update_modpack},
        items::{PackItem, delete_mods, switch_mods},
    },
    test_support::{content, hashed, online_mod, seed_pack, setup_mc_folder},
};

fn names(mods: &[InstalledMod]) -> Vec<&str> {
    mods.iter().map(InstalledMod::display_name).collect()
}

#[test]
fn a_change_says_what_it_did_and_what_going_back_does_now() {
    let (_dir, mc_folder) = setup_mc_folder();
    let a = hashed(
        online_mod("a", "https://example.invalid/a.jar".into()),
        b"a",
    );
    let look = content(ModType::ResourcePack, "Look.zip");
    seed_pack(
        &mc_folder,
        vec![a.clone(), look.clone()],
        &[
            ("a.jar", "a"),
            ("mine.jar", "mine"),
            ("resourcepacks/Look.zip", "look"),
            ("resourcepacks/Own.zip", "own"),
        ],
    );
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    assert!(history(&pack).unwrap().is_empty());

    let items = [
        PackItem::of(&look),
        PackItem::File("mine.jar".into()),
        PackItem::File("resourcepacks/Own.zip".into()),
    ];
    switch_mods(&pack, &items, false).unwrap();
    delete_mods(&pack, &items[1..2]).unwrap();
    let change = PackChange {
        version: Some("1.21.1".into()),
        mod_loader: Some(ModLoader::Quilt),
        ..PackChange::default()
    };
    update_modpack(&mc_folder, None, "alpha", change).unwrap();

    let changes = history(&pack).unwrap();
    let [edited, deleted, turned_off] = &changes[..] else {
        panic!("{changes:?}");
    };
    assert_eq!(edited.reason, Reason::Edited);
    assert_eq!(edited.changed.version.as_ref().unwrap().to, "1.21.1");
    assert_eq!(edited.going_back.version.as_ref().unwrap().to, "1.20.1");
    assert!(edited.changed.changed.is_empty() && edited.changed.same == 3);

    assert_eq!(names(&deleted.changed.removed), ["mine.jar"]);
    assert_eq!(names(&deleted.going_back.added), ["mine.jar"]);
    assert_eq!(deleted.changed.removed[0].sha512, None);

    let off: Vec<_> = turned_off.changed.changed.iter().collect();
    assert_eq!(off.len(), 3);
    assert!(
        off.iter()
            .all(|it| it.is_off.as_ref().unwrap().to && !it.other_file)
    );
    let back = &turned_off.going_back;
    assert_eq!(names(&back.added), ["mine.jar"]);
    assert_eq!(back.changed.len(), 2);
    assert!(
        back.changed
            .iter()
            .all(|it| !it.is_off.as_ref().unwrap().to)
    );
    assert_eq!(back.mod_loader.as_ref().unwrap().to, ModLoader::Fabric);
}
