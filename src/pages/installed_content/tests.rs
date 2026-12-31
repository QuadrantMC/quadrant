//! The page as a user has it, over two games: the Minecraft folder and an
//! instance of Prism Launcher.

use std::path::{Path, PathBuf};

use gpui::{Focusable as _, Modifiers, TestAppContext, VisualTestContext, px, size};
use gpui_component::WindowExt as _;
use httpmock::Method::{GET, POST};
use quadrant_core::models::{ModType, PrereleaseChoice};
use serde_json::json;
use sha1::{Digest as _, Sha1};

use super::*;
use crate::{
    pages::{content_words, mod_install::tests::from_host, target::Target},
    test_app::{self, click, comes_in, stand_in, wait_for, write_instance},
};

const GAME: &str = r#"{"uid":"net.minecraft","version":"1.21.1"}"#;

struct Test {
    dir: tempfile::TempDir,
    page: Entity<InstalledContentPage>,
    cx: VisualTestContext,
}

impl Test {
    /// Opens the page over these files of the Minecraft folder and of the
    /// instance "survival", whose contents are their own names.
    fn open(here: &[&str], there: &[&str], cx: &mut TestAppContext) -> Self {
        let dir = tempfile::tempdir().unwrap();
        write_instance(&dir.path().join("prism"), "survival", GAME);
        for (game, files) in [(here_in(dir.path()), here), (there_in(dir.path()), there)] {
            for file in files {
                let path = game.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, file).unwrap();
            }
        }
        let prism = dir.path().join("prism");
        let config = json!({ "prismLauncherFolder": prism, "curseforge": false });
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        std::fs::write(dir.path().join("data/config.json"), config.to_string()).unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, InstalledContentPage::new);
        cx.simulate_resize(size(px(1082.), px(1400.)));
        wait_for(&mut cx, "the games", |cx| {
            page.read_with(cx, |page, _| matches!(page.locations, Loadable::Ready(_)))
        });
        Self { dir, page, cx }
    }

    fn here(&self) -> PathBuf {
        here_in(self.dir.path())
    }

    fn there(&self) -> PathBuf {
        there_in(self.dir.path())
    }

    fn click(&mut self, part: &'static str) {
        click(&mut self.cx, part);
    }

    fn shows(&mut self, part: &'static str) -> bool {
        self.cx.run_until_parked();
        self.cx.debug_bounds(part).is_some()
    }

    fn wait(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        for _ in 0..400 {
            self.cx.run_until_parked();
            if done(self) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!(
            "timed out waiting for {what}; the snackbar says {:?}",
            self.said()
        );
    }

    fn asks(&mut self) -> bool {
        self.cx.update(|window, cx| window.has_active_dialog(cx))
    }

    fn said(&mut self) -> Option<gpui::SharedString> {
        self.cx.update(|_, cx| snackbar::text(cx))
    }

    /// Types `text` in place of what was searched for.
    fn search(&mut self, text: &'static str) {
        self.cx.update(|window, cx| {
            self.page
                .update(cx, |page, cx| page.focus_search(window, cx));
        });
        self.cx.simulate_keystrokes("secondary-a backspace");
        self.cx.simulate_input(text);
        self.cx.run_until_parked();
    }

    /// What is known of a resource pack in the Minecraft folder.
    fn known(&self, file_name: &str) -> Option<LooseFile> {
        let packs = SectionFiles::of("minecraft", ModType::ResourcePack, &[]).section;
        self.page.read_with(&self.cx, |page, _| {
            page.known.of(&packs, file_name).cloned()
        })
    }
}

fn here_in(dir: &Path) -> PathBuf {
    dir.join("mc")
}

fn there_in(dir: &Path) -> PathBuf {
    dir.join("prism/instances/survival/minecraft")
}

#[gpui::test]
fn the_games_come_in_and_so_does_what_is_unfolded(cx: &mut TestAppContext) {
    let mut test = Test::open(&["resourcepacks/Here.zip"], &["shaderpacks/There.zip"], cx);
    let near = |from: f32| assert!((from + 8.).abs() < 1., "{from}");
    test.cx.run_until_parked();
    near(comes_in("file-Here.zip", &mut test.cx));
    test.click("game-prism:survival");
    assert!(!test.shows("file-There.zip"));
    let place = |test: &mut Test| test.cx.debug_bounds("file-Here.zip").unwrap();
    let first = place(&mut test);
    let heading = test.cx.debug_bounds("game-prism:survival").unwrap();
    test.cx
        .simulate_click(heading.center(), Modifiers::default());
    near(comes_in("file-There.zip", &mut test.cx));
    assert_eq!(place(&mut test), first);
}

