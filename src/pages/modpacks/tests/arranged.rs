//! How the list is arranged: its order, its groups and its icons. A page
//! without the launcher has them too.

use std::path::Path;

use gpui::{
    IntoElement, ParentElement as _, Render, TestAppContext, VisualTestContext, div, px, size,
};
use quadrant_core::entries::{
    EntryKey,
    groups::Groups,
    icons::{Icon, Icons},
    order::Order,
};

use super::*;
use crate::{
    arrangement::Arrangement,
    test_app::{at_rest, wait_for},
};

/// The page over modpacks for these Minecraft versions, by their names.
fn open(
    dir: &Path,
    packs: &[(&str, &str)],
    cx: &mut TestAppContext,
) -> (Entity<ModpacksPage>, VisualTestContext) {
    for (name, version) in packs {
        let folder = dir.join("mc/modpacks").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let manifest = serde_json::json!({
            "modConfigVersion": "2", "quadrantVersion": "", "name": name,
            "version": version, "modLoader": "Fabric", "mods": [],
        });
        std::fs::write(folder.join("modConfigV2.json"), manifest.to_string()).unwrap();
    }
    let (page, mut cx) = again(dir, cx);
    wait_shown("pack-0", &mut cx);
    (page, cx)
}

/// The page under the snackbar.
struct Over(Entity<ModpacksPage>);

impl Render for Over {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(self.0.clone())
            .child(snackbar::view(cx))
    }
}

/// The app started again.
fn again(dir: &Path, cx: &mut TestAppContext) -> (Entity<ModpacksPage>, VisualTestContext) {
    let (over, mut cx) = crate::test_app::open(dir, cx, |window, cx| {
        Over(cx.new(|cx| ModpacksPage::new(window, cx)))
    });
    cx.simulate_resize(size(px(1082.), px(1200.)));
    cx.update(|window, _| window.activate_window());
    wait_shown("order", &mut cx);
    let page = over.read_with(&cx, |over, _| over.0.clone());
    (page, cx)
}

fn is_shown(part: &'static str, cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    cx.debug_bounds(part).is_some()
}

#[track_caller]
fn wait_shown(part: &'static str, cx: &mut VisualTestContext) {
    wait_for(cx, part, |cx| is_shown(part, cx));
}

/// What a press on the row at `place` opens.
fn at(place: &'static str, page: &Entity<ModpacksPage>, cx: &mut VisualTestContext) -> String {
    press(place, cx);
    let title = page.read_with(cx, |page, cx| page.title(cx)).unwrap();
    page.update(cx, |page, cx| page.back(cx));
    at_rest(cx);
    title.to_string()
}

/// What is in the list, from its top.
fn order(page: &Entity<ModpacksPage>, cx: &mut VisualTestContext) -> Vec<String> {
    let rows = ["pack-0", "pack-1", "pack-2"].into_iter();
    let mut rows: Vec<_> = rows
        .filter_map(|row| Some((cx.debug_bounds(row)?.top(), row)))
        .collect();
    rows.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    rows.into_iter().map(|(_, row)| at(row, page, cx)).collect()
}

fn choose_order(order: &'static str, cx: &mut VisualTestContext) {
    pick("order", order, cx);
}

fn write(field: &'static str, text: &str, cx: &mut VisualTestContext) {
    press(field, cx);
    cx.simulate_keystrokes("secondary-a backspace");
    cx.simulate_input(text);
    cx.run_until_parked();
}

/// What `read` finds in the settings.
fn saved<T>(cx: &mut VisualTestContext, read: impl Fn(&quadrant_core::settings::Values) -> T) -> T {
    let host = cx.update(|_, cx| crate::backend::Backend::global(cx).host());
    read(&host.config_values().unwrap())
}

fn group_of(name: &str, cx: &mut VisualTestContext) -> Option<String> {
    let key = EntryKey::pack(name);
    saved(cx, |values| {
        Groups::read(values).of(&key).map(str::to_string)
    })
}

#[track_caller]
fn wait_in(group: Option<&str>, name: &str, cx: &mut VisualTestContext) {
    wait_for(cx, "the group", |cx| group_of(name, cx).as_deref() == group);
}

