//! The dialog as a user has it, over a plan that nobody was asked for.

use gpui::{TestAppContext, VisualTestContext, px, size};
use quadrant_core::events::LauncherAccess;
use quadrant_core::models::ModLoader;

use super::*;
use crate::{
    pages::mod_install::tests::from_host,
    test_app::{self, at_rest, click, wait_for},
};

struct App {
    dir: tempfile::TempDir,
    form: Entity<ServerForm>,
    cx: VisualTestContext,
}

/// The dialog over "Alpha", which has `loader`.
fn open_over(loader: ModLoader, cx: &mut TestAppContext) -> App {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = test_app::open_showing(&["launcher"], dir.path(), cx, |_, _| gpui::Empty);
    cx.simulate_resize(size(px(1082.), px(1600.)));
    cx.update(|window, _| window.activate_window());
    from_host(&mut cx, move |host| async move {
        host.create_modpack("Alpha".into(), "1.21.1".into(), loader)
            .await
    });
    let form = cx.update(|window, cx| open("Alpha", window, cx));
    App { dir, form, cx }
}

fn open_planned(cx: &mut TestAppContext) -> App {
    let mut app = open_over(ModLoader::Unknown, cx);
    // Its own answer comes first.
    app.wait_failed();
    app.form.update(&mut app.cx, |form, cx| {
        form.show(Loadable::Ready(preview::plan()), cx)
    });
    at_rest(&mut app.cx);
    app
}

impl App {
    #[track_caller]
    fn wait_failed(&mut self) {
        let form = self.form.clone();
        wait_for(&mut self.cx, "the plan to fail", |cx| {
            form.read_with(cx, |form, _| matches!(form.plan, Loadable::Failed(_)))
        });
    }

    fn mods(&self) -> Vec<String> {
        let form = self
            .form
            .read_with(&self.cx, |form, _| form.options.clone());
        form.mods.into_iter().collect()
    }

    fn shows(&mut self, part: &'static str) -> bool {
        at_rest(&mut self.cx);
        self.cx.debug_bounds(part).is_some()
    }

    fn choose(&mut self, to: PathBuf) {
        wait_for(&mut self.cx, "the question where to", |cx| {
            cx.did_prompt_for_new_path()
        });
        self.cx.simulate_new_path_selection(|_| Some(to));
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn a_loader_without_servers_is_said_plainly(cx: &mut TestAppContext) {
    let mut app = open_over(ModLoader::LiteLoader, cx);
    app.wait_failed();
    let told = app.form.read_with(&app.cx, |form, _| match &form.plan {
        Loadable::Failed(error) => error.clone(),
        _ => unreachable!(),
    });
    assert_eq!(told, t("errorServerLoaderUnsupported"));
    let ready = app.form.read_with(&app.cx, |form, cx| form.ready(cx));
    assert_eq!(ready, Ready::No);
    assert!(!app.shows("export-again"));
}

#[gpui::test]
fn what_nobody_speaks_for_is_in_and_can_be_left_out(cx: &mut TestAppContext) {
    let mut app = open_planned(cx);
    let usual = ["chat.jar", "flywheel.jar", "journeymap.jar", "lithium.jar"];
    assert_eq!(app.mods(), usual);
    click(&mut app.cx, "server-journeymap.jar");
    click(&mut app.cx, "server-sodium.jar");
    let chosen = ["chat.jar", "flywheel.jar", "lithium.jar", "sodium.jar"];
    assert_eq!(app.mods(), chosen);
}

#[gpui::test]
fn a_mod_that_would_lack_something_is_named_while_it_is_in(cx: &mut TestAppContext) {
    let mut app = open_planned(cx);
    assert!(app.shows("server-unmet"));
    click(&mut app.cx, "server-chat.jar");
    assert!(!app.shows("server-unmet"));
}

#[gpui::test]
fn a_folder_with_files_keeps_the_dialog(cx: &mut TestAppContext) {
    let mut app = open_planned(cx);
    let full = app.dir.path().join("full");
    std::fs::create_dir(&full).unwrap();
    std::fs::write(full.join("mine.txt"), "").unwrap();
    click(&mut app.cx, "confirm");
    app.choose(full);
    let told = app.cx.update(|_, cx| snackbar::text(cx));
    assert_eq!(told, Some(t("errorFolderNotEmpty")));
    assert!(app.cx.update(|window, cx| window.has_active_dialog(cx)));
    assert!(!app.cx.update(|_, cx| is_exporting(cx)));
}

#[gpui::test]
fn the_name_says_whether_it_is_a_zip(cx: &mut TestAppContext) {
    let mut app = open_planned(cx);
    let name = |app: &App| app.form.read_with(&app.cx, |form, _| form.file_name());
    assert_eq!(name(&app), "Alpha-server");
    click(&mut app.cx, "server-zip");
    assert_eq!(name(&app), "Alpha-server.zip");
}

#[gpui::test]
fn it_closes_when_the_launcher_is_hidden(cx: &mut TestAppContext) {
    let mut app = open_planned(cx);
    app.cx
        .update(|_, cx| crate::launcher::show(LauncherAccess::Hidden, cx));
    at_rest(&mut app.cx);
    assert!(!app.cx.update(|window, cx| window.has_active_dialog(cx)));
}