#[gpui::test]
fn the_kinds_and_the_search_decide_what_is_listed(cx: &mut TestAppContext) {
    let here = ["resourcepacks/Faithful.zip", "shaderpacks/Bliss.zip"];
    let mut test = Test::open(&here, &["shaderpacks/BSL.zip"], cx);
    test.click("contentShaders");
    assert!(!test.shows("file-Faithful.zip"));
    assert!(test.shows("file-Bliss.zip") && test.shows("file-BSL.zip"));
    test.click("packsAll");
    // What is found in a folded game shows.
    test.click("game-prism:survival");
    assert!(!test.shows("file-BSL.zip"));
    test.search("bs");
    assert!(test.shows("file-BSL.zip") && !test.shows("file-Bliss.zip"));
    assert!(!test.shows("game-minecraft"), "it has nothing of that name");
    test.search("nothing like it");
    assert!(test.shows("no-match"));
    test.cx.update(|window, cx| {
        test.page.update(cx, |page, cx| {
            page.focus_search(window, cx);
            let search = page.search.read(cx).focus_handle(cx);
            assert!(search.is_focused(window));
        });
    });
}

#[gpui::test]
fn a_pack_that_is_dropped_shows_at_once(cx: &mut TestAppContext) {
    let mut test = Test::open(&["resourcepacks/Here.zip"], &[], cx);
    let file = test.dir.path().join("Faithful.zip");
    let files = [("pack.mcmeta", "{}"), ("assets/a/b.json", "{}")];
    test_app::write_zip(&file, &files);
    let pack = test.here().join("modpacks/Alpha");
    std::fs::create_dir_all(&pack).unwrap();
    let manifest = r#"{"name":"Alpha","version":"1.21.1","modLoader":"Fabric","mods":[]}"#;
    std::fs::write(pack.join("modConfigV2.json"), manifest).unwrap();
    from_host(&mut test.cx, |host| async move {
        host.frontend_apply_modpack("Alpha".into())
    });
    test.cx.update(|window, cx| {
        let target = Target::Modpack {
            name: "Alpha".into(),
            instance: None,
        };
        add_files::add(vec![file], Some(target), window, cx);
    });
    test.wait("the question", |test| test.shows("confirm"));
    test.click("confirm");
    test.wait("the pack", |test| test.shows("file-Faithful.zip"));
}

#[gpui::test]
fn packs_of_a_game_go_although_those_of_another_stay(cx: &mut TestAppContext) {
    let mut test = Test::open(&["resourcepacks/Here.zip"], &[], cx);
    let packs = |location: &str, name| SectionFiles::of(location, ModType::ResourcePack, &[name]);
    let op = Op::Delete(vec![
        packs("prism:gone", "There.zip"),
        packs("minecraft", "Here.zip"),
    ]);
    test.cx.update(|_, cx| InFlight::start(op, cx));
    test.wait("what is said", |test| test.said().is_some());
    let said = test.said().unwrap();
    assert!(
        said.starts_with("Deleted Here.zip. Couldn't delete There.zip."),
        "{said}"
    );
    assert!(!test.here().join("resourcepacks/Here.zip").exists());
}

/// What went can be taken back, although not all of them did.
#[cfg(unix)]
#[gpui::test]
fn packs_that_went_come_back_although_another_stayed(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    let files = ["resourcepacks/Goes.zip", "resourcepacks/Stays/pack.mcmeta"];
    let mut test = Test::open(&files, &[], cx);
    let packs = test.here().join("resourcepacks");
    let allow = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(packs.join("Stays"), mode).unwrap();
    };
    allow(0o555);
    let both = SectionFiles::of("minecraft", ModType::ResourcePack, &["Goes.zip", "Stays"]);
    test.cx
        .update(|_, cx| InFlight::start(Op::Delete(vec![both]), cx));
    test.wait("what is said", |test| test.said().is_some());
    allow(0o755);
    let said = test.said().unwrap();
    assert!(
        said.starts_with("Deleted Goes.zip. Couldn't delete Stays."),
        "{said}"
    );
    assert!(!packs.join("Goes.zip").exists());
    test.cx
        .update(|window, cx| snackbar::press("undo", window, cx));
    test.wait("the pack", |_| packs.join("Goes.zip").exists());
}

