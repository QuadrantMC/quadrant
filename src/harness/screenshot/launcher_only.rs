//! Playing only in Quadrant: what is left of the pages without the other
//! launchers, and the switch for it. The switch for the launcher itself, too.

use std::time::Duration;

use anyhow::Result;
use gpui::{px, size};
use gpui_component::WindowExt as _;
use quadrant_core::{
    launcher::{instance::NewInstance, options::InstanceOptions},
    settings::{LAUNCHER, LAUNCHER_ONLY, Setting},
};

use super::{
    Camera, Stage, WINDOW,
    play::{SMALLEST, on_host},
    samples::ALPHA_PACK,
    settings::apply,
};
use crate::{
    i18n::Locale,
    instances::Instances,
    only_offer,
    pages::{GamesImport, offer_games},
    prefs::Prefs,
    route::Route,
};

/// Tall enough for the switches and the list of the import.
const TALL: f32 = 2600.;

pub async fn pages(stage: &Stage, camera: &Camera) -> Result<()> {
    let made = on_host(stage, |host| async move {
        let made = host.launcher().create(NewInstance {
            name: "Newest snapshot".into(),
            minecraft_version: "26.1".into(),
            loader: None,
            options: InstanceOptions::default(),
        })?;
        Ok(made.id().to_string())
    })
    .await?;
    stage.update(|_, cx| Instances::changed(cx))?;
    camera.take(stage, "launcher-only/before.png").await?;
    stage.update(only_offer::ask)?;
    camera.take(stage, "launcher-only/offer.png").await?;
    stage.update(|window, cx| window.close_dialog(cx))?;
    let games = on_host(stage, |host| async move { host.launcher().other_games() }).await?;
    stage.update(|window, cx| offer_games(games, |_, _| {}, window, cx))?;
    stage.timer(Duration::from_secs(1)).await;
    camera.take(stage, "launcher-only/offer-games.png").await?;
    stage.update(|window, cx| window.close_dialog(cx))?;
    switch(stage, &LAUNCHER_ONLY, true).await?;
    let shot = shots(stage, camera).await;
    switch(stage, &LAUNCHER_ONLY, false).await?;
    shot?;
    switch(stage, &LAUNCHER, false).await?;
    let shot = turned_off(stage, camera).await;
    switch(stage, &LAUNCHER, true).await?;
    shot?;
    stage.show(Route::Modpacks)?;
    camera.take(stage, "launcher-only/after.png").await?;
    on_host(stage, |host| async move {
        host.launcher().erase(&made).await?;
        Ok(())
    })
    .await?;
    stage.update(|_, cx| Instances::changed(cx))
}

/// Changes the setting as the switch does, and gives the pages time to follow.
async fn switch(stage: &Stage, setting: &'static Setting<bool>, on: bool) -> Result<()> {
    on_host(stage, move |host| async move {
        host.set_config_value(setting.key, on.into())
    })
    .await?;
    stage.timer(Duration::from_secs(1)).await;
    Ok(())
}

async fn turned_off(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.show(Route::Modpacks)?;
    camera.take(stage, "launcher-only/off-list.png").await?;
    stage.show(Route::Settings)?;
    stage.resize(size(SMALLEST.width, px(TALL)))?;
    camera.take(stage, "launcher-only/off-settings.png").await?;
    stage.resize(WINDOW)
}

async fn shots(stage: &Stage, camera: &Camera) -> Result<()> {
    camera.take(stage, "launcher-only/list.png").await?;
    stage.modpacks(|page, _, cx| page.preview_start_menu(Some(ALPHA_PACK), "", Vec::new(), cx))?;
    camera.take(stage, "launcher-only/menu.png").await?;
    stage.modpacks(|page, _, cx| page.preview_prism_menu(None, cx))?;
    stage.show(Route::InstalledContent)?;
    camera
        .take(stage, "launcher-only/installed-content.png")
        .await?;

    stage.show(Route::Settings)?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    for (locale, name) in [
        (Locale::ENGLISH, "en"),
        (Locale::named("tr"), "tr"),
        (Locale::named("uk"), "uk"),
    ] {
        let prefs = Prefs {
            locale,
            chosen_locale: Some(locale),
            ..base.clone()
        };
        apply(stage, prefs)?;
        stage.resize(size(SMALLEST.width, px(TALL)))?;
        let name = format!("launcher-only/settings-{name}.png");
        camera.take(stage, &name).await?;
    }
    apply(stage, base)?;
    stage.settings(|page, _, cx| page.games_import_view().update(cx, GamesImport::toggle))?;
    stage.timer(Duration::from_secs(1)).await;
    camera.take(stage, "launcher-only/import.png").await?;
    stage.settings(|page, _, cx| page.games_import_view().update(cx, GamesImport::toggle))?;
    stage.resize(WINDOW)
}