/// Puts the modpack of the row's menu `more` in the new group `group`.
fn put_in_new(more: &'static str, group: &str, cx: &mut VisualTestContext) {
    pick(more, "menu-group", cx);
    assert!(asks(cx));
    if is_shown("choose-new-group", cx) {
        press("choose-new-group", cx);
    }
    write("group-name", group, cx);
    press("confirm", cx);
    assert!(!asks(cx));
}

fn undo(cx: &mut VisualTestContext) {
    // The one before leaves first.
    wait_for(cx, "the way back", |cx| {
        at_rest(cx);
        is_shown("snackbar-undo", cx)
    });
    press("snackbar-undo", cx);
}

const PACKS: [(&str, &str); 3] = [("Create", "1.20.1"), ("alpha", "1.21.1"), ("Zeta", "1.9.4")];

#[gpui::test]
fn the_chosen_order_is_kept(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open(dir.path(), &PACKS, cx);
    assert_eq!(order(&page, &mut cx), ["alpha", "Create", "Zeta"]);
    choose_order("order-minecraft", &mut cx);
    assert_eq!(order(&page, &mut cx), ["alpha", "Create", "Zeta"]);
    press("order", &mut cx);
    assert!(!is_shown("order-time", &mut cx), "nothing is played here");
    assert!(!is_shown("show-groups", &mut cx), "there are none");
    assert!(is_shown("recently-deleted", &mut cx));
    cx.simulate_keystrokes("escape");

    let synced = |name: &str, at| LocalModpack {
        last_synced: at,
        ..(*local(name, None)).clone()
    };
    show_local(
        vec![synced("A", 1), synced("B", 3), synced("C", 2)],
        &mut cx,
    );
    choose_order("order-name", &mut cx);
    assert_eq!(order(&page, &mut cx), ["A", "B", "C"]);
    choose_order("order-last", &mut cx);
    assert_eq!(order(&page, &mut cx), ["B", "C", "A"]);

    choose_order("order-name", &mut cx);
    wait_for(&mut cx, "the choice", |cx| {
        saved(cx, Order::read) == Order::Name
    });
    let (page, mut cx) = again(dir.path(), &mut cx);
    show_local(
        vec![synced("A", 1), synced("B", 3), synced("C", 2)],
        &mut cx,
    );
    assert_eq!(order(&page, &mut cx), ["A", "B", "C"]);
}

#[gpui::test]
fn modpacks_are_grouped_under_headings_that_fold(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open(dir.path(), &PACKS, cx);
    choose_order("order-name", &mut cx);
    assert!(!is_shown("no-group", &mut cx), "no groups, no headings");
    put_in_new("more-2", "Old ones", &mut cx);
    wait_shown("group:Old ones", &mut cx);
    assert!(is_shown("no-group", &mut cx));
    at_rest(&mut cx);
    assert_eq!(order(&page, &mut cx), ["Zeta", "alpha", "Create"]);

    press("group:Old ones", &mut cx);
    at_rest(&mut cx);
    assert!(is_shown("group:Old ones", &mut cx));
    assert_eq!(order(&page, &mut cx), ["alpha", "Create"]);
    wait_for(&mut cx, "the fold", |cx| {
        saved(cx, |values| {
            Groups::read(values).is_folded(Some("Old ones"))
        })
    });
    let (page, mut cx) = again(dir.path(), &mut cx);
    wait_shown("pack-0", &mut cx);
    assert!(!is_shown("pack-2", &mut cx), "it stays folded");

    // What is moved there is seen.
    pick("more-0", "menu-group", &mut cx);
    press("choose-group:Old ones", &mut cx);
    press("confirm", &mut cx);
    at_rest(&mut cx);
    assert_eq!(order(&page, &mut cx), ["alpha", "Zeta", "Create"]);

    choose_order("show-groups", &mut cx);
    at_rest(&mut cx);
    assert!(!is_shown("group:Old ones", &mut cx) && !is_shown("no-group", &mut cx));
    assert_eq!(order(&page, &mut cx), ["alpha", "Create", "Zeta"]);
    choose_order("show-groups", &mut cx);
    at_rest(&mut cx);
    assert!(is_shown("group:Old ones", &mut cx));

    for more in ["more-0", "more-2"] {
        pick(more, "menu-group", &mut cx);
        press("choose-no-group", &mut cx);
        press("confirm", &mut cx);
        at_rest(&mut cx);
    }
    assert!(!is_shown("no-group", &mut cx), "a group is what is in it");
}