#[gpui::test]
fn without_packs_the_page_says_how_to_get_some(cx: &mut TestAppContext) {
    let mut test = Test::open(&[], &[], cx);
    assert!(test.shows("no-packs"));
    test.click("select");
    assert!(
        test.page
            .read_with(&test.cx, |page, _| page.selection.is_none())
    );
}

#[gpui::test]
fn chosen_packs_are_deleted_and_can_be_put_back(cx: &mut TestAppContext) {
    let here = ["resourcepacks/A.zip", "shaderpacks/B.zip"];
    let mut test = Test::open(&here, &["resourcepacks/C.zip"], cx);
    test.click("select");
    // Nothing is ticked, so there is nothing to delete.
    test.click("delete-chosen");
    assert!(!test.asks());
    for file in ["file-A.zip", "file-B.zip", "file-C.zip", "file-C.zip"] {
        test.click(file);
    }
    let chosen = |test: &Test| {
        test.page.read_with(&test.cx, |page, _| {
            page.selection.as_ref().map(|it| it.count())
        })
    };
    assert_eq!(chosen(&test), Some(2));
    test.click("delete-chosen");
    assert!(test.here().join("resourcepacks/A.zip").exists(), "it asks");
    test.click("confirm");
    test.wait("the files to go", |test| {
        !test.shows("file-A.zip") && !test.shows("file-B.zip")
    });
    assert!(!test.here().join("resourcepacks/A.zip").exists());
    assert_eq!(chosen(&test), None, "there is nothing left to choose");
    assert_eq!(test.said().as_deref(), Some("Deleted 2 packs"));

    test.cx.update(recently_deleted::open);
    test.click("restore-A.zip");
    test.wait("it to be back", |test| {
        test.here().join("resourcepacks/A.zip").exists()
    });
    test.wait("it to be listed", |test| {
        test.shows("file-A.zip") && !test.shows("restore-A.zip")
    });
    test.click("for-good-B.zip");
    // On top of the list, whose own button has that name too.
    test.click("confirm");
    test.wait("nothing to be left", |test| test.shows("nothing-deleted"));
    assert!(!test.here().join("shaderpacks/B.zip").exists());
    test.click("confirm");
    assert!(!test.asks());

    let back = |test: &mut Test| test.page.update(&mut test.cx, |page, cx| page.back(cx));
    test.click("select");
    assert!(back(&mut test), "back leaves choosing first");
    assert!(!back(&mut test));
}

#[gpui::test]
fn what_a_modpack_brought_is_updated_and_deleted_there(cx: &mut TestAppContext) {
    let here = ["resourcepacks/Both.zip", "resourcepacks/Mine.zip"];
    let mut test = Test::open(&here, &[], cx);
    let modpack = test.here().join("modpacks/Alpha");
    std::fs::create_dir_all(modpack.join("resourcepacks")).unwrap();
    let manifest = json!({
        "name": "Alpha",
        "version": "1.21.1",
        "modLoader": "Fabric",
        "modConfigVersion": "2",
        "mods": [],
    });
    std::fs::write(modpack.join("modConfigV2.json"), manifest.to_string()).unwrap();
    for name in ["Both.zip", "Look.zip"] {
        std::fs::write(modpack.join("resourcepacks").join(name), "the modpack's").unwrap();
    }
    from_host(&mut test.cx, |host| async move {
        host.frontend_apply_modpack("Alpha".into())
    });
    test.cx
        .update(|_, cx| content_words::tell_absent("Alpha", "minecraft".into(), cx));
    test.wait("the note", |test| {
        let own = "Minecraft folder: your own Both.zip is used there, not the modpack's.";
        test.said().as_deref() == Some(own)
    });
    test.page
        .update(&mut test.cx, |page, cx| page.revalidate(cx));
    test.wait("the modpack's to be listed", |test| {
        test.shows("file-Look.zip") && test.shows("of-modpack")
    });

    test.click("menu-Look.zip");
    assert!(test.shows("turn-off") && !test.shows("delete"));
    test.cx.simulate_keystrokes("escape");
    test.click("select");
    test.click("file-Look.zip");
    test.click("delete-chosen");
    assert!(!test.asks(), "the modpack keeps it");
    test.click("file-Mine.zip");
    test.click("delete-chosen");
    test.click("confirm");
    test.wait("the other to go", |test| !test.shows("file-Mine.zip"));
    let packs = test.here().join("resourcepacks");
    assert!(packs.join("Look.zip").exists() && packs.join("Both.zip").exists());
}

