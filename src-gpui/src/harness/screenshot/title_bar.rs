//! What stays on screen over every page: the title bar, its panel and update
//! button, and the snackbar.

use std::{cell::RefCell, collections::HashMap};

use anyhow::{Context as _, Result};
use gpui::{Bounds, Pixels, point, px};
use quadrant_core::events::Progress;

use super::{Camera, SETTLE, Stage, samples};
use crate::{
    events,
    i18n::{t, t_with},
    notifications::Notifications,
    snackbar::{self, SnackbarKind},
};

thread_local! {
    static ROWS: RefCell<HashMap<&'static str, Vec<Bounds<Pixels>>>> = RefCell::default();
}

/// Notes where the last frame put each part of the title bar's row `name`.
pub fn watched(row: gpui::Div, name: &'static str) -> gpui::Div {
    row.on_children_prepainted(move |parts, _, _| {
        ROWS.with_borrow_mut(|rows| rows.insert(name, parts));
    })
}

/// The parts of the title bar's row `name`, from left to right: `bar` has the
/// title pill and the `cluster`, which ends with the window's `controls`,
/// which start with the bell.
pub fn parts(name: &'static str) -> Vec<Bounds<Pixels>> {
    ROWS.with_borrow(|rows| rows.get(name).cloned().unwrap_or_default())
}

pub async fn title_bar(stage: &Stage, camera: &Camera) -> Result<()> {
    camera.take(stage, "title-bar/bar.png").await?;
    #[cfg(windows)]
    super::hit_test::check(stage)?;

    let preview = |snackbars: &[_], account, news| {
        stage.update(|_, cx| {
            snackbar::view(cx).update(cx, |this, cx| this.preview_history(snackbars, cx));
            Notifications::global(cx).update(cx, |this, cx| this.preview(account, news, cx))
        })
    };
    preview(
        &samples::snackbars(),
        samples::notifications(),
        samples::news(),
    )?;
    camera.take(stage, "title-bar/bell-unread.png").await?;
    let bell = *parts("controls").first().context("no bell")?;
    stage.press(bell.center(), 1)?;
    stage.draw()?;
    camera.take_now(stage, "title-bar/panel-enter-mid.png")?;
    stage.timer(SETTLE).await;
    camera.take_now(stage, "title-bar/panel-open.png")?;
    // A press outside the panel closes it.
    stage.press(point(px(400.), px(400.)), 1)?;
    stage.draw()?;
    camera.take_now(stage, "title-bar/panel-exit-mid.png")?;
    preview(&[], Vec::new(), samples::news())?;
    camera.take(stage, "title-bar/bell-news.png").await?;
    preview(&[], Vec::new(), Vec::new())
}

pub async fn snackbars(stage: &Stage, camera: &Camera) -> Result<()> {
    let show = |kind, message| stage.update(|_, cx| snackbar::show(cx, kind, message));
    show(SnackbarKind::Success, t("setModpackSuccess"))?;
    camera.take(stage, "snackbar/success.png").await?;
    for (done, name) in [
        (Progress::new(0.42), "snackbar/export-running.png"),
        (Progress::DONE, "snackbar/export-done.png"),
    ] {
        stage.update(|_, cx| snackbar::present(cx, events::export_snack(done)))?;
        camera.take(stage, name).await?;
    }
    let reason = "The process cannot access the file because it is being used by another process. (os error 32)";
    show(
        SnackbarKind::Error,
        t_with("failedToDelete", &[("reason", reason)]),
    )?;
    camera.take(stage, "snackbar/error.png").await?;
    show(SnackbarKind::Deleted, "".into())?;
    camera.take(stage, "snackbar/deleted.png").await?;
    show(SnackbarKind::Saved, "Alpha Pack | 1.21.1 | Fabric".into())?;
    camera.take(stage, "snackbar/saved.png").await?;
    show(SnackbarKind::Error, t("invalidData"))?;
    camera.take(stage, "snackbar/invalid-data.png").await?;
    show(
        SnackbarKind::Warning,
        t_with("modpackSyncNeedsReview", &[("name", samples::ALPHA_PACK)]),
    )?;
    camera.take(stage, "snackbar/sync-warning.png").await
}

/// The update button while downloading and once ready, over the settings page
/// with its channel picker. No update server is asked.
#[cfg(feature = "updater")]
pub async fn updater(stage: &Stage, camera: &Camera) -> Result<()> {
    use crate::{
        route::Route,
        updater::{Status, Updater},
    };
    let preview = |status| stage.update(|_, cx| Updater::preview(status, cx));
    stage.show(Route::Settings)?;
    preview(Status::Downloading(0.42))?;
    camera.take(stage, "update-downloading.png").await?;
    let update = quadrant_host::updates::Update::preview("27.1.0-preview.9");
    preview(Status::Ready(update.into()))?;
    camera.take(stage, "update-ready.png").await?;
    preview(Status::Idle)
}
