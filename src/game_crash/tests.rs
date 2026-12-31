//! What a note says and what its buttons do, over crashes that are only files.

use gpui::{IntoElement, ParentElement as _, Render, TestAppContext, VisualTestContext, Window};
use gpui_component::WindowExt as _;
use quadrant_core::{
    events::{PlayingAs, RunningGame},
    launcher::instance::NewInstance,
    models::JavaChoice,
};
use quadrant_host::QuadrantHost;
use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::{
    events,
    instances::Instances,
    test_app::{self, click, leave_game, wait_for},
};

const LOG: &str = "[12:00:00] [main/INFO]: Loading Minecraft";
const NAMES_IRIS: &str = "\
---- Minecraft Crash Report ----
Description: Rendering overlay

java.lang.IllegalStateException: a shader failed
\tat net.minecraft.A.b(A.java:1)

-- System Details --
Details:
\tSuspected Mods: Iris Shaders (iris), Version: 1.8";

/// Only the note, as an entry of a list has it.
struct Page {
    note: Entity<CrashNote>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::div().child(self.note.clone())
    }
}

struct App {
    dir: TempDir,
    id: String,
    cx: VisualTestContext,
}

impl App {
    /// The note of a game with the modpack Alpha that left these.
    fn crashed(log: &str, report: Option<&str>, cx: &mut TestAppContext) -> Self {
        Self::open(cx, |dir, host| {
            write_pack(&dir.join("mc/modpacks/Alpha"));
            let made = host.launcher().new_for_modpack("Alpha").unwrap();
            leave_game(host, made.id(), log, report);
            made.id().to_string()
        })
    }

    fn open(
        cx: &mut TestAppContext,
        make: impl FnOnce(&std::path::Path, &QuadrantHost) -> String,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut id = String::new();
        let (_, mut cx) = test_app::open_showing(&["launcher"], dir.path(), cx, |_, cx| {
            id = make(dir.path(), &Backend::global(cx).host());
            Page {
                note: CrashNote::new(CrashId::last(&id), Place::List, cx),
            }
        });
        cx.update(|_, cx| Instances::changed(cx));
        let mut app = Self { dir, id, cx };
        app.wait("the reason", |app| {
            let id = CrashId::last(&app.id);
            app.cx.update(|_, cx| {
                let is_found = Crashes::global(cx).read(cx).found(&id).is_some();
                is_found && Instances::global(cx).read(cx).get(&id.instance).is_some()
            })
        });
        app
    }

