//! Files dropped on the app as a user has it.

use std::path::Path;

use gpui::{FileDropEvent, InputEvent as _, TestAppContext, VisualTestContext, point, px, size};
use gpui_component::WindowExt as _;
use quadrant_core::models::ModLoader;
use serde_json::json;
use sha1::{Digest as _, Sha1};

use super::*;
use crate::{
    app::QuadrantApp,
    local_packs::LocalPacks,
    pages::mod_install::tests::from_host,
    route::Route,
    test_app::{self, click, stand_in, wait_for, write_zip},
};

struct App {
    dir: tempfile::TempDir,
    app: Entity<QuadrantApp>,
    cx: VisualTestContext,
}

impl App {
    /// With the empty modpack "Alpha" for Fabric 1.21.1, in use and open.
    fn open(features: &[&str], cx: &mut TestAppContext) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (app, cx) = test_app::open_showing(features, dir.path(), cx, |window, cx| {
            QuadrantApp::new(Route::CurrentModpack, window, cx)
        });
        let mut app = Self { dir, app, cx };
        app.cx.simulate_resize(size(px(1082.), px(800.)));
        from_host(&mut app.cx, |host| async move {
            host.create_modpack("Alpha".into(), "1.21.1".into(), ModLoader::Fabric)
                .await?;
            host.frontend_apply_modpack("Alpha".into())
        });
        app.cx.update(|window, cx| {
            window.activate_window();
            LocalPacks::changed(cx);
        });
        wait_for(&mut app.cx, "the modpack", |cx| {
            cx.update(|_, cx| Target::applied(cx).is_some())
        });
        app
    }

    fn file(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let path = self.dir.path().join(name);
        write_zip(&path, files);
        path
    }

    /// A mod for the loader that reads `about`.
    fn jar(&self, name: &str, about: &str) -> PathBuf {
        let title = name.trim_end_matches(".jar");
        let text = json!({ "id": title.to_lowercase(), "name": title, "version": "1" });
        self.file(name, &[(about, &text.to_string())])
    }

    fn event(&mut self, event: FileDropEvent) {
        self.cx.update(|window, cx| {
            window.dispatch_event(event.to_platform_input(), cx);
        });
        self.cx.run_until_parked();
    }

    fn drag(&mut self, paths: &[PathBuf]) {
        let position = point(px(400.), px(400.));
        let paths = ExternalPaths(paths.iter().cloned().collect());
        self.event(FileDropEvent::Entered { position, paths });
    }

    fn drop(&mut self, paths: &[PathBuf]) {
        self.drag(paths);
        let position = point(px(400.), px(400.));
        self.event(FileDropEvent::Submit { position });
    }

    fn told(&mut self) -> Option<String> {
        self.cx
            .update(|_, cx| snackbar::text(cx).map(|text| text.to_string()))
    }

    #[track_caller]
    fn wait_told(&mut self, text: &str) {
        for _ in 0..400 {
            self.cx.run_until_parked();
            if self.told().as_deref() == Some(text) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("told {:?} instead of {text:?}", self.told());
    }

    fn dialog_open(&mut self) -> bool {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.has_active_dialog(cx))
    }

    fn shows(&mut self, part: &'static str) -> bool {
        test_app::at_rest(&mut self.cx);
        self.cx.debug_bounds(part).is_some()
    }

    #[track_caller]
    fn wait_shown(&mut self, part: &'static str) {
        wait_for(&mut self.cx, part, |cx| cx.debug_bounds(part).is_some());
    }

    /// The files of the modpack.
    fn mods(&self, pack: &str) -> Vec<String> {
        let folder = self.dir.path().join("mc/modpacks").join(pack);
        names(&folder)
            .into_iter()
            .filter(|name| name.ends_with(".jar"))
            .collect()
    }

    fn title(&mut self) -> Option<SharedString> {
        self.app.update_in(&mut self.cx, |app, window, cx| {
            app.page(Route::Modpacks, window, cx).title(cx)
        })
    }
}