#[gpui::test]
fn a_pack_is_copied_to_the_games_that_miss_it(cx: &mut TestAppContext) {
    let here = ["resourcepacks/A.zip", "resourcepacks/B.zip"];
    let mut test = Test::open(&here, &["resourcepacks/B.zip"], cx);
    test.click("copy-A.zip");
    // The only game there is to copy to is ticked already.
    test.click("confirm");
    test.wait("the copy", |test| {
        test.there().join("resourcepacks/A.zip").is_file()
    });
    assert!(!test.asks());
    test.wait("both to be listed", |test| {
        test.page
            .read_with(&test.cx, |page, _| page.rows.len() == 6)
    });
    test.click("packs-menu");
    test.cx.simulate_keystrokes("escape");
    test.click("select");
    test.click("file-A.zip");
    test.click("copy-chosen");
    test.click("confirm");
    assert!(test.asks(), "the other game has it");
}

#[gpui::test]
fn a_pack_is_turned_off_from_its_menu(cx: &mut TestAppContext) {
    let mut test = Test::open(&["resourcepacks/A.zip"], &[], cx);
    let packs = test.here().join("resourcepacks");
    test.click("menu-A.zip");
    test.click("turn-off");
    test.wait("it to be off", |_| packs.join("A.zip.disabled").exists());
    test.wait("the row to say so", |test| {
        let is_on = |file: &quadrant_core::content::ContentFile| file.is_on;
        test.page.read_with(&test.cx, |page, _| {
            !page.listed()[0].sections[0].files.iter().any(is_on)
        })
    });
    test.click("menu-A.zip");
    test.click("turn-on");
    test.wait("it to be on", |_| packs.join("A.zip").exists());
}

