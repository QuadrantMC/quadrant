//! The dialog as a user has it.

use std::path::Path;

use gpui::{TestAppContext, VisualTestContext, px, size};
use quadrant_core::models::ModLoader;
use serde_json::json;

use super::{op::Outcome, *};
use crate::{
    ops::Op as _,
    pages::mod_install::tests::from_host,
    test_app::{self, click, stand_in, wait_for},
};

struct App {
    dir: tempfile::TempDir,
    cx: VisualTestContext,
}

/// A mod that CurseForge has and whose author bars other apps from it.
struct Barred {
    bytes: &'static str,
    sha1: &'static str,
    /// What CurseForge finds it by.
    fingerprint: u32,
}

const MAP: Barred = Barred {
    bytes: "export-map",
    sha1: "dbcf0b01af3407d9faf67facc57795958dc89bd6",
    fingerprint: 4_127_163_404,
};
/// For the test in which the sites don't answer at first.
const LATER: Barred = Barred {
    bytes: "export-again",
    sha1: "baecb6ee58302c8ca83d90563a5c2ffb5d032783",
    fingerprint: 1_119_963_752,
};

/// The sites' answers about a modpack with `barred`. Nobody has its other mods.
fn sites(barred: &Barred) -> Vec<httpmock::Mock<'static>> {
    use httpmock::Method::POST;

    let project = barred.fingerprint;
    let found = json!({"id": 1, "file": {
        "id": 20, "modId": project, "isAvailable": true, "fileName": "map.jar",
        "hashes": [{"value": barred.sha1, "algo": 1}],
        "fileDate": "2026-01-01T00:00:00Z", "fileLength": 10, "downloadUrl": null
    }});
    let server = stand_in();
    vec![
        server.mock(|when, then| {
            when.method(POST)
                .path("/v2/version_files")
                .body_includes(barred.sha1);
            then.status(200).json_body(json!({}));
        }),
        server.mock(|when, then| {
            when.method(POST)
                .path("/v1/fingerprints/432")
                .body_includes(barred.fingerprint.to_string());
            then.status(200)
                .json_body(json!({"data": {"exactMatches": [found]}}));
        }),
        server.mock(|when, then| {
            when.method(POST)
                .path("/v1/mods")
                .body_includes(project.to_string());
            then.status(200).json_body(json!({"data": [{
                "id": project, "name": "Map", "slug": "map", "classId": 6,
                "isAvailable": true, "status": 4
            }]}));
        }),
    ]
}