fn names(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

/// A `level.dat` that says nothing.
#[cfg(feature = "launcher")]
const LEVEL: &str = "\u{a}\0\0\u{a}\0\u{4}Data\0\0";
const FABRIC: &str = "fabric.mod.json";

#[gpui::test]
fn the_window_says_where_a_drop_goes_until_the_files_leave(cx: &mut TestAppContext) {
    let mut app = App::open(&[], cx);
    let jar = app.jar("Own.jar", FABRIC);
    app.drag(std::slice::from_ref(&jar));
    let title = |app: &mut App| {
        app.cx
            .update(|_, cx| view(cx).read(cx).veil.title.to_string())
    };
    assert!(app.shows("add-files"));
    assert_eq!(title(&mut app), "Drop to add to Alpha");
    app.event(FileDropEvent::Exited);
    assert!(!app.shows("add-files"));

    let pack = app.file("some.MRPACK", &[("modrinth.index.json", "{}")]);
    app.drag(&[pack]);
    assert_eq!(title(&mut app), "Drop to import the modpack");
    app.event(FileDropEvent::Exited);

    app.app.update_in(&mut app.cx, |app, window, cx| {
        app.navigate(Route::Settings, window, cx)
    });
    app.cx.run_until_parked();
    app.drag(&[jar]);
    assert_eq!(title(&mut app), "Drop to add");
}

#[gpui::test]
fn a_dialog_that_is_open_keeps_files_out(cx: &mut TestAppContext) {
    let mut app = App::open(&[], cx);
    let jar = app.jar("Own.jar", FABRIC);
    app.cx.update(|window, cx| {
        let ask = crate::dialog::Ask::new("Sure?", "Yes");
        ask.open(crate::dialog::text("Really."), |_, _| {}, window, cx);
    });
    app.drop(&[jar]);
    assert!(!app.shows("add-files"));
    assert!(app.mods("Alpha").is_empty());
}

#[gpui::test]
fn one_mod_that_a_website_has_is_added_without_a_question(cx: &mut TestAppContext) {
    let mut app = App::open(&[], cx);
    let jar = app.jar("Known.jar", FABRIC);
    let bytes = std::fs::read(&jar).unwrap();
    let hex = |hash: &[u8]| {
        hash.iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let sha1 = hex(&Sha1::digest(&bytes));
    let server = stand_in();
    let version = json!({
        "id": "v1", "project_id": "KNOWN", "name": "1", "version_number": "1",
        "version_type": "release", "date_published": "2026-01-01T00:00:00Z", "downloads": 0,
        "loaders": ["fabric"], "game_versions": ["1.21.1"], "dependencies": [],
        "files": [{
            "hashes": {"sha1": sha1, "sha512": "00"}, "primary": true, "size": bytes.len(),
            "url": "https://cdn.modrinth.com/data/KNOWN/versions/v1/known.jar", "filename": "known.jar",
        }],
    });
    let mut asked = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path("/v2/version_files")
            .body_includes(&sha1);
        then.status(200).json_body(json!({ sha1.clone(): version }));
    });
    let project = json!({
        "id": "KNOWN", "slug": "known", "title": "Known", "project_type": "mod",
        "description": "", "status": "approved", "downloads": 1,
        "updated": "2026-01-01T00:00:00Z",
    });
    let mut projects = server.mock(|when, then| {
        when.path("/v2/projects")
            .query_param_includes("ids", "KNOWN");
        then.status(200).json_body(json!([project]));
    });
    app.drop(&[jar]);
    app.wait_told("Known added to Alpha");
    assert!(!app.dialog_open());
    assert_eq!(app.mods("Alpha"), ["known.jar"]);
    asked.delete();
    projects.delete();
}

#[gpui::test]
fn of_several_files_those_that_stay_ticked_are_added(cx: &mut TestAppContext) {
    let mut app = App::open(&[], cx);
    let files = [
        app.file("notes.zip", &[("readme.txt", "hi")]),
        app.jar("One.jar", FABRIC),
        app.jar("Two.jar", FABRIC),
        app.jar("Old.jar", "META-INF/mods.toml"),
    ];
    app.drop(&files);
    app.wait_shown("file-0");
    assert!(app.dialog_open());
    // The one that is nothing comes last and can't be ticked, and the one for
    // another loader isn't until the user does.
    click(&mut app.cx, "file-3");
    click(&mut app.cx, "file-1");
    click(&mut app.cx, "confirm");
    app.wait_told("One added to Alpha");
    assert_eq!(app.mods("Alpha"), ["One.jar"]);
    wait_for(&mut app.cx, "the dialog to close", |cx| {
        !cx.update(|window, cx| window.has_active_dialog(cx))
    });
}

#[gpui::test]
fn a_file_that_is_nothing_is_only_said(cx: &mut TestAppContext) {
    let mut app = App::open(&[], cx);
    let file = app.file("notes.zip", &[("readme.txt", "hi")]);
    app.drop(&[file]);
    app.wait_told("Not a mod, a pack or a world");
    assert!(!app.dialog_open());
    assert!(!app.shows("add-files"));
}

#[gpui::test]
fn escape_ends_the_looking(cx: &mut TestAppContext) {
    let mut app = App::open(&[], cx);
    let jars = [app.jar("One.jar", FABRIC), app.jar("Two.jar", FABRIC)];
    app.cx
        .update(|window, cx| add(jars.to_vec(), None, window, cx));
    app.cx.simulate_keystrokes("escape");
    app.cx.run_until_parked();
    assert!(!app.shows("add-files"));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!app.dialog_open());
}