#[gpui::test]
fn files_are_added_to_the_games_that_are_picked(cx: &mut TestAppContext) {
    let mut test = Test::open(&[], &[], cx);
    let new = test.dir.path().join("New.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&new).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("pack.mcmeta", options).unwrap();
    zip.start_file("assets/minecraft/a.png", options).unwrap();
    zip.finish().unwrap();
    let text = test.dir.path().join("notes.txt");
    std::fs::write(&text, "not a pack").unwrap();
    let add = |test: &mut Test, paths: Vec<PathBuf>| {
        test.cx.update(|window, cx| {
            let games = test.page.read(cx).listed().to_vec();
            places::add(paths, &games, window, cx);
        });
    };
    add(&mut test, vec![new, text]);
    test.click("confirm");
    assert!(test.asks(), "no game is picked");
    for game in ["place-minecraft", "place-prism:survival"] {
        test.click(game);
    }
    test.click("confirm");
    let added = |game: PathBuf| game.join("resourcepacks/New.zip").is_file();
    test.wait("the pack", |test| added(test.here()) && added(test.there()));
    test.wait("what is said of the other", |test| {
        test.said().is_some_and(|text| text.contains("notes.txt"))
    });

    let nowhere = vec![test.dir.path().join("New.zip")];
    test.cx
        .update(|window, cx| places::add(nowhere, &[], window, cx));
    assert!(!test.asks(), "there is no game to pick");
    assert_eq!(test.said(), Some(crate::i18n::t("errorNoGameYet")));
}

/// Has the stand-in know `project` with a file "1" that contains `old`, a newer
/// one and a beta after that.
fn has_versions(project: &str, old: &str) {
    let server = stand_in();
    let release = |id: &str, day: u32, kind: &str, contents: &str| {
        let path = format!("/files/{project}/Pack-{id}.zip");
        server.mock(|when, then| {
            when.method(GET).path(&path);
            then.status(200).body(contents);
        });
        let hash = hex(&Sha1::digest(contents));
        json!({
            "id": format!("{project}-{id}"), "project_id": project, "name": format!("Pack {id}"),
            "version_number": id, "version_type": kind, "changelog": format!("New in {id}"),
            "game_versions": ["1.21.1"], "loaders": ["minecraft"],
            "date_published": format!("2026-01-{day:02}T00:00:00Z"),
            "files": [{
                "hashes": { "sha1": hash, "sha512": quadrant_core::fs::sha512_hex(contents.as_bytes()) },
                "url": server.url(&path), "filename": format!("Pack-{id}.zip"),
                "primary": true, "size": contents.len()
            }]
        })
    };
    let versions = vec![
        release("3", 9, "beta", "three"),
        release("2", 5, "release", "two"),
        release("1", 1, "release", old),
    ];
    for version in &versions {
        let sha1 = version["files"][0]["hashes"]["sha1"].as_str().unwrap();
        let id = version["id"].as_str().unwrap();
        server.mock(|when, then| {
            when.method(POST)
                .path("/v2/version_files")
                .body_includes(sha1);
            then.status(200).json_body(json!({ sha1: version }));
        });
        server.mock(|when, then| {
            when.method(GET).path(format!("/v2/version/{id}"));
            then.status(200).json_body(version.clone());
        });
    }
    let about = json!({
        "id": project, "status": "approved", "project_type": "resourcepack",
        "slug": "pack", "title": "Fancy pack", "icon_url": null
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/v2/projects")
            .query_param_includes("ids", project);
        then.status(200).json_body(json!([about]));
    });
    server.mock(|when, then| {
        when.method(GET).path(format!("/v2/project/{project}"));
        then.status(200).json_body(about.clone());
    });
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/v2/project/{project}/version"));
        then.status(200).json_body(json!(versions));
    });
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[gpui::test]
fn a_pack_is_checked_updated_and_changed_to_another_version(cx: &mut TestAppContext) {
    let old = "resourcepacks/checked.zip";
    has_versions("PackChecked", old);
    let mut test = Test::open(&[old, "resourcepacks/own.zip"], &[], cx);
    assert!(
        test.known("checked.zip").is_none(),
        "nobody asks by themselves"
    );
    test.click("check");
    test.wait("the update", |test| test.shows("update-checked.zip"));
    let known = test.known("checked.zip").unwrap();
    assert_eq!(known.version.as_deref(), Some("1"));
    assert_eq!(known.update.unwrap().version, "2");
    assert!(test.known("own.zip").unwrap().project.is_none());
    // By now it has a name.
    test.search("fancy");
    assert!(test.shows("file-checked.zip") && !test.shows("file-own.zip"));
    test.search("");

    test.click("menu-checked.zip");
    test.click("whats-new");
    test.wait("the changelog", |test| test.shows("changelog"));
    test.click("confirm");

    test.click("update-checked.zip");
    test.wait("the new file", |test| test.shows("file-Pack-2.zip"));
    let packs = test.here().join("resourcepacks");
    assert!(!packs.join("checked.zip").exists());
    test.wait("what is known of it", |test| {
        let known = test.known("Pack-2.zip");
        known.is_some_and(|known| known.version.as_deref() == Some("2"))
    });
    assert!(!test.shows("update-Pack-2.zip"));
    assert_eq!(test.said().as_deref(), Some("Updated Fancy pack"));

    test.click("menu-Pack-2.zip");
    test.click("prereleases");
    test.wait("the beta", |test| test.shows("update-Pack-2.zip"));
    test.click("menu-Pack-2.zip");
    test.click("lock");
    test.wait("no update", |test| !test.shows("update-Pack-2.zip"));
    let rules = test.known("Pack-2.zip").unwrap().rules;
    assert!(rules.locked && rules.prereleases == PrereleaseChoice::Always);

    test.click("menu-Pack-2.zip");
    test.click("change-version");
    test.click("version-PackChecked-1");
    test.click("confirm");
    test.wait("the old one", |test| test.shows("file-Pack-1.zip"));
    assert_eq!(
        std::fs::read_to_string(packs.join("Pack-1.zip")).unwrap(),
        old
    );
    assert!(!packs.join("Pack-2.zip").exists());
}

