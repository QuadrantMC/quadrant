use std::path::{Path, PathBuf};

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use gpui_component::WindowExt as _;
use quadrant_core::{entries::EntryKey, models::Note};
use quadrant_host::QuadrantHost;
use serde_json::json;

use super::{note::PAUSE, *};
use crate::{
    pages::modpacks::{ModpacksPage, View},
    snackbar,
    test_app::{self, at_rest, click, wait_for},
};

#[cfg(feature = "launcher")]
const SHOWN: [&[&str]; 2] = [&[], &["launcher"]];
#[cfg(not(feature = "launcher"))]
const SHOWN: [&[&str]; 1] = [&[]];

/// The list with the modpacks Alpha, which has a mod, and Beta.
struct Page {
    dir: tempfile::TempDir,
    page: Entity<ModpacksPage>,
    cx: VisualTestContext,
}

impl Page {
    fn open(features: &[&str], cx: &mut TestAppContext) -> Self {
        let dir = tempfile::tempdir().unwrap();
        write_pack(dir.path(), "Alpha", true);
        write_pack(dir.path(), "Beta", false);
        let (page, mut cx) = test_app::open_showing(features, dir.path(), cx, ModpacksPage::new);
        cx.simulate_resize(size(px(1082.), px(1900.)));
        cx.update(|window, cx| {
            window.activate_window();
            LocalPacks::changed(cx);
        });
        let mut this = Self { dir, page, cx };
        this.wait_shown("pack-1");
        this
    }

    /// With the Manage tab of the modpack open.
    fn of(name: &str, features: &[&str], cx: &mut TestAppContext) -> Self {
        let mut this = Self::open(features, cx);
        this.show(name);
        this.click("tabManage");
        this.wait_shown("manage-about");
        this
    }

    fn show(&mut self, name: &str) {
        let name = name.to_string();
        self.page.update_in(&mut self.cx, |page, window, cx| {
            page.open_named(name, window, cx)
        });
        let page = self.page.clone();
        wait_for(&mut self.cx, "the page", |cx| {
            page.read_with(cx, |page, cx| page.title(cx)).is_some()
        });
        at_rest(&mut self.cx);
    }

    #[track_caller]
    fn click(&mut self, part: &'static str) {
        click(&mut self.cx, part);
    }

    #[track_caller]
    fn write(&mut self, field: &'static str, text: &str) {
        self.click(field);
        self.cx.simulate_keystrokes("secondary-a backspace");
        self.cx.simulate_input(text);
        self.cx.run_until_parked();
    }

    fn shows(&mut self, part: &'static str) -> bool {
        self.cx.run_until_parked();
        self.cx.debug_bounds(part).is_some()
    }

    #[track_caller]
    fn wait_shown(&mut self, part: &'static str) {
        wait_for(&mut self.cx, part, |cx| cx.debug_bounds(part).is_some());
    }

    fn has_dialog(&mut self) -> bool {
        self.cx.update(|window, cx| window.has_active_dialog(cx))
    }

    fn host(&mut self) -> QuadrantHost {
        self.cx.update(|_, cx| Backend::global(cx).host())
    }

    /// As another window, the dialog or a sync would.
    fn write_outside(&mut self, name: &str, change: impl FnOnce(&mut Note)) {
        self.host().change_note(name, None, change).unwrap();
        self.cx.update(|_, cx| LocalPacks::changed(cx));
    }

    fn wait_typing_pause(&mut self) {
        self.cx.run_until_parked();
        self.cx.executor().advance_clock(PAUSE);
        self.cx.run_until_parked();
    }

    fn manage(&mut self) -> Entity<Manage> {
        let page = self.page.clone();
        let manage = page.read_with(&self.cx, |page, cx| match &page.view {
            View::Details { view, .. } => view.read(cx).manage(),
            #[cfg(feature = "launcher")]
            View::Entry { view, .. } => view.read(cx).manage(),
            View::List | View::Shared { .. } => None,
        });
        manage.unwrap()
    }

    /// What is typed in the note now.
    fn typed(&mut self) -> String {
        let note = self.manage().read_with(&self.cx, |page, _| page.note());
        note.read_with(&self.cx, |note, cx| note.text(cx).to_string())
    }

    /// Has the modpacks read again after something outside the app changed them.
    fn changed(&mut self) {
        self.cx.update(|_, cx| LocalPacks::changed(cx));
    }