    #[track_caller]
    fn wait(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        for _ in 0..400 {
            self.cx.run_until_parked();
            if done(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("timed out waiting for {what}");
    }

    fn found(&mut self) -> Arc<Found> {
        let id = CrashId::last(&self.id);
        self.cx.update(|_, cx| {
            let crashes = Crashes::global(cx);
            crashes.read(cx).found(&id).unwrap().clone()
        })
    }

    fn headline(&mut self) -> String {
        let found = self.found();
        let headline = self.cx.update(|_, _| words::headline(&found.explanation));
        headline.expect("a reason").to_string()
    }

    fn labels(&mut self) -> Vec<String> {
        let found = self.found();
        self.cx.update(|_, cx| {
            let offers = {
                let crashes = Crashes::global(cx).read(cx);
                crashes.progress.offers(&found.fixes)
            };
            offers.iter().map(|fix| fix.label().to_string()).collect()
        })
    }

    fn options(&mut self) -> quadrant_core::launcher::options::InstanceOptions {
        let host = self.cx.update(|_, cx| Backend::global(cx).host());
        host.launcher().get(&self.id).unwrap().instance.options
    }

    /// Whether the jar is there for the game.
    fn is_on(&self, jar: &str) -> bool {
        let mods = self.dir.path().join("mc/modpacks/Alpha");
        mods.join(jar).is_file()
    }
}

/// Alpha with two mods, of which one needs the other.
fn write_pack(folder: &std::path::Path) {
    std::fs::create_dir_all(folder).unwrap();
    let mut mods = Vec::new();
    for (id, name, needs) in [
        ("iris", "Iris Shaders", "minecraft"),
        ("looks", "Better Looks", "iris"),
    ] {
        let file = std::fs::File::create(folder.join(format!("{id}.jar"))).unwrap();
        let mut jar = zip::ZipWriter::new(file);
        jar.start_file::<_, ()>("fabric.mod.json", Default::default())
            .unwrap();
        let about = json!({
            "schemaVersion": 1, "id": id, "version": "1.8", "name": name,
            "depends": {needs: "*"},
        });
        std::io::Write::write_all(&mut jar, about.to_string().as_bytes()).unwrap();
        jar.finish().unwrap();
        mods.push(json!({
            "name": name, "id": format!("fixture-{id}"), "downloadCount": 0, "version": "1.8",
            "modType": "Mod", "source": "ModSource.modRinth", "slug": id, "thumbnailUrls": [],
            "description": "", "license": "", "modIconUrl": "",
            "downloadUrl": format!("https://cdn.modrinth.com/data/fixture/{id}.jar"),
        }));
    }
    let manifest = json!({
        "modConfigVersion": "2", "quadrantVersion": "", "name": "Alpha",
        "version": "1.21.1", "modLoader": "Fabric", "mods": mods,
    });
    std::fs::write(folder.join("modConfigV2.json"), manifest.to_string()).unwrap();
}

#[gpui::test]
fn a_named_mod_is_turned_off_with_what_needs_it_and_on_again(cx: &mut TestAppContext) {
    let mut app = App::crashed(LOG, Some(NAMES_IRIS), cx);
    assert_eq!(app.headline(), "The crash report names Iris Shaders");
    assert_eq!(
        app.labels(),
        [
            "Change the version of Iris Shaders",
            "Turn off Iris Shaders"
        ]
    );
    assert!(app.cx.debug_bounds("open-the-log").is_some());

    // The first button opens the log, and the second changes the version.
    test_app::press_keys("tab tab tab enter", &mut app.cx);
    app.wait("the question", |app| {
        app.cx.debug_bounds("turned-off-too").is_some()
    });
    assert!(app.is_on("iris.jar"), "nothing happens before the answer");
    click(&mut app.cx, "confirm");
    app.wait("both to be off", |app| {
        !app.is_on("iris.jar") && !app.is_on("looks.jar")
    });
    wait_for(&mut app.cx, "the message", |cx| {
        let told = cx.update(|_, cx| snackbar::text(cx));
        told.is_some_and(|told| told == "Iris Shaders is off now")
    });

    // Now it can be deleted too, and the same button takes it back, with the
    // other one.
    let offered = app.labels();
    assert_eq!(offered, ["Turn off Iris Shaders", "Delete Iris Shaders"]);
    click(&mut app.cx, "fix-0");
    app.wait("both to be on", |app| {
        app.is_on("iris.jar") && app.is_on("looks.jar")
    });
    assert!(!app.cx.update(|window, cx| window.has_active_dialog(cx)));
}

#[gpui::test]
fn a_mod_that_is_off_is_deleted_after_a_question(cx: &mut TestAppContext) {
    let mut app = App::crashed(LOG, Some(NAMES_IRIS), cx);
    click(&mut app.cx, "fix-1");
    app.wait("the question", |app| {
        app.cx.debug_bounds("turned-off-too").is_some()
    });
    click(&mut app.cx, "confirm");
    app.wait("it to be off", |app| {
        app.labels().len() == 2 && !app.is_on("iris.jar")
    });
    let asks = |app: &mut App| app.cx.update(|window, cx| window.has_active_dialog(cx));
    assert!(!asks(&mut app));
    click(&mut app.cx, "fix-1");
    app.wait("the question", asks);
    let manifest = |app: &App| {
        let pack = app.dir.path().join("mc/modpacks/Alpha/modConfigV2.json");
        std::fs::read_to_string(pack).unwrap()
    };
    assert!(manifest(&app).contains("fixture-iris"));
    click(&mut app.cx, "confirm");
    app.wait("it to be gone", |app| app.labels().is_empty());
    let left = manifest(&app);
    assert!(!left.contains("fixture-iris") && left.contains("fixture-looks"));
}

#[gpui::test]
fn mods_for_another_game_than_the_instance_has_arent_changed(cx: &mut TestAppContext) {
    let mut app = App::open(cx, |dir, host| {
        write_pack(&dir.join("mc/modpacks/Alpha"));
        let made = host.launcher().new_for_modpack("Alpha").unwrap();
        // The user kept the instance's own game when it got the modpack.
        let manifest = dir.join("mc/modpacks/Alpha/modConfigV2.json");
        let old = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(manifest, old.replace("\"1.21.1\"", "\"1.20.1\"")).unwrap();
        leave_game(host, made.id(), LOG, Some(NAMES_IRIS));
        made.id().to_string()
    });
    assert_eq!(
        app.labels(),
        ["Use the modpack's version", "Turn off Iris Shaders"]
    );
    click(&mut app.cx, "fix-0");
    app.wait("the question", |app| {
        app.cx.debug_bounds("keep-game").is_some()
    });
    click(&mut app.cx, "confirm");
    app.wait("the change", |app| {
        let host = app.cx.update(|_, cx| Backend::global(cx).host());
        let info = host.launcher().get(&app.id).unwrap();
        info.instance.minecraft_version == "1.20.1"
    });
}

#[gpui::test]
fn the_right_java_is_chosen(cx: &mut TestAppContext) {
    let log = "java.lang.UnsupportedClassVersionError: a/B has been compiled by a more recent \
        version of the Java Runtime (class file version 65.0), this version of the Java Runtime \
        only recognizes class file versions up to 61.0";
    let mut app = App::crashed(log, None, cx);
    assert_eq!(
        app.headline(),
        "The game needs Java 21 and ran with Java 17"
    );
    click(&mut app.cx, "fix-0");
    app.wait("the change", |app| {
        let java = app.options().java;
        matches!(java, Some(JavaChoice::Managed { major: 21, .. }))
    });
}

#[gpui::test]
fn a_game_without_enough_memory_gets_more(cx: &mut TestAppContext) {
    let mut app = App::crashed("java.lang.OutOfMemoryError: Java heap space", None, cx);
    assert_eq!(app.headline(), "The game ran out of memory");
    let Some(Fix::Memory(most)) = app.found().fixes.first().cloned() else {
        // This computer has no more to give.
        return;
    };
    click(&mut app.cx, "fix-0");
    app.wait("the change", |app| app.options().max_memory == Some(most));
}

#[gpui::test]
fn mods_of_no_modpack_are_taken_out_by_hand(cx: &mut TestAppContext) {
    let mut app = App::open(cx, |_, host| {
        let made = host.launcher().create(NewInstance {
            name: "Loose".into(),
            minecraft_version: "1.21.1".into(),
            loader: None,
            options: Default::default(),
        });
        let made = made.unwrap();
        let game = leave_game(host, made.id(), LOG, Some(NAMES_IRIS));
        let pack = game.join("mods");
        write_pack(&pack);
        made.id().to_string()
    });
    assert_eq!(app.labels(), ["Open the mods folder"]);
}

#[gpui::test]
fn a_crash_is_told_with_its_reason(cx: &mut TestAppContext) {
    let mut app = App::crashed(LOG, Some(NAMES_IRIS), cx);
    let id = app.id.clone();
    app.cx.update(|_, cx| tell(id, "Alpha".to_string(), cx));
    wait_for(&mut app.cx, "the message", |cx| {
        let told = cx.update(|_, cx| snackbar::text(cx));
        told.is_some_and(|told| told.contains("Alpha") && told.contains("Iris Shaders"))
    });
}

#[gpui::test]
fn the_next_crash_is_read_anew(cx: &mut TestAppContext) {
    let mut app = App::crashed(LOG, Some(NAMES_IRIS), cx);
    let started = RunningGame {
        started: chrono::Utc::now(),
        player: PlayingAs::Demo,
        minecraft_version: "1.21.1".into(),
        loader: None,
        java: 21,
    };
    let event = HostEvent::Instance(InstanceEvent {
        instance: app.id.clone(),
        change: InstanceChange::Started(started),
    });
    events::report(event, &mut app.cx);
    let host = app.cx.update(|_, cx| Backend::global(cx).host());
    let log = "java.lang.OutOfMemoryError: Java heap space";
    let game = leave_game(&host, &app.id, log, None);
    std::fs::remove_file(game.join("crash-reports/crash-1.txt")).unwrap();
    let id = CrashId::last(&app.id);
    app.cx.update(|_, cx| {
        Crashes::global(cx).update(cx, |crashes, cx| drop(crashes.look(&id, cx)));
    });
    app.wait("the new reason", |app| {
        app.cx
            .update(|_, cx| Crashes::global(cx).read(cx).found(&id).is_some())
    });
    assert_eq!(app.headline(), "The game ran out of memory");
}

#[gpui::test]
fn to_play_again_needs_a_quadrant_id_once_everybody_has_the_launcher(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let who = "crash-note";
    let (_, mut cx, _of_all) = test_app::open_to_everybody(who, dir.path(), cx, |_, cx| {
        let host = Backend::global(cx).host();
        test_app::make_survival(&host);
        leave_game(&host, "Survival", LOG, Some(NAMES_IRIS));
        Page {
            note: {
                let place = Place::Log { open_report: None };
                CrashNote::new(CrashId::last("Survival"), place, cx)
            },
        }
    });
    cx.update(|_, cx| Instances::changed(cx));
    wait_for(&mut cx, "the button", |cx| {
        cx.debug_bounds("start-again").is_some()
    });
    assert!(cx.debug_bounds("play-again").is_none());
    let _account = test_app::sign_in("crash-token", &["launcher"], &mut cx);
    wait_for(&mut cx, "the sign-in", |cx| {
        cx.debug_bounds("play-again").is_some()
    });
}
