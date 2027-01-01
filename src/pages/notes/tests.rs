use std::path::Path;

use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;

use crate::{
    backend::Backend,
    local_packs::LocalPacks,
    pages::modpacks::ModpacksPage,
    test_app::{self, click, press, wait_for},
};

/// The list with the modpacks Alpha and Beta, in which there are no mods.
fn open(
    features: &[&str],
    dir: &Path,
    cx: &mut TestAppContext,
) -> (Entity<ModpacksPage>, VisualTestContext) {
    for name in ["Alpha", "Beta"] {
        let pack = dir.join("mc/modpacks").join(name);
        std::fs::create_dir_all(&pack).unwrap();
        let manifest = json!({
            "name": name, "version": "1.21.1", "modLoader": "Fabric", "modConfigVersion": "2",
            "mods": [],
        });
        std::fs::write(pack.join("modConfigV2.json"), manifest.to_string()).unwrap();
    }
    let (page, mut cx) = test_app::open_showing(features, dir, cx, ModpacksPage::new);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(900.)));
    cx.update(|window, cx| {
        window.activate_window();
        LocalPacks::changed(cx);
    });
    wait_for(&mut cx, "the modpacks", |cx| shows("pack-1", cx));
    (page, cx)
}

fn shows(part: &'static str, cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    cx.debug_bounds(part).is_some()
}

fn write(text: &str, tags: &str, cx: &mut VisualTestContext) {
    click(cx, "note-text");
    cx.simulate_input(text);
    click(cx, "note-tags");
    cx.simulate_input(tags);
}

fn note_of(name: &str, cx: &mut VisualTestContext) -> (String, Vec<String>) {
    cx.update(|_, cx| {
        let packs = LocalPacks::global(cx);
        let note = packs.read(cx).named(name).unwrap().notes.pack.clone();
        (note.text, note.tags)
    })
}

fn a_tag_on_a_card_finds_the_modpack(features: &[&str], cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(features, dir.path(), cx);
    let cx = &mut cx;
    click(cx, "more-0");
    click(cx, "menu-note");
    write("No shaders, for the old laptop", "Lan, quests", cx);
    click(cx, "confirm");
    wait_for(cx, "the tag", |cx| shows("tag-Lan", cx));
    let tags = vec!["Lan".to_string(), "quests".to_string()];
    let said = "No shaders, for the old laptop".to_string();
    assert_eq!(note_of("Alpha", cx), (said, tags));

    // It is offered to the next one, so that both get the same.
    click(cx, "more-1");
    click(cx, "menu-note");
    assert!(shows("offered-tags", cx));
    click(cx, "cancel");

    // Only what has that very tag is found.
    click(cx, "more-1");
    click(cx, "menu-note");
    write("Lan", "Lan at home", cx);
    click(cx, "confirm");
    wait_for(cx, "the other tag", |cx| shows("tag-Lan at home", cx));

    click(cx, "tag-Lan");
    wait_for(cx, "the other one to go", |cx| !shows("pack-1", cx));
    assert!(shows("tag-Lan", cx));
    click(cx, "clear-list-search");
    wait_for(cx, "both", |cx| shows("pack-1", cx));
}

#[gpui::test]
fn a_tag_finds_the_modpack_that_has_it(cx: &mut TestAppContext) {
    a_tag_on_a_card_finds_the_modpack(&[], cx);
}

#[cfg(feature = "launcher")]
#[gpui::test]
fn a_tag_finds_the_modpack_while_the_launcher_is_shown(cx: &mut TestAppContext) {
    a_tag_on_a_card_finds_the_modpack(&["launcher"], cx);
}