#[gpui::test]
fn picked_files_ask_where_they_go_on_a_page_without_a_modpack(cx: &mut TestAppContext) {
    let mut app = App::open(&[], cx);
    app.app.update_in(&mut app.cx, |app, window, cx| {
        app.navigate(Route::Settings, window, cx)
    });
    app.cx.run_until_parked();
    let jar = app.jar("One.jar", FABRIC);
    app.cx.simulate_keystrokes("ctrl-o");
    app.cx.run_until_parked();
    app.cx
        .simulate_path_prompt_response(|_| Some(vec![jar.clone()]));
    app.wait_shown("files-to");
    click(&mut app.cx, "confirm");
    app.wait_told("One added to Alpha");
}

fn write_mrpack(app: &App) -> PathBuf {
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1.3", "name": "Big pack",
        "files": [], "dependencies": { "minecraft": "1.20.1", "fabric-loader": "0.16.10" },
    });
    let files = [
        ("modrinth.index.json", index.to_string()),
        ("overrides/mods/own.jar", "own".to_string()),
    ];
    let files = files.each_ref().map(|(name, text)| (*name, text.as_str()));
    app.file("big.mrpack", &files)
}

#[gpui::test]
fn a_modpack_becomes_one_of_its_own_and_is_opened(cx: &mut TestAppContext) {
    let mut app = App::open(&[], cx);
    let pack = write_mrpack(&app);
    app.drop(&[pack]);
    app.wait_shown("import-file");
    app.cx.simulate_keystrokes("enter");
    app.wait_told("Modpack Big pack imported");
    assert_eq!(app.mods("Big pack"), ["own.jar"]);
    wait_for(&mut app.cx, "its page", |_| true);
    for _ in 0..100 {
        app.cx.run_until_parked();
        if app.title().as_deref() == Some("Big pack") {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    panic!("the page shows {:?}", app.title());
}

#[gpui::test]
fn the_server_of_a_modpack_file_is_shown_before_it_is_imported(cx: &mut TestAppContext) {
    let manifest = json!({
        "modConfigVersion": "2", "quadrantVersion": "", "name": "Theirs",
        "version": "1.21.1", "modLoader": "Fabric", "mods": [],
        "server": { "name": "Friends", "address": "play.example.net" },
    });
    for is_shown in [cfg!(feature = "launcher"), false] {
        let features: &[&str] = if is_shown { &["launcher"] } else { &[] };
        let mut app = App::open(features, cx);
        let pack = app.file("theirs.zip", &[("modConfigV2.json", &manifest.to_string())]);
        app.drop(&[pack]);
        app.wait_shown("import-file");
        assert_eq!(app.shows("received-server"), is_shown);
    }
}

#[gpui::test]
fn several_modpacks_are_only_ticked_if_websites_have_their_files(cx: &mut TestAppContext) {
    let mut app = App::open(&[], cx);
    let own = write_mrpack(&app);
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "All listed",
        "files": [], "dependencies": { "minecraft": "1.20.1" },
    });
    let listed = app.file(
        "listed.mrpack",
        &[("modrinth.index.json", &index.to_string())],
    );
    app.drop(&[own, listed]);
    app.wait_shown("file-1");
    // What it brings for a game has none to go into.
    assert!(app.shows("without-game"));
    click(&mut app.cx, "confirm");
    app.wait_told("Modpack All listed imported");
    let packs = app.dir.path().join("mc/modpacks");
    assert!(packs.join("All listed").is_dir() && !packs.join("Big pack").exists());
}

#[gpui::test]
fn a_modpack_that_fails_leaves_the_dialog_to_try_again(cx: &mut TestAppContext) {
    let mut app = App::open(&[], cx);
    let pack = write_mrpack(&app);
    app.drop(std::slice::from_ref(&pack));
    app.wait_shown("import-file");
    std::fs::remove_file(pack).unwrap();
    click(&mut app.cx, "confirm");
    wait_for(&mut app.cx, "the failure", |cx| {
        cx.update(|_, cx| snackbar::text(cx).is_some())
    });
    assert!(app.dialog_open());
}

#[cfg(target_os = "linux")]
#[test]
fn everything_stays_in_the_smallest_window() {
    test_app::at_every_size(|locale, _| {
        let mut cx = test_app::with_real_text();
        let mut app = App::open(&[], &mut cx);
        app.cx.simulate_resize(size(px(800.), px(500.)));
        let mut files = vec![app.jar("Made for another loader.jar", "quilt.mod.json")];
        files.extend((0..12).map(|ix| {
            let assets = [("pack.mcmeta", "{}"), ("assets/a.png", "")];
            app.file(&format!("Pack {ix} {}.zip", "very ".repeat(20)), &assets)
        }));
        app.cx.update(|window, cx| add(files, None, window, cx));
        app.wait_shown("file-0");
        let mut bounds = |part| {
            test_app::at_rest(&mut app.cx);
            app.cx.debug_bounds(part).expect(part)
        };
        let (files, confirm) = (bounds("files"), bounds("confirm"));
        assert!(
            files.size.height > px(80.)
                && files.bottom() <= confirm.top()
                && confirm.bottom() <= px(500.),
            "{locale:?}: {confirm:?} under {files:?}"
        );
        let row = bounds("file-0");
        assert!(
            files.left() <= row.left() && row.right() <= files.right(),
            "{locale:?}: {row:?} leaves {files:?}"
        );
    });
}