#[gpui::test]
fn a_press_that_closes_a_menu_ticks_nothing(cx: &mut TestAppContext) {
    let mut test = Test::open(&["resourcepacks/A.zip"], &[], cx);
    test.click("select");
    test.click("chosen-menu");
    test.click("file-A.zip");
    let count = |test: &Test| {
        test.page
            .read_with(&test.cx, |page, _| page.selection.as_ref().unwrap().count())
    };
    assert_eq!(count(&test), 0);
    test.click("file-A.zip");
    assert_eq!(count(&test), 1);
    test.click("done");
    assert!(test.shows("check"));
}

/// The buttons stand in one line without covering each other or the names, in
/// every language and in the smallest window.
#[cfg(target_os = "linux")]
#[test]
fn everything_fits() {
    use super::model::tests::known_as;
    use quadrant_core::{loose::LooseUpdate, providers::ReleaseType};
    use test_app::at_rest;

    const LONG: &str = "name-A pack with a name that is much longer than its row has room for, whatever the window is.zip";
    let long = LONG.replace("name-", "resourcepacks/");
    test_app::at_every_size(|locale, width| {
        let mut cx = test_app::with_real_text();
        let here = [&long[..], "resourcepacks/B.zip"];
        let mut test = Test::open(&here, &["shaderpacks/C.zip"], &mut cx);
        test.cx.simulate_resize(size(width, px(568.)));
        at_rest(&mut test.cx);
        let in_line = |test: &mut Test, parts: &[&'static str]| {
            let mut left = px(0.);
            let mut middle = None;
            for part in parts {
                let bounds = test.cx.debug_bounds(part).expect(part);
                let what = format!("{part} at {width} in {locale:?}: {bounds:?}");
                assert!(bounds.left() >= left && bounds.right() <= width, "{what}");
                let expected = *middle.get_or_insert(bounds.center().y);
                assert!((bounds.center().y - expected).abs() < px(3.), "{what}");
                left = bounds.right();
            }
        };
        let names_fit = |test: &mut Test, button| {
            let end = test.cx.debug_bounds(button).unwrap().left();
            for name in ["name-B.zip", LONG] {
                let name = test.cx.debug_bounds(name).unwrap();
                assert!(name.right() < end, "{name:?} at {width} in {locale:?}");
            }
        };
        in_line(&mut test, &["check", "select", "add", "packs-menu"]);
        in_line(&mut test, &["copy-B.zip", "menu-B.zip"]);
        names_fit(&mut test, "copy-B.zip");
        let packs = SectionFiles::of("minecraft", ModType::ResourcePack, &[]).section;
        let update = LooseUpdate {
            file_id: "2".into(),
            name: "2".into(),
            version: "2".into(),
            file_name: "B2.zip".into(),
            release_type: ReleaseType::Beta,
            published: Default::default(),
            size: 1,
            distributable: true,
        };
        let known = LooseFile {
            update: Some(update),
            ..known_as("B.zip", "B")
        };
        test.page.update(&mut test.cx, |page, cx| {
            page.known.learn(&packs, vec![known], false);
            page.relist(cx);
        });
        at_rest(&mut test.cx);
        in_line(&mut test, &["update-all", "select", "add", "packs-menu"]);
        in_line(&mut test, &["update-B.zip", "menu-B.zip"]);
        names_fit(&mut test, "update-B.zip");
        test.click("select");
        test.click("file-B.zip");
        at_rest(&mut test.cx);
        let buttons = [
            "update-chosen",
            "copy-chosen",
            "delete-chosen",
            "chosen-menu",
            "done",
        ];
        in_line(&mut test, &[&["chosen-count"], &buttons[..]].concat());
        let count = test.cx.debug_bounds("chosen-count").unwrap().right();
        let room = test.cx.debug_bounds("update-chosen").unwrap().left() - count;
        // For two more digits.
        assert!(room > px(24.), "{room} at {width} in {locale:?}");
        test.cx.quit();
    });
}