impl App {
    /// The modpack "Alpha", with a mod that is off among its three.
    fn new(barred: &Barred, cx: &mut TestAppContext) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (_, cx) = test_app::open_showing(&["launcher"], dir.path(), cx, |_, _| gpui::Empty);
        let mut app = Self { dir, cx };
        app.cx.simulate_resize(size(px(1082.), px(900.)));
        app.cx.update(|window, _| window.activate_window());
        from_host(&mut app.cx, |host| async move {
            // Nothing is asked for its loader.
            host.create_modpack("Alpha".into(), "1.21.1".into(), ModLoader::Unknown)
                .await
        });
        let pack = app.dir.path().join("mc/modpacks/Alpha");
        for (file, bytes) in [
            ("on.jar", "export-on"),
            ("off.jar.disabled", "export-off"),
            ("map.jar", barred.bytes),
        ] {
            std::fs::write(pack.join(file), bytes).unwrap();
        }
        app
    }

    /// The dialog over "Alpha".
    fn open(barred: &Barred, cx: &mut TestAppContext) -> Self {
        let mut app = Self::new(barred, cx);
        app.ask(|cx| Target::of_modpack("Alpha", cx));
        app
    }

    fn ask(&mut self, target: impl FnOnce(&mut gpui::App) -> Target) {
        self.cx.update(|window, cx| {
            let target = target(cx);
            open(target, window, cx);
        });
        self.cx.run_until_parked();
    }

    #[track_caller]
    fn click(&mut self, part: &'static str) {
        click(&mut self.cx, part);
    }

    fn shows(&mut self, part: &'static str) -> bool {
        test_app::at_rest(&mut self.cx);
        self.cx.debug_bounds(part).is_some()
    }

    #[cfg(feature = "launcher")]
    fn told(&mut self) -> Option<SharedString> {
        self.cx.update(|_, cx| snackbar::text(cx))
    }

    fn choose_place(&mut self) -> PathBuf {
        let to = self.dir.path().join("out");
        wait_for(&mut self.cx, "the question where to", |cx| {
            cx.did_prompt_for_new_path()
        });
        let chosen = to.clone();
        self.cx.simulate_new_path_selection(|_| Some(chosen));
        self.cx.run_until_parked();
        to
    }

    /// Exports to a new file and returns what is in it.
    #[track_caller]
    fn export(&mut self) -> Vec<String> {
        self.click("confirm");
        let to = self.choose_place();
        assert!(!self.dialog_open());
        wait_for(&mut self.cx, "the export", |cx| {
            let is_running = cx.update(|_, cx| is_exporting(cx));
            to.exists() && !is_running
        });
        names(&to)
    }

    fn dialog_open(&mut self) -> bool {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.has_active_dialog(cx))
    }

    #[track_caller]
    fn wait_shown(&mut self, part: &'static str) {
        wait_for(&mut self.cx, part, |cx| cx.debug_bounds(part).is_some());
    }
}

