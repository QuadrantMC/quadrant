use anyhow::Result;

use super::{Camera, Stage, mods::search_resource_packs};
use crate::{
    color_theme,
    i18n::{Locale, t},
    prefs::Prefs,
    route::Route,
    snackbar::{self, SnackbarKind},
};

/// Tall enough to show all of Settings.
const FULL_HEIGHT: f32 = 3400.;

pub async fn page(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.show(Route::Settings)?;
    camera.take(stage, "settings.png").await?;
    stage.resize_height(FULL_HEIGHT)?;
    camera.take(stage, "settings-full.png").await
}

/// Shows `prefs` without saving them.
pub fn apply(stage: &Stage, prefs: Prefs) -> Result<()> {
    stage.update(|_, cx| prefs.apply(cx))
}

/// Each language, the UI scale at both ends of its range and square mod
/// icons, on Settings and on Search.
pub async fn prefs(stage: &Stage, camera: &Camera) -> Result<()> {
    search_resource_packs(stage).await?;
    stage.resize_height(FULL_HEIGHT)?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let in_locale = |locale| Prefs {
        locale,
        chosen_locale: Some(locale),
        ..base.clone()
    };
    let at_scale = |ui_scale| Prefs {
        ui_scale,
        ..base.clone()
    };
    for (prefs, name) in [
        (in_locale(Locale::Turkish), "tr"),
        (in_locale(Locale::Ukrainian), "uk"),
        (at_scale(50), "50"),
        (at_scale(150), "150"),
        (at_scale(200), "200"),
    ] {
        apply(stage, prefs)?;
        for (route, page) in [(Route::Settings, "settings"), (Route::Search, "search")] {
            stage.show(route)?;
            camera
                .take(stage, &format!("prefs/{page}-{name}.png"))
                .await?;
        }
    }
    let square = Prefs {
        clip_icons: false,
        ..base.clone()
    };
    apply(stage, square)?;
    camera.take(stage, "prefs/search-square-icons.png").await?;
    apply(stage, base)
}

/// Each built-in theme on the Modpacks page under a snackbar, on Settings and
/// behind a dialog.
pub async fn themes(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    for theme in color_theme::built_in() {
        let name = |page| format!("themes/theme-{}-{page}.png", theme.id.as_str());
        let prefs = Prefs {
            color_theme: theme.id.clone(),
            ..base.clone()
        };
        apply(stage, prefs)?;
        stage.show(Route::Modpacks)?;
        stage.update(|_, cx| snackbar::show(cx, SnackbarKind::Success, t("setModpackSuccess")))?;
        camera.take(stage, &name("modpacks")).await?;
        stage.show(Route::Settings)?;
        camera.take(stage, &name("settings")).await?;
        stage.modpacks(|page, window, cx| page.open_create_dialog(window, cx))?;
        camera.take(stage, &name("dialog")).await?;
        stage.close_dialogs().await?;
    }
    apply(stage, base)
}