#[gpui::test]
fn a_group_is_renamed_and_removed_with_a_way_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), &PACKS, cx);
    choose_order("order-name", &mut cx);
    put_in_new("more-0", "First", &mut cx);
    wait_shown("group:First", &mut cx);
    pick("group-more:First", "group-rename", &mut cx);
    write("group-name", "  ", &mut cx);
    press("confirm", &mut cx);
    assert!(asks(&mut cx), "that is no name");
    write("group-name", "Second", &mut cx);
    press("confirm", &mut cx);
    wait_shown("group:Second", &mut cx);
    wait_in(Some("Second"), "alpha", &mut cx);

    pick("group-more:Second", "group-remove", &mut cx);
    assert!(!is_shown("group:Second", &mut cx) && is_shown("pack-0", &mut cx));
    wait_in(None, "alpha", &mut cx);
    undo(&mut cx);
    wait_in(Some("Second"), "alpha", &mut cx);
    wait_shown("group:Second", &mut cx);
}

#[gpui::test]
fn the_group_and_the_icon_follow_a_modpack(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), &PACKS[..1], cx);
    put_in_new("more-0", "Big", &mut cx);
    wait_in(Some("Big"), "Create", &mut cx);

    let picture = dir.path().join("mine.png");
    image::RgbaImage::from_pixel(600, 300, image::Rgba([200, 40, 40, 255]))
        .save(&picture)
        .unwrap();
    pick("more-0", "menu-look", &mut cx);
    write("entry-name", "Other", &mut cx);
    press("choose-picture", &mut cx);
    let text = dir.path().join("text.png");
    std::fs::write(&text, "no picture").unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![text]));
    wait_shown("wrong-picture", &mut cx);
    assert!(!is_shown("icon-picture", &mut cx));
    press("choose-picture", &mut cx);
    cx.simulate_path_prompt_response(|_| Some(vec![picture.clone()]));
    wait_shown("icon-picture", &mut cx);
    assert!(!is_shown("wrong-picture", &mut cx));
    std::fs::remove_file(&picture).unwrap();
    press("confirm", &mut cx);
    wait_for(&mut cx, "the dialog to close", |cx| !asks(cx));
    assert!(dir.path().join("mc/modpacks/Other").is_dir());

    let icon = |name: &str, cx: &mut VisualTestContext| {
        let key = EntryKey::pack(name);
        saved(cx, |values| Icons::read(values).of(&key).chosen.clone())
    };
    wait_for(&mut cx, "its icon", |cx| icon("Other", cx).is_some());
    let Some(Icon::Picture(kept)) = icon("Other", &mut cx) else {
        panic!("it has another icon");
    };
    let host = cx.update(|_, cx| crate::backend::Backend::global(cx).host());
    let copy = image::open(host.pictures().join(&kept)).unwrap();
    assert!(copy.width() <= 256 && copy.width() == copy.height());
    wait_in(Some("Big"), "Other", &mut cx);
    assert_eq!(icon("Create", &mut cx), None);

    pick("more-0", "menu-duplicate", &mut cx);
    write("copy-name", "Third", &mut cx);
    press("confirm", &mut cx);
    wait_shown("pack-1", &mut cx);
    assert_eq!(icon("Third", &mut cx), icon("Other", &mut cx));

    pick("more-0", "menu-delete", &mut cx);
    press("confirm", &mut cx);
    wait_for(&mut cx, "the deletion", |cx| !is_shown("pack-1", cx));
    assert_eq!(group_of("Other", &mut cx), None);
    undo(&mut cx);
    wait_shown("pack-1", &mut cx);
    wait_in(Some("Big"), "Other", &mut cx);
    assert_eq!(icon("Other", &mut cx), Some(Icon::Picture(kept)));
}