fn names(archive: &Path) -> Vec<String> {
    let archive = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
    let names = archive.file_names().map(|name| name.unwrap().to_string());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

fn forget(sites: Vec<httpmock::Mock>) {
    for mut mock in sites {
        mock.delete();
    }
}

#[gpui::test]
#[cfg_attr(not(feature = "curseforge"), ignore = "needs CurseForge")]
fn what_is_off_or_barred_goes_in_when_asked(cx: &mut TestAppContext) {
    let sites = sites(&MAP);
    let mut app = App::open(&MAP, cx);
    app.wait_shown("export-off");
    let index = "modrinth.index.json";
    assert_eq!(app.export(), [index, "overrides/mods/on.jar"]);

    app.ask(|cx| Target::of_modpack("Alpha", cx));
    app.wait_shown("export-off");
    app.click("export-off");
    app.click("put-in");
    let all = [
        index,
        "overrides/mods/map.jar",
        "overrides/mods/off.jar.disabled",
        "overrides/mods/on.jar",
    ];
    assert_eq!(app.export(), all);
    forget(sites);
}

#[gpui::test]
#[cfg_attr(not(feature = "curseforge"), ignore = "needs CurseForge")]
fn a_site_that_does_not_answer_is_asked_again(cx: &mut TestAppContext) {
    let mut app = App::open(&LATER, cx);
    app.wait_shown("export-again");
    let sites = sites(&LATER);
    app.click("export-again");
    app.wait_shown("export-blocked");
    assert!(!app.shows("export-again"));
    forget(sites);
}

#[gpui::test]
fn quadrants_own_archive_leaves_out_what_is_off(cx: &mut TestAppContext) {
    let mut app = App::open(&MAP, cx);
    app.click("format-Quadrant");
    assert_eq!(app.export(), ["map.jar", "modConfigV2.json", "on.jar"]);
}

#[cfg(feature = "launcher")]
#[gpui::test]
fn the_server_goes_along_unless_its_switch_is_off(cx: &mut TestAppContext) {
    let mut app = App::new(&MAP, cx);
    from_host(&mut app.cx, |host| async move {
        let server = PackServer::new("Friends", "play.example.net")?;
        host.set_modpack_server("Alpha", Some(server)).await
    });
    app.cx.update(|_, cx| LocalPacks::changed(cx));
    wait_for(&mut app.cx, "the server", |cx| {
        cx.update(|_, cx| {
            let packs = LocalPacks::global(cx);
            let pack = packs.read(cx).named("Alpha");
            pack.is_some_and(|pack| pack.server.is_some())
        })
    });
    for is_on in [true, false] {
        app.ask(|cx| Target::of_modpack("Alpha", cx));
        app.click("format-Quadrant");
        app.wait_shown("export-server");
        if !is_on {
            app.click("export-server");
        }
        app.export();
        let exported = std::fs::File::open(app.dir.path().join("out")).unwrap();
        let mut exported = zip::ZipArchive::new(exported).unwrap();
        let manifest = exported.by_name("modConfigV2.json").unwrap();
        let manifest: serde_json::Value = serde_json::from_reader(manifest).unwrap();
        let address = manifest["server"]["address"].as_str();
        assert_eq!(address, is_on.then_some("play.example.net"));
        std::fs::remove_file(app.dir.path().join("out")).unwrap();
    }
}

#[gpui::test]
fn a_place_that_is_not_chosen_leaves_the_dialog(cx: &mut TestAppContext) {
    let mut app = App::open(&MAP, cx);
    app.click("format-Quadrant");
    app.click("confirm");
    app.cx.simulate_new_path_selection(|_| None);
    assert!(app.dialog_open());
}

#[gpui::test]
fn the_dialog_cancels_the_export_that_runs(cx: &mut TestAppContext) {
    let mut app = App::new(&MAP, cx);
    let what = What::Whole {
        modpack: "Alpha".into(),
        extras: Default::default(),
    };
    let export = Export::new(what, app.dir.path().join("out"));
    let running = export.clone();
    app.cx.update(|_, cx| {
        InFlight::<Export>::global(cx).update(cx, |ops, cx| ops.preview([running], cx));
    });
    app.ask(|cx| Target::of_modpack("Alpha", cx));
    app.click("format-Quadrant");
    app.click("confirm");
    assert!(!app.cx.did_prompt_for_new_path(), "one at a time");
    app.click("cancel-export");

    let host = app.cx.update(|_, cx| Backend::global(cx).host());
    let ended = futures::executor::block_on(export.perform(host));
    assert_eq!(ended.unwrap(), Outcome::Cancelled);
    assert!(!app.dir.path().join("out").exists());
}

/// The dialog in the smallest window, its form scrolled to the end.
#[cfg(target_os = "linux")]
#[test]
#[cfg_attr(not(feature = "curseforge"), ignore = "needs CurseForge")]
fn everything_can_be_reached_in_the_smallest_window() {
    let sites = sites(&MAP);
    test_app::at_every_size(|locale, _| {
        let mut cx = test_app::with_real_text();
        let mut app = App::open(&MAP, &mut cx);
        app.cx.simulate_resize(size(px(800.), px(500.)));
        app.wait_shown("export-blocked");
        let mut bounds = |part| {
            test_app::at_rest(&mut app.cx);
            app.cx.debug_bounds(part).expect(part)
        };
        let (form, confirm) = (bounds("export-form"), bounds("confirm"));
        assert!(
            form.bottom() <= confirm.top() && confirm.bottom() <= px(500.),
            "{locale:?}: {confirm:?} under {form:?}"
        );
        for part in ["format-Modrinth", "format-Quadrant", "export-blocked"] {
            let part = bounds(part);
            assert!(
                form.left() <= part.left() && part.right() <= form.right(),
                "{locale:?}: {part:?} leaves {form:?}"
            );
        }
    });
    forget(sites);
}

#[cfg(feature = "launcher")]
mod prism {
    use quadrant_core::{
        launcher::{instance::NewInstance, options::InstanceOptions},
        models::JavaChoice,
    };

    use super::*;
    use crate::instances::{Instances, Op};

    /// The dialog over an instance without a modpack that has a world, its
    /// backup, a mod and a screenshot.
    fn open_survival(cx: &mut TestAppContext) -> App {
        let mut app = App::new(&MAP, cx);
        let host = app.cx.update(|_, cx| Backend::global(cx).host());
        host.set_config_value("prismLauncher", false.into())
            .unwrap();
        let survival = NewInstance {
            name: "Survival".into(),
            minecraft_version: "1.21.1".into(),
            loader: None,
            options: InstanceOptions {
                max_memory: Some(4096),
                java: Some(JavaChoice::Path {
                    path: "/x/java".into(),
                }),
                game_args: Some("--demo".into()),
                ..Default::default()
            },
        };
        host.launcher().create(survival).unwrap();
        let game = host.launcher().game_folder("Survival").unwrap();
        for path in [
            "saves/Home/level.dat",
            "mods/mod.jar",
            "screenshots/1.png",
            "backups/automatic/2026-12-31_10-00-00_Home.zip",
        ] {
            let path = game.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, vec![0; 1024]).unwrap();
        }
        app.ask(|cx| Target::of_instance("Survival", cx));
        app.wait_shown("export-Settings");
        app
    }

    #[gpui::test]
    fn the_ticked_parts_are_exported(cx: &mut TestAppContext) {
        let mut app = open_survival(cx);
        assert!(!app.shows("format-Quadrant"), "it has no modpack");
        assert!(app.shows("export-Commands") && app.shows("export-WorldBackups"));
        app.click("export-Mods");
        let expected = [
            ".minecraft/saves/Home/level.dat",
            "instance.cfg",
            "mmc-pack.json",
        ];
        assert_eq!(app.export(), expected);
    }

    #[gpui::test]
    fn enter_confirms_as_in_every_dialog(cx: &mut TestAppContext) {
        let mut app = open_survival(cx);
        app.cx.simulate_keystrokes("enter");
        app.cx.run_until_parked();
        assert!(app.cx.did_prompt_for_new_path());
    }

    #[gpui::test]
    fn the_file_is_called_after_the_instance(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open_showing(&["launcher"], dir.path(), cx, |_, _| gpui::Empty);
        let target = Target::Instance {
            id: "survival".into(),
            name: "Survival".into(),
        };
        let form = cx.update(|window, cx| open(target, window, cx));
        let name = form.read_with(&cx, |form, cx| form.file_name(cx));
        assert_eq!(name, "Survival.zip");
    }

    #[gpui::test]
    fn an_export_that_cannot_start_any_more_says_so(cx: &mut TestAppContext) {
        let mut app = open_survival(cx);
        app.click("confirm");
        let play = Op::Play {
            id: "Survival".into(),
            how: Default::default(),
        };
        app.cx.update(|_, cx| {
            InFlight::<Op>::global(cx).update(cx, |ops, cx| ops.preview([play], cx));
        });
        app.choose_place();
        assert_eq!(app.told(), Some(t("errorBusy")));
        assert!(app.dialog_open(), "nothing that was chosen is lost");
    }

    #[gpui::test]
    fn an_instance_with_a_modpack_has_every_format(cx: &mut TestAppContext) {
        let mut app = App::new(&MAP, cx);
        let host = app.cx.update(|_, cx| Backend::global(cx).host());
        host.set_config_value("prismLauncher", false.into())
            .unwrap();
        let made = host.launcher().new_for_modpack("Alpha").unwrap();
        host.launcher()
            .bind_modpack("Alpha", Some(made.id()))
            .unwrap();
        app.cx.update(|_, cx| Instances::changed(cx));
        wait_for(&mut app.cx, "the instance", |cx| {
            cx.update(|_, cx| Target::of_modpack("Alpha", cx).instance().is_some())
        });
        app.ask(|cx| Target::of_modpack("Alpha", cx));
        assert!(app.shows("format-Modrinth") && app.shows("format-Prism Launcher"));
    }
}