#[gpui::test]
fn only_the_rows_in_view_are_drawn_of_many(cx: &mut TestAppContext) {
    let mut app = App::open(&[], cx);
    let jars: Vec<_> = (0..500)
        .map(|index| app.jar(&format!("Mod {index}.jar"), FABRIC))
        .collect();
    app.drop(&jars);
    app.wait_shown("file-0");
    assert!(app.shows("file-3"));
    assert!(!app.shows("file-499"));
    let files = app.cx.debug_bounds("files").unwrap();
    let confirm = app.cx.debug_bounds("confirm").unwrap();
    assert!(files.bottom() < confirm.top() && confirm.bottom() < px(800.));
}

#[cfg(feature = "launcher")]
mod launcher {
    use super::*;
    use crate::{backend::Backend, instances::Instances};
    use quadrant_core::launcher::{instance::NewInstance, options::InstanceOptions};

    /// The app with an instance that plays Alpha and has these worlds.
    fn open(worlds: &[&str], cx: &mut TestAppContext) -> (App, PathBuf) {
        let mut app = App::open(&["launcher"], cx);
        let host = app.cx.update(|_, cx| Backend::global(cx).host());
        let new = NewInstance {
            name: "Alpha".into(),
            minecraft_version: "1.21.1".into(),
            loader: None,
            options: InstanceOptions::default(),
        };
        let id = host.launcher().create(new).unwrap().id().to_string();
        let game = host.launcher().game_folder(&id).unwrap();
        for world in worlds {
            let world = game.join("saves").join(world);
            std::fs::create_dir_all(&world).unwrap();
            std::fs::write(world.join("level.dat"), "").unwrap();
        }
        from_host(&mut app.cx, move |host| async move {
            host.launcher().bind_modpack("Alpha", Some(&id))
        });
        app.cx.update(|_, cx| Instances::changed(cx));
        wait_for(&mut app.cx, "the instance", |cx| {
            cx.update(|_, cx| Target::applied(cx).is_some_and(|it| it.instance().is_some()))
        });
        (app, game)
    }

    #[gpui::test]
    fn worlds_and_data_packs_go_into_the_game_of_the_modpack(cx: &mut TestAppContext) {
        let (mut app, game) = open(&["Home"], cx);
        let files = [
            app.file("castle.zip", &[("Castle/level.dat", LEVEL)]),
            app.file(
                "loot.zip",
                &[("pack.mcmeta", "{}"), ("data/a/b.json", "{}")],
            ),
        ];
        app.drop(&files);
        app.wait_shown("files-world");
        click(&mut app.cx, "confirm");
        app.wait_told("2 files added to Alpha");
        assert_eq!(names(&game.join("saves")), ["Castle", "Home"]);
        assert_eq!(names(&game.join("saves/Home/datapacks")), ["loot.zip"]);
    }

    #[gpui::test]
    fn a_data_pack_needs_a_world(cx: &mut TestAppContext) {
        let (mut app, _) = open(&[], cx);
        let files = [("pack.mcmeta", "{}"), ("data/a/b.json", "{}")];
        let file = app.file("loot.zip", &files);
        app.drop(&[file]);
        app.wait_told("There is no world yet that it could go into");
    }

    #[gpui::test]
    fn an_export_from_prism_launcher_becomes_an_instance(cx: &mut TestAppContext) {
        let (mut app, _) = open(&[], cx);
        let pack =
            r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"}]}"#;
        let files = [
            ("instance.cfg", "name=Old one\n"),
            ("mmc-pack.json", pack),
            (".minecraft/options.txt", ""),
        ];
        let file = app.file("old.zip", &files);
        app.drop(&[file]);
        app.wait_shown("import-file");
        click(&mut app.cx, "confirm");
        app.wait_told("1 game imported");
    }

    #[gpui::test]
    fn without_the_launcher_a_world_is_not_added(cx: &mut TestAppContext) {
        let mut app = App::open(&[], cx);
        let world = app.file("castle.zip", &[("Castle/level.dat", "")]);
        app.drop(&[world]);
        app.wait_told("Quadrant can't add this kind of file");
    }
}