/// Another way to write the same folder, and the name of another modpack.
#[gpui::test]
fn a_modpack_cant_get_the_name_of_another(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), &PACKS, cx);
    choose_order("order-name", &mut cx);
    pick("more-0", "menu-look", &mut cx);
    write("entry-name", "zeta", &mut cx);
    assert!(is_shown("wrong-name", &mut cx));
    press("confirm", &mut cx);
    assert!(asks(&mut cx) && running(&mut cx).is_empty());
    write("entry-name", "Alpha", &mut cx);
    assert!(!is_shown("wrong-name", &mut cx));
    press("icon-look-2", &mut cx);
    press("confirm", &mut cx);
    wait_for(&mut cx, "the dialog to close", |cx| !asks(cx));
    let folders = || {
        let folders = std::fs::read_dir(dir.path().join("mc/modpacks")).unwrap();
        let names = folders.map(|folder| folder.unwrap().file_name().into_string().unwrap());
        names.collect::<Vec<_>>()
    };
    assert!(folders().contains(&"Alpha".to_string()));
    wait_for(&mut cx, "its icon", |cx| {
        let key = EntryKey::pack("Alpha");
        saved(cx, |values| {
            Icons::read(values).of(&key).chosen == Some(Icon::Look(2))
        })
    });
}

#[gpui::test]
fn only_what_is_seen_of_many_is_laid_out(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), &PACKS[..1], cx);
    let many = (0..500).map(|n| (*local(&format!("Pack {n:03}"), None)).clone());
    show_local(many.collect(), &mut cx);
    let packs = |from: usize, to: usize| (from..to).map(|n| EntryKey::pack(format!("Pack {n:03}")));
    cx.update(|_, cx| {
        Arrangement::change_groups(cx, move |groups| {
            for (group, keys) in [("One", packs(0, 200)), ("Two", packs(200, 400))] {
                for key in keys {
                    groups.put(&key, Some(group));
                }
            }
        });
    });
    wait_shown("group:One", &mut cx);
    assert!(is_shown("pack-0", &mut cx));
    assert!(!is_shown("pack-60", &mut cx) && !is_shown("no-group", &mut cx));
    press("group:One", &mut cx);
    at_rest(&mut cx);
    assert!(is_shown("group:Two", &mut cx) && is_shown("pack-200", &mut cx));
}

/// The icons of its mods are there to choose, and are what it has by itself.
#[gpui::test]
fn a_modpack_can_have_the_icons_of_its_mods(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), &PACKS[..1], cx);
    pick("more-0", "menu-look", &mut cx);
    assert!(is_shown("icon-name", &mut cx) && !is_shown("icon-mods", &mut cx));
    press("cancel", &mut cx);
    wait_for(&mut cx, "the dialog to close", |cx| !asks(cx));

    let manifest = dir.path().join("mc/modpacks/Create/modConfigV2.json");
    let mut written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    let mods = (0..4).map(|number| {
        serde_json::json!({
            "id": format!("mod-{number}"),
            "source": "ModSource.modRinth",
            "downloadUrl": format!("https://cdn.modrinth.com/data/{number}/mod-{number}.jar"),
            "modIconUrl": format!("https://cdn.modrinth.com/data/{number}/icon.png"),
        })
    });
    written["mods"] = mods.collect();
    std::fs::write(&manifest, written.to_string()).unwrap();
    cx.update(|_, cx| LocalPacks::changed(cx));
    wait_for(&mut cx, "its mods", |cx| {
        cx.update(|_, cx| {
            let packs = LocalPacks::global(cx);
            let packs = packs.read(cx);
            packs
                .named("Create")
                .is_some_and(|pack| pack.mods.len() == 4)
        })
    });
    pick("more-0", "menu-look", &mut cx);
    assert!(is_shown("icon-mods", &mut cx));
    press("icon-name", &mut cx);
    press("confirm", &mut cx);
    let chosen = |cx: &mut VisualTestContext| {
        let key = EntryKey::pack("Create");
        saved(cx, |values| Icons::read(values).of(&key).chosen.clone())
    };
    wait_for(&mut cx, "the drawn icon", |cx| {
        chosen(cx) == Some(Icon::Name)
    });
    pick("more-0", "menu-look", &mut cx);
    press("icon-mods", &mut cx);
    press("confirm", &mut cx);
    wait_for(&mut cx, "its mods' icons", |cx| {
        chosen(cx) == Some(Icon::Mods)
    });
}
