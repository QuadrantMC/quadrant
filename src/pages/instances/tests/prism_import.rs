//! The import of Prism Launcher's instances, as the Settings page has it.

use super::*;
use crate::{instances::Import, ops::InFlight, pages::instances::prism_import::PrismImport};

const VERSION: &str = r#"{"uid":"net.minecraft","version":"1.21.1"}"#;

/// The open list over a Prism Launcher with these instances, each with a world
/// of so many bytes.
fn open(cx: &mut TestAppContext, instances: &[(&str, usize)]) -> App<PrismImport> {
    let mut app = App::with(cx, |_, cx| PrismImport::new(cx));
    let prism = app.dir.path().join("prism");
    std::fs::create_dir_all(prism.join("instances")).unwrap();
    for (id, size) in instances {
        write(&app, id, *size);
    }
    let folder = prism.to_string_lossy().into();
    app.host()
        .set_config_value("prismLauncherFolder", folder)
        .unwrap();
    assert!(!app.shows("import-prism"));
    app.click("prism-import");
    app
}

fn write(app: &App<PrismImport>, id: &str, size: usize) {
    let prism = app.dir.path().join("prism");
    let world = test_app::write_instance(&prism, id, VERSION).join("minecraft/saves/World");
    std::fs::create_dir_all(&world).unwrap();
    std::fs::write(world.join("level.dat"), vec![0; size]).unwrap();
}

fn made(app: &mut App<PrismImport>) -> Vec<String> {
    let host = app.host();
    let list = host.launcher().list().unwrap().instances.into_iter();
    list.map(|info| info.instance.id().to_string()).collect()
}

fn wait_for_the_end(app: &mut App<PrismImport>) {
    app.wait("the import", |app| {
        let is_running = |cx: &gpui::App| InFlight::<Import>::is_any(cx, |_| true);
        !app.cx.update(|_, cx| is_running(cx))
    });
    test_app::at_rest(&mut app.cx);
}

#[gpui::test]
fn only_the_ticked_instances_are_imported(cx: &mut TestAppContext) {
    let mut app = open(cx, &[("a", 1 << 20), ("b", 2048), ("c", 1)]);
    app.wait_shown("prism-size-c");
    let size = |app: &App<PrismImport>, id| app.page.read_with(&app.cx, |page, _| page.size(id));
    assert_eq!(size(&app, "a").as_deref(), Some("1MB"));
    assert_eq!(size(&app, "b").as_deref(), Some("2kB"));

    // Nothing is ticked before the user does it.
    app.click("import-prism");
    assert!(!app.shows("import-progress"));
    app.click("prism-every");
    app.click("prism-b");
    let sum = app.page.read_with(&app.cx, |page, _| page.sum());
    assert_eq!(sum, "2 instances, 1MB");
    app.click("import-prism");
    wait_for_the_end(&mut app);
    assert_eq!(app.told().unwrap(), "2 instances imported");
    let mut ids = made(&mut app);
    ids.sort();
    assert_eq!(ids, ["a", "c"]);
    app.wait_shown("imported-before-a");
    assert!(!app.shows("imported-before-b"));

    // They aren't ticked any more, so a second press doesn't copy them again.
    app.click("import-prism");
    assert!(!app.shows("import-progress"));
}

#[gpui::test]
fn what_cant_be_imported_says_so(cx: &mut TestAppContext) {
    let mut app = open(cx, &[("good", 1)]);
    app.wait_shown("prism-good");
    let prism = app.dir.path().join("prism");
    test_app::write_instance(&prism, "bad", "");
    app.page.update(&mut app.cx, |page, cx| page.refresh(cx));
    app.wait("the new list", |app| {
        app.page.read_with(&app.cx, |page, _| page.all().len() == 2)
    });
    assert!(app.shows("prism-good") && !app.shows("prism-bad"));

    // Deleted in Prism Launcher since.
    app.click("prism-good");
    std::fs::remove_dir_all(prism.join("instances/good")).unwrap();
    app.click("import-prism");
    wait_for_the_end(&mut app);
    let told = app.told().unwrap();
    assert!(told.starts_with("Couldn't import good. "), "{told}");
    assert!(!told.contains("error"), "{told}");
    app.wait("it to go", |app| !app.shows("prism-good"));
}

#[gpui::test]
fn another_folder_has_other_instances(cx: &mut TestAppContext) {
    let mut app = open(cx, &[("a", 1)]);
    app.click("prism-a");
    let empty = app.dir.path().join("empty");
    std::fs::create_dir_all(empty.join("instances")).unwrap();
    let folder = empty.to_string_lossy().into();
    app.host()
        .set_config_value("prismLauncherFolder", folder)
        .unwrap();
    app.page.update(&mut app.cx, |page, cx| page.start_over(cx));
    app.wait_shown("prism-none");
    assert!(!app.shows("import-prism"));
}

#[gpui::test]
fn a_running_import_is_shown_and_can_be_given_up(cx: &mut TestAppContext) {
    use quadrant_core::events::ImportProgress;
    use quadrant_host::launcher::GiveUp;

    let mut app = open(cx, &[("a", 1)]);
    app.click("prism-a");
    let give_up = GiveUp::default();
    let import = Import {
        ids: vec!["a".into()],
        give_up: give_up.clone(),
    };
    app.cx.update(|_, cx| {
        InFlight::<Import>::global(cx).update(cx, |ops, cx| ops.preview([import], cx));
    });
    let progress = ImportProgress {
        name: "a".into(),
        bytes_done: 1,
        bytes: 4,
    };
    events::report(HostEvent::PrismImport(progress), &mut app.cx);
    // A second one can't start beside it, and folding hides nothing of it.
    app.click("import-prism");
    let running = app
        .cx
        .update(|_, cx| InFlight::<Import>::global(cx).read(cx).iter().count());
    assert_eq!(running, 1);
    app.click("prism-import");
    assert!(!app.shows("import-prism") && app.shows("import-progress"));
    app.click("cancel-import");
    assert!(give_up.is_asked());
}