    #[track_caller]
    fn wait_gone(&mut self, part: &'static str) {
        wait_for(&mut self.cx, part, |cx| {
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.debug_bounds(part).is_none()
        });
    }

    fn told(&mut self) -> Option<SharedString> {
        self.cx.update(|_, cx| snackbar::text(cx))
    }

    #[track_caller]
    fn wait_typed(&mut self, text: &str) {
        for _ in 0..400 {
            self.cx.run_until_parked();
            if self.typed() == text {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("{text:?} isn't shown, but {:?}", self.typed());
    }

    #[track_caller]
    fn wait_note(&mut self, name: &str, text: &str, tags: &[&str]) {
        let path = self.notes(name);
        wait_for(&mut self.cx, text, |_| {
            let note = on_disk(&path);
            note.text == text && note.tags == tags
        });
    }

    fn notes(&self, name: &str) -> PathBuf {
        folder(self.dir.path(), name).join(".quadrantNotes.json")
    }
}

fn folder(dir: &Path, name: &str) -> PathBuf {
    dir.join("mc/modpacks").join(name)
}

/// Writes the modpack `name` into its folder, with a mod or without.
fn write_pack(dir: &Path, name: &str, has_mod: bool) {
    let sodium = json!({
        "name": "Sodium", "id": "sodium", "version": "1", "modType": "Mod",
        "source": "ModSource.modRinth", "slug": "sodium", "downloadUrl": "",
    });
    let mods: Vec<_> = has_mod.then_some(sodium).into_iter().collect();
    let pack = folder(dir, name);
    std::fs::create_dir_all(&pack).unwrap();
    let manifest = json!({
        "name": name, "version": "1.21.1", "modLoader": "Fabric",
        "modConfigVersion": "2", "mods": mods,
    });
    std::fs::write(pack.join("modConfigV2.json"), manifest.to_string()).unwrap();
}

fn on_disk(path: &Path) -> Note {
    let Ok(file) = std::fs::read(path) else {
        return Note::default();
    };
    let notes: serde_json::Value = serde_json::from_slice(&file).unwrap();
    serde_json::from_value(notes["pack"].clone()).unwrap_or_default()
}

#[gpui::test]
fn it_is_the_first_tab_but_the_page_opens_on_the_mods(cx: &mut TestAppContext) {
    for features in SHOWN {
        let mut app = Page::open(features, cx);
        app.show("Alpha");
        app.wait_shown("tabManage");
        let left = |app: &mut Page, tab| app.cx.debug_bounds(tab).unwrap().left();
        assert!(left(&mut app, "tabManage") < left(&mut app, "tabMods"));
        assert!(app.shows("mod-Sodium") && !app.shows("manage"));
        app.click("tabManage");
        app.wait_shown("manage-about");
        at_rest(&mut app.cx);
        assert!(!app.shows("mod-Sodium"));
        assert_eq!(app.shows("manage-servers"), !features.is_empty());
        assert_eq!(app.shows("tabWorlds"), !features.is_empty());
        app.click("tabMods");
        app.wait_shown("mod-Sodium");
    }
}

#[gpui::test]
fn every_row_opens_its_dialog(cx: &mut TestAppContext) {
    for features in SHOWN {
        let mut app = Page::of("Alpha", features, cx);
        let mut rows = vec![
            "manage-look",
            "manage-move",
            "manage-edit",
            "manage-history",
            "manage-export",
            "manage-duplicate",
            "manage-compare",
            "manage-delete",
        ];
        if !features.is_empty() {
            rows.extend(["manage-server", "manage-make-server"]);
        }
        for row in rows {
            app.click(row);
            assert!(app.has_dialog(), "{row}");
            app.cx.update(|window, cx| window.close_all_dialogs(cx));
            at_rest(&mut app.cx);
        }
    }
}

#[gpui::test]
fn what_cant_be_done_is_off(cx: &mut TestAppContext) {
    let mut app = Page::of("Beta", &[], cx);
    app.click("manage-move");
    assert!(!app.has_dialog(), "there are no mods to move");

    let manifest = folder(app.dir.path(), "Beta").join("modConfigV2.json");
    std::fs::write(manifest, "{").unwrap();
    app.cx.update(|_, cx| LocalPacks::changed(cx));
    app.wait_shown("pack-unreadable");
    for row in ["manage-look", "manage-edit", "manage-duplicate"] {
        app.click(row);
        assert!(!app.has_dialog(), "{row}");
    }
    app.click("manage-delete");
    assert!(app.has_dialog(), "it can still be deleted");
}

#[gpui::test]
fn a_note_is_kept_after_a_pause(cx: &mut TestAppContext) {
    for features in SHOWN {
        let mut app = Page::of("Alpha", features, cx);
        app.click("note-text");
        app.cx.simulate_input("No shaders");
        assert!(app.shows("note-saving"));
        assert_eq!(on_disk(&app.notes("Alpha")), Note::default());
        app.wait_typing_pause();
        app.wait_shown("note-saved");
        app.wait_note("Alpha", "No shaders", &[]);
        // What was saved is where the next save starts.
        app.cx.simulate_input(", please");
        app.wait_typing_pause();
        app.wait_note("Alpha", "No shaders, please", &[]);
        assert_eq!(app.typed(), "No shaders, please");
    }
}

#[gpui::test]
fn a_note_is_kept_as_the_page_is_left(cx: &mut TestAppContext) {
    for features in SHOWN {
        let mut app = Page::of("Alpha", features, cx);
        app.click("note-text");
        app.cx.simulate_input("One");
        app.click("tabMods");
        app.wait_note("Alpha", "One", &[]);

        app.click("tabManage");
        app.write("note-text", "Two");
        app.click("back");
        app.wait_note("Alpha", "Two", &[]);
        app.wait_shown("pack-1");
    }
}

#[gpui::test]
fn a_note_is_kept_as_the_app_ends(cx: &mut TestAppContext) {
    let mut app = Page::of("Alpha", &[], cx);
    app.click("note-text");
    app.cx.simulate_input("Just in time");
    app.cx.quit();
    let path = app.notes("Alpha");
    for _ in 0..100 {
        if on_disk(&path).text == "Just in time" {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("it is lost");
}

#[gpui::test]
fn a_note_that_is_too_long_stays_typed(cx: &mut TestAppContext) {
    let mut app = Page::of("Alpha", &[], cx);
    app.write_outside("Alpha", |note| note.text = "Before".into());
    app.wait_typed("Before");
    let long = "a".repeat(Note::MAX_TEXT + 1);
    app.write("note-text", &long);
    app.wait_typing_pause();
    assert!(app.shows("note-unsaved"));
    app.click("back");
    app.wait_shown("pack-1");
    assert!(app.cx.update(|_, cx| snackbar::text(cx)).is_some());

    app.show("Alpha");
    app.click("tabManage");
    app.wait_shown("note-unsaved");
    assert_eq!(app.typed(), long);
    app.wait_note("Alpha", "Before", &[]);
    app.click("note-text");
    app.cx.simulate_keystrokes("backspace");
    app.wait_typing_pause();
    app.wait_note("Alpha", &long[1..], &[]);
}

#[gpui::test]
fn what_couldnt_be_saved_is_tried_again(cx: &mut TestAppContext) {
    let mut app = Page::of("Alpha", &[], cx);
    let path = app.notes("Alpha");
    std::fs::create_dir(&path).unwrap();
    app.click("note-text");
    app.cx.simulate_input("Important");
    app.wait_typing_pause();
    app.wait_shown("note-retry");
    assert!(app.shows("note-unsaved"));
    assert_eq!(app.typed(), "Important");

    std::fs::remove_dir(&path).unwrap();
    app.click("note-retry");
    app.wait_note("Alpha", "Important", &[]);
    app.wait_shown("note-saved");
    assert!(!app.shows("note-retry"));
}

#[gpui::test]
fn a_note_from_elsewhere_is_shown(cx: &mut TestAppContext) {
    let mut app = Page::of("Alpha", &[], cx);
    app.write_outside("Alpha", |note| {
        note.text = "From the other computer".into();
        note.tags.push("synced".into());
    });
    app.wait_shown("remove-tag-synced");
    app.wait_typed("From the other computer");
    // The tags that came stay as the text is changed.
    app.write("note-text", "Mine");
    app.wait_typing_pause();
    app.wait_note("Alpha", "Mine", &["synced"]);
}

#[gpui::test]
fn it_says_where_the_note_is(cx: &mut TestAppContext) {
    quadrant_host::test_support::use_memory_keyring();
    let mut app = Page::of("Alpha", &[], cx);
    app.wait_shown("manageNotesHere");
    let host = app.host();
    quadrant_host::test_support::sign_in(&host, "manage-place").unwrap();
    let link = r#"{ "last_synced": 1, "modpack_id": "modpack-7" }"#;
    let synced = folder(app.dir.path(), "Alpha").join("quadrantSync.json");
    std::fs::write(synced, link).unwrap();
    app.cx.update(|_, cx| LocalPacks::changed(cx));
    app.wait_shown("manageNotesSoFar");

    let long = "a".repeat(4101);
    let notes = format!(r#"{{ "pack": {{ "text": "{long}" }} }}"#);
    std::fs::write(app.notes("Alpha"), notes).unwrap();
    app.cx.update(|_, cx| LocalPacks::changed(cx));
    app.wait_shown("note-too-long-to-sync");
    assert!(app.shows("manageNotesHere") && !app.shows("manageNotesSoFar"));
}

#[gpui::test]
fn tags_are_added_and_taken_away(cx: &mut TestAppContext) {
    let mut app = Page::of("Alpha", &[], cx);
    app.write_outside("Beta", |note| note.tags.push("tech".into()));
    app.click("add-tag");
    app.wait_shown("offered-tags");
    app.click("tag-tech");
    app.wait_note("Alpha", "", &["tech"]);
    // The field stays for the next one.
    app.cx.simulate_input("with friends");
    app.cx.simulate_keystrokes("enter");
    app.wait_note("Alpha", "", &["tech", "with friends"]);
    app.cx.simulate_input("half a ta");
    app.cx.simulate_keystrokes("escape");
    app.wait_shown("add-tag");
    assert!(!app.shows("tag-field"));

    app.click("remove-tag-tech");
    app.wait_note("Alpha", "", &["with friends"]);

    app.click("add-tag");
    app.cx
        .simulate_input("a tag that is much longer than thirty characters");
    app.cx.simulate_keystrokes("enter");
    app.wait_shown("wrong-tag");
    app.wait_note("Alpha", "", &["with friends"]);
    app.cx.simulate_keystrokes("secondary-a backspace");
    app.cx.simulate_input("lan");
    // Leaving the field keeps what is typed.
    app.click("note-text");
    app.wait_note("Alpha", "", &["with friends", "lan"]);
    assert!(!app.shows("tag-field"));
}

#[gpui::test]
fn the_group_is_changed_in_place(cx: &mut TestAppContext) {
    let mut app = Page::of("Alpha", &[], cx);
    let group = |app: &mut Page| {
        app.cx.update(|_, cx| {
            let arrangement = Arrangement::global(cx);
            let groups = arrangement.read(cx).groups().clone();
            groups.of(&EntryKey::pack("Alpha")).map(str::to_string)
        })
    };
    app.click("manage-group");
    app.click("group-new");
    app.write("group-name", "Winter");
    app.click("confirm");
    assert_eq!(group(&mut app).as_deref(), Some("Winter"));
    app.click("manage-group");
    app.click("group-none");
    assert_eq!(group(&mut app), None);
}

#[gpui::test]
fn the_last_change_follows_the_modpack(cx: &mut TestAppContext) {
    let mut app = Page::of("Alpha", &[], cx);
    let last = |app: &mut Page| {
        let manage = app.manage();
        manage.read_with(&app.cx, |page, _| page.last.known.clone())
    };
    wait_for(&mut app.cx, "the host", test_app::has_answers);
    assert!(matches!(last(&mut app), Some(None)));
    app.click("tabMods");
    app.click("select");
    app.click("mod-Sodium");
    app.click("selected-delete");
    app.click("confirm");
    app.click("tabManage");
    for _ in 0..400 {
        app.cx.run_until_parked();
        if matches!(last(&mut app), Some(Some(_))) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    panic!("the change isn't shown");
}

#[gpui::test]
fn the_page_stays_as_the_modpack_is_renamed(cx: &mut TestAppContext) {
    for features in SHOWN {
        let mut app = Page::of("Alpha", features, cx);
        app.click("manage-look");
        app.write("entry-name", "Gamma");
        app.click("confirm");
        wait_for(&mut app.cx, "the new name", |cx| {
            cx.update(|_, cx| {
                let packs = LocalPacks::global(cx);
                packs.read(cx).named("Gamma").is_some()
            })
        });
        app.wait_shown("manage-about");
        app.write("note-text", "Of Gamma");
        app.click("tabMods");
        app.wait_note("Gamma", "Of Gamma", &[]);
        assert!(!folder(app.dir.path(), "Alpha").exists());
    }
}

#[gpui::test]
fn the_page_goes_with_a_deleted_modpack(cx: &mut TestAppContext) {
    for features in SHOWN {
        let mut app = Page::of("Alpha", features, cx);
        app.click("note-text");
        app.cx.simulate_input("Going");
        app.click("manage-delete");
        app.click("confirm");
        wait_for(&mut app.cx, "the list", |cx| {
            cx.debug_bounds("manage").is_none() && cx.debug_bounds("pack-0").is_some()
        });
        assert!(!folder(app.dir.path(), "Alpha").exists());
    }
}

#[gpui::test]
fn the_keyboard_goes_on_after_a_removed_tag(cx: &mut TestAppContext) {
    let mut app = Page::of("Alpha", &[], cx);
    app.write_outside("Alpha", |note| note.tags.push("tech".into()));
    app.wait_shown("remove-tag-tech");
    app.click("note-text");
    test_app::press_keys("shift-tab shift-tab enter", &mut app.cx);
    app.wait_note("Alpha", "", &[]);
    test_app::press_keys("enter", &mut app.cx);
    app.wait_shown("tag-field");
}

#[gpui::test]
fn the_page_comes_back_whole_after_an_undo(cx: &mut TestAppContext) {
    for features in SHOWN {
        let mut app = Page::of("Alpha", features, cx);
        app.click("manage-delete");
        app.click("confirm");
        app.wait_gone("manage");
        app.cx
            .update(|window, cx| snackbar::press("undo", window, cx));
        app.wait_shown("pack-1");
        app.show("Alpha");
        app.click("tabManage");
        app.write("note-text", "Back again");
        app.wait_typing_pause();
        app.wait_note("Alpha", "Back again", &[]);
    }
}

#[gpui::test]
fn a_note_isnt_for_another_modpack_of_that_name(cx: &mut TestAppContext) {
    for features in SHOWN {
        let mut app = Page::of("Alpha", features, cx);
        app.write("note-text", &"a".repeat(Note::MAX_TEXT + 1));
        std::fs::remove_dir_all(folder(app.dir.path(), "Alpha")).unwrap();
        app.changed();
        app.wait_gone("manage");
        let told = app.told().unwrap();
        assert!(told.contains("isn't there any more"), "{told}");

        write_pack(app.dir.path(), "Alpha", true);
        app.changed();
        app.wait_shown("pack-1");
        app.show("Alpha");
        app.click("tabManage");
        assert_eq!(app.typed(), "");
        app.write("note-text", "Of the new one");
        app.wait_typing_pause();
        app.wait_note("Alpha", "Of the new one", &[]);
    }
}

#[gpui::test]
fn a_note_that_isnt_kept_follows_a_new_name(cx: &mut TestAppContext) {
    for features in SHOWN {
        let mut app = Page::of("Alpha", features, cx);
        let long = "a".repeat(Note::MAX_TEXT + 1);
        app.write("note-text", &long);
        let op = Op::Update {
            from: "Alpha".into(),
            to: super::form::NewModpack {
                name: "Gamma".into(),
                version: "1.21.1".into(),
                loader: ModLoader::Fabric,
            },
        };
        let ops = app.cx.update(|_, cx| InFlight::<Op>::global(cx));
        ops.update(&mut app.cx, |ops, cx| ops.preview([op.clone()], cx));
        // The folder is read before the op says that it is done.
        std::fs::remove_dir_all(folder(app.dir.path(), "Alpha")).unwrap();
        write_pack(app.dir.path(), "Gamma", true);
        app.changed();
        wait_for(&mut app.cx, "the host", test_app::has_answers);
        ops.update(&mut app.cx, |ops, cx| {
            ops.preview([], cx);
            let result = Ok(crate::pages::modpacks::op::Outcome::Done);
            cx.emit(crate::ops::Ended { op, result });
        });
        app.wait_shown("note-unsaved");
        app.wait_typed(&long);
        app.write("note-text", "Short");
        app.wait_typing_pause();
        app.wait_note("Gamma", "Short", &[]);
    }
}

#[gpui::test]
fn a_typed_tag_is_added_as_the_page_is_left(cx: &mut TestAppContext) {
    for features in SHOWN {
        let mut app = Page::of("Alpha", features, cx);
        app.click("add-tag");
        app.cx.simulate_input("lan");
        app.click("tabMods");
        app.wait_note("Alpha", "", &["lan"]);
        app.wait_shown("tag-lan");

        app.click("tabManage");
        app.click("add-tag");
        app.cx.simulate_input("tech");
        app.click("back");
        app.wait_note("Alpha", "", &["lan", "tech"]);

        app.show("Alpha");
        app.click("tabManage");
        app.click("add-tag");
        app.cx.simulate_input(&"a".repeat(Note::MAX_TAG + 1));
        assert_eq!(app.told(), None);
        app.click("back");
        assert!(app.told().is_some(), "it can't be a tag");
    }
}

#[gpui::test]
fn an_offered_tag_is_reached_with_the_keyboard(cx: &mut TestAppContext) {
    let mut app = Page::of("Alpha", &[], cx);
    app.write_outside("Beta", |note| note.tags.push("tech".into()));
    app.click("add-tag");
    app.cx.simulate_input("te");
    app.wait_shown("tag-tech");
    test_app::press_keys("tab", &mut app.cx);
    at_rest(&mut app.cx);
    assert!(app.shows("tag-field") && app.shows("offered-tags"));
    test_app::press_keys("enter", &mut app.cx);
    app.wait_note("Alpha", "", &["tech"]);
    // The next one can be typed at once.
    app.cx.simulate_input("lan");
    test_app::press_keys("enter", &mut app.cx);
    app.wait_note("Alpha", "", &["tech", "lan"]);
}

#[gpui::test]
fn nothing_can_be_done_while_it_is_installed_or_applied(cx: &mut TestAppContext) {
    let mut app = Page::of("Alpha", &[], cx);
    let modpack = app.cx.update(|_, cx| {
        let packs = LocalPacks::global(cx);
        let pack = packs.read(cx).named("Alpha").unwrap();
        quadrant_core::models::InstalledModpack::from((**pack).clone())
    });
    let install = Op::Install {
        modpack: Box::new(modpack),
        link: None,
    };
    let ops = app.cx.update(|_, cx| InFlight::<Op>::global(cx));
    for op in [install, Op::Apply("Alpha".into())] {
        ops.update(&mut app.cx, |ops, cx| ops.preview([op], cx));
        for row in ["manage-delete", "manage-look"] {
            app.click(row);
            assert!(!app.has_dialog(), "{row}");
        }
    }
    ops.update(&mut app.cx, |ops, cx| ops.preview([], cx));
    app.click("manage-delete");
    assert!(app.has_dialog());
}

#[gpui::test]
fn what_a_sync_wrote_meanwhile_stays(cx: &mut TestAppContext) {
    for features in SHOWN {
        let mut app = Page::of("Alpha", features, cx);
        app.click("note-text");
        app.cx.simulate_input("Mine");
        app.write_outside("Alpha", |note| {
            note.text = "From elsewhere".into();
            note.tags.push("synced".into());
        });
        app.wait_shown("remove-tag-synced");
        assert_eq!(app.typed(), "Mine");
        app.wait_typing_pause();
        app.wait_note("Alpha", "From elsewhere\n\nMine", &["synced"]);
        app.wait_typed("From elsewhere\n\nMine");
        // Saving again and again doesn't double either.
        for (more, all) in [(", too", "Mine, too"), (". Really", "Mine, too. Really")] {
            app.cx.simulate_input(more);
            app.wait_typing_pause();
            app.wait_note("Alpha", &format!("From elsewhere\n\n{all}"), &["synced"]);
            app.wait_shown("note-saved");
        }
    }
}

#[gpui::test]
fn a_note_that_was_emptied_keeps_what_came_meanwhile(cx: &mut TestAppContext) {
    let mut app = Page::of("Alpha", &[], cx);
    app.write("note-text", "Old");
    app.wait_typing_pause();
    app.wait_note("Alpha", "Old", &[]);
    app.wait_shown("note-saved");
    app.cx.simulate_keystrokes("secondary-a backspace");
    app.write_outside("Alpha", |note| note.text = "New".into());
    app.wait_typing_pause();
    app.wait_typed("New");
    app.wait_note("Alpha", "New", &[]);
}
