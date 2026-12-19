//! A test window over a host on throwaway folders, for tests that press the
//! real pages. Nobody is signed in and no credentials are set.

use std::{path::Path, time::Duration};

use gpui::{AppContext as _, Context, Entity, Render, TestAppContext, VisualTestContext, Window};
use gpui_component::Root;

use crate::{
    app, backend::Backend, build_host, color_theme, notifications, prefs::Prefs, snackbar, theme,
};

/// Opens `build`'s view in a window, with `dir/data` and `dir/mc` as the
/// data and Minecraft folders.
pub fn open<V: Render>(
    dir: &Path,
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> (Entity<V>, VisualTestContext) {
    // The host answers from its own runtime's threads.
    cx.executor().allow_parking();
    std::fs::create_dir_all(dir.join("mc/modpacks")).unwrap();
    let host = build_host(Some(dir.join("data")), Some(dir.join("mc")), ["", "", ""]).unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let prefs = Prefs::read(&host);
    let themes = color_theme::Themes::scan(&color_theme::folder(&host.options().data_dir));
    cx.update(|cx| {
        gpui_component::init(cx);
        theme::install(cx);
        cx.set_global(Backend::new(host, runtime));
        cx.set_global(themes);
        prefs.install(cx);
        app::bind_zoom_keys(cx);
        snackbar::install(cx);
        notifications::install(false, cx);
    });
    let mut view = None;
    let window = cx.add_window(|window, cx| {
        let built = cx.new(|cx| build(window, cx));
        view = Some(built.clone());
        Root::new(built, window, cx)
    });
    let cx = VisualTestContext::from_window(window.into(), cx);
    (view.unwrap(), cx)
}

/// Waits for `done`, giving the host's threads time to answer.
#[track_caller]
pub fn wait_for(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    for _ in 0..200 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("timed out waiting for {what}");
}