fn a_page_shows_the_note(features: &[&str], cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open(features, dir.path(), cx);
    let cx = &mut cx;
    page.update_in(cx, |page, window, cx| {
        page.open_named("Alpha".into(), window, cx)
    });
    if features.is_empty() {
        click(cx, "write-note");
    } else {
        click(cx, "more-open");
        click(cx, "menu-note");
    }
    write("Kept on 1.21.1 for the server", "", cx);
    click(cx, "confirm");
    wait_for(cx, "the note", |cx| shows("page-note", cx));
    assert!(!shows("write-note", cx));

    // Without anything in it there is none.
    click(cx, "change-note");
    click(cx, "note-text");
    cx.simulate_keystrokes("secondary-a backspace");
    click(cx, "confirm");
    wait_for(cx, "the note to go", |cx| !shows("pack-note", cx));
    assert_eq!(note_of("Alpha", cx), (String::new(), Vec::new()));
}

#[gpui::test]
fn the_page_of_a_modpack_shows_its_note(cx: &mut TestAppContext) {
    a_page_shows_the_note(&[], cx);
}

#[cfg(feature = "launcher")]
#[gpui::test]
fn the_page_shows_the_note_while_the_launcher_is_shown(cx: &mut TestAppContext) {
    a_page_shows_the_note(&["launcher"], cx);
}

#[gpui::test]
fn what_came_while_it_was_written_stays(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(&[], dir.path(), cx);
    let cx = &mut cx;
    click(cx, "more-0");
    click(cx, "menu-note");
    let host = cx.update(|_, cx| Backend::global(cx).host());
    host.change_note("Alpha", None, |note| note.tags.push("from outside".into()))
        .unwrap();
    write("Written here", "here", cx);
    click(cx, "confirm");
    wait_for(cx, "the tag", |cx| shows("tag-here", cx));
    let tags = vec!["from outside".to_string(), "here".to_string()];
    assert_eq!(note_of("Alpha", cx), ("Written here".to_string(), tags));
}

#[gpui::test]
fn what_is_too_long_cant_be_saved(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(&[], dir.path(), cx);
    let cx = &mut cx;
    click(cx, "more-0");
    click(cx, "menu-note");
    write("", "a tag that is much longer than thirty characters", cx);
    assert!(shows("wrong-note", cx));
    press(cx, "confirm");
    assert!(shows("note-text", cx), "it stays open");

    cx.simulate_keystrokes("secondary-a backspace");
    cx.simulate_input("short");
    assert!(!shows("wrong-note", cx));
    click(cx, "confirm");
    wait_for(cx, "the tag", |cx| shows("tag-short", cx));
}

#[gpui::test]
fn the_dialog_says_where_the_note_is(cx: &mut TestAppContext) {
    quadrant_host::test_support::use_memory_keyring();
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(&[], dir.path(), cx);
    let cx = &mut cx;
    let host = cx.update(|_, cx| Backend::global(cx).host());
    let says = |text: &'static str, cx: &mut VisualTestContext| {
        click(cx, "more-0");
        click(cx, "menu-note");
        wait_for(cx, text, |cx| shows(text, cx));
    };
    says("notesStayHere", cx);
    click(cx, "cancel");
    quadrant_host::test_support::sign_in(&host, "notes-place").unwrap();
    says("notesStayUntilSynced", cx);
    click(cx, "cancel");

    let link = r#"{ "last_synced": 1, "modpack_id": "modpack-7" }"#;
    let folder = dir.path().join("mc/modpacks/Alpha");
    std::fs::write(folder.join("quadrantSync.json"), link).unwrap();
    let long = "a".repeat(4101);
    let notes = format!(r#"{{ "pack": {{ "text": "{long}" }} }}"#);
    std::fs::write(folder.join(".quadrantNotes.json"), notes).unwrap();
    cx.update(|_, cx| LocalPacks::changed(cx));
    wait_for(cx, "the note", |cx| note_of("Alpha", cx).0 == long);
    // A merge can make one that long.
    says("notesStayHere", cx);
    assert!(shows("note-too-long-to-sync", cx));
    click(cx, "cancel");
    host.change_note("Alpha", None, |note| note.text.truncate(2000))
        .unwrap();
    cx.update(|_, cx| LocalPacks::changed(cx));
    wait_for(cx, "the shorter note", |cx| {
        note_of("Alpha", cx).0.len() == 2000
    });
    says("notesStaySoFar", cx);
}
