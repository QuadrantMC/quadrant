//! What the signed-out see once everybody has the launcher.

use anyhow::Result;
use gpui::{Pixels, Size, px, size};
use quadrant_core::{
    events::LauncherAccess,
    launcher::{instance::NewInstance, options::InstanceOptions},
};

use super::{Camera, Stage, WINDOW, settings::apply};
use crate::{
    backend::Backend,
    color_theme,
    i18n::Locale,
    instances::Instances,
    launcher,
    prefs::Prefs,
    route::Route,
    sign_in::{self, SignIn},
};

/// The smallest that the window gets.
const SMALLEST: Size<Pixels> = size(px(800.), px(500.));

pub async fn to_play(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.sign_out()?;
    let made = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move {
            let made = host.launcher().create(NewInstance {
                name: "Newest snapshot".into(),
                minecraft_version: "26.1".into(),
                loader: None,
                options: InstanceOptions::default(),
            })?;
            Ok(made.id().to_string())
        })
    })?;
    let made = made.await?;
    stage.update(|_, cx| Instances::changed(cx))?;
    stage.update(|_, cx| launcher::show(LauncherAccess::NeedsQuadrantId, cx))?;
    let shot = shots(stage, camera).await;
    stage.update(|_, cx| launcher::show(LauncherAccess::Shown, cx))?;
    let deleted = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move {
            host.launcher().erase(&made).await?;
            Ok(())
        })
    })?;
    deleted.await?;
    stage.update(|_, cx| Instances::changed(cx))?;
    shot
}

async fn shots(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.show(Route::Modpacks)?;
    camera.take(stage, "sign-in/list.png").await?;
    stage.resize_height(960.)?;
    camera.take(stage, "sign-in/whole-list.png").await?;
    stage.resize(WINDOW)?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    for theme in color_theme::built_in() {
        let name = format!("sign-in/theme-{}.png", theme.id.as_str());
        let color_theme = theme.id.clone();
        apply(
            stage,
            Prefs {
                color_theme,
                ..base.clone()
            },
        )?;
        camera.take(stage, &name).await?;
    }
    stage.resize(SMALLEST)?;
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
        let name = format!("sign-in/smallest-{name}.png");
        camera.take(stage, &name).await?;
    }
    apply(stage, base)?;
    stage.resize(WINDOW)?;
    stage.update(sign_in::asks_first)?;
    camera.take(stage, "sign-in/question.png").await?;
    stage.close_dialogs().await?;
    // Default builds have no Quadrant ID client, so this fails at once.
    stage.update(|_, cx| SignIn::start(cx))?;
    camera.take(stage, "sign-in/failed.png").await
}
