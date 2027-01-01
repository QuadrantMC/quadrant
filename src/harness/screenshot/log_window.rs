//! The log in a window of its own, beside the main one.

use std::time::Duration;

use anyhow::{Context as _, Result};
use gpui::{Entity, px, size};
use quadrant_core::{events::InstanceChange, launcher::logs};
use quadrant_host::launcher::LAST_RUN;

use super::{
    Camera, Stage, in_private_session,
    log_tab::{self, LOG, NAMES_IRIS, make},
    play::on_host,
    settings::{ODD_FONT, apply},
};
use crate::{
    color_theme::ThemeId,
    i18n::Locale,
    instances::Instances,
    log_window::{self, MIN_SIZE},
    pages::entry_tabs::LogTab,
    prefs::Prefs,
};

const OLDER: &str = "2026-12-30-1.log";

pub async fn window(stage: &Stage, camera: &Camera) -> Result<()> {
    // It would show on the user's desktop.
    if !in_private_session() {
        return Ok(());
    }
    let (id, files) = on_host(stage, make).await?;
    files.older_runs()?;
    let running = LOG.lines().filter(|line| !line.contains("rash"));
    let running: Vec<_> = running.collect();
    files.crashed(&running.join("\n"), None)?;
    stage.update(|_, cx| Instances::changed(cx))?;
    stage.timer(Duration::from_secs(1)).await;

    let (beside, tab) = open(stage, &id).await?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let printed = logs::lines("[12:04:12] [Render thread/INFO]: [CHAT] Alex: it follows");
    log_tab::emit(stage, &id, InstanceChange::Printed(printed.into()))?;
    camera.take(&beside, "log-window/follows.png").await?;
    beside.update(|window, cx| {
        tab.update(cx, |tab, cx| tab.preview_search("iris", window, cx));
    })?;
    camera.take(&beside, "log-window/search.png").await?;
    beside.update(|window, cx| {
        tab.update(cx, |tab, cx| tab.preview_search("", window, cx));
    })?;

    files.crashed(&LOG.repeat(3), Some(NAMES_IRIS))?;
    log_tab::forget(stage, &id)?;
    stage.update(|_, cx| tab.update(cx, |tab, cx| tab.preview_run(LAST_RUN, cx)))?;
    camera.take(&beside, "log-window/crashed.png").await?;
    beside.update(|window, cx| tab.update(cx, |tab, cx| tab.preview_share(window, cx)))?;
    camera.take(&beside, "log-window/share.png").await?;
    beside.close_dialogs().await?;
    beside.update(|_, cx| tab.update(cx, |tab, cx| tab.preview_copied(true, cx)))?;
    camera.take(&beside, "log-window/copied.png").await?;
    beside.update(|_, cx| tab.update(cx, |tab, cx| tab.preview_copied(false, cx)))?;

    let looks = [
        ("light", "light", 100, Locale::ENGLISH, None),
        ("uk", "dark", 100, Locale::named("uk"), None),
        ("tr", "dark", 100, Locale::named("tr"), None),
        ("large", "dark", 200, Locale::ENGLISH, None),
        ("odd-font", "dark", 100, Locale::ENGLISH, Some(ODD_FONT)),
    ];
    for (name, theme, ui_scale, locale, font) in looks {
        let prefs = Prefs {
            color_theme: ThemeId::new(theme),
            ui_scale,
            locale,
            font: font.map(Into::into),
            log_font: font.map(Into::into),
            ..base.clone()
        };
        apply(stage, prefs)?;
        camera
            .take(&beside, &format!("log-window/{name}.png"))
            .await?;
        beside.resize(MIN_SIZE.map(|side| side * (ui_scale as f32 / 100.)))?;
        camera
            .take(&beside, &format!("log-window/smallest-{name}.png"))
            .await?;
        beside.resize(size(px(960.), px(600.)))?;
    }
    // An older log in a window whose title bar the OS draws.
    let native = Prefs {
        native_decorations: true,
        ..base.clone()
    };
    apply(stage, native)?;
    // Until it knows its size again, which the next one has.
    stage.timer(Duration::from_millis(500)).await;
    beside.update(|window, _| window.remove_window())?;
    stage.timer(Duration::from_millis(500)).await;
    stage.update(|_, cx| log_window::open_run(id.clone(), OLDER.into(), cx))?;
    let (beside, _) = open(stage, &id).await?;
    camera.take(&beside, "log-window/native.png").await?;
    apply(stage, base)?;
    // Which closes it.
    let host_id = id.clone();
    on_host(stage, |host| async move {
        host.launcher().erase(&host_id).await
    })
    .await?;
    stage.update(|_, cx| Instances::changed(cx))?;
    Ok(())
}

async fn open(stage: &Stage, id: &str) -> Result<(Stage, Entity<LogTab>)> {
    stage.update(|_, cx| log_window::open(id.to_string(), cx))?;
    stage.timer(Duration::from_secs(1)).await;
    let opened = stage.update(|_, cx| log_window::preview(id, cx))?;
    let (window, tab) = opened.context("the log has no window")?;
    Ok((stage.beside(window), tab))
}
