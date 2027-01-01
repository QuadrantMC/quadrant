use std::time::Duration;

use anyhow::Result;
use quadrant_core::{account::library::Unsent, settings::WhyOff};
use quadrant_host::{
    LibraryState,
    assistants::{Assistant, Assistants},
};

use super::{Camera, Stage, mods::search_resource_packs};
use crate::{
    assistants::AssistantSetup,
    color_theme,
    i18n::{Locale, t},
    prefs::Prefs,
    route::Route,
    snackbar::{self, SnackbarKind},
};

/// Tall enough to show all of Settings.
const FULL_HEIGHT: f32 = 3400.;

pub async fn page(stage: &Stage, camera: &Camera) -> Result<()> {
    make_up_assistants(stage)?;
    stage.show(Route::Settings)?;
    camera.take(stage, "settings.png").await?;
    stage.resize_height(FULL_HEIGHT)?;
    camera.take(stage, "settings-full.png").await?;
    library(stage, camera).await
}

/// Claude Code with Quadrant, Codex without, and no opencode. A sandbox has none
/// of its own.
fn make_up_assistants(stage: &Stage) -> Result<()> {
    let home = std::env::temp_dir().join("quadrant-screenshot-assistants");
    for folder in [".claude", ".codex"] {
        std::fs::create_dir_all(home.join(folder))?;
    }
    let assistants = Assistants::in_home(&home, vec!["quadrantmc".into()]);
    assistants.set(Assistant::Claude, true)?;
    stage.update(|_, cx| cx.set_global(AssistantSetup(assistants)))
}

/// What Settings says of synced favorites and notes, and how it asks to delete
/// them.
async fn library(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let off = |why| LibraryState {
        is_there: Some(true),
        why_off: Some(why),
        ..LibraryState::default()
    };
    let unsent = |is_full, too_long| LibraryState {
        is_there: Some(true),
        unsent: Unsent { is_full, too_long },
        ..LibraryState::default()
    };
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
        for (state, library) in [
            ("synced", unsent(false, 0)),
            ("full", unsent(true, 0)),
            ("too-long", unsent(false, 2)),
            ("other-account", off(WhyOff::OtherAccount)),
            ("cleared", off(WhyOff::Cleared)),
        ] {
            stage.settings(|page, _, cx| page.preview_library(library, cx))?;
            camera
                .take(stage, &format!("library/{state}-{name}.png"))
                .await?;
        }
        stage.settings(|page, window, cx| page.preview_delete_library(window, cx))?;
        camera
            .take(stage, &format!("library/delete-{name}.png"))
            .await?;
        stage.close_dialogs().await?;
    }
    apply(stage, base)
}

/// As unlike the app's own as a font gets.
pub const ODD_FONT: &str = "Papyrus";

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
        (in_locale(Locale::named("tr")), "tr"),
        (in_locale(Locale::named("uk")), "uk"),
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

/// Tall enough for the settings down to the fonts' lists.
const FONTS_HEIGHT: f32 = 1150.;

/// The pickers of the fonts, and pages in a font that is odd, in one that
/// can't write the language, and in one that is gone.
pub async fn fonts(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let fonts = stage.settings(|page, _, _| page.fonts_view())?;
    // The resize back to the usual window has to land first.
    stage.timer(Duration::from_secs(1)).await;
    stage.resize_height(FONTS_HEIGHT)?;
    camera.take(stage, "fonts/settings.png").await?;
    stage.update(|window, cx| fonts.update(cx, |fonts, cx| fonts.preview_font(window, cx)))?;
    stage.press_keys("enter")?;
    camera.take(stage, "fonts/list.png").await?;
    stage.press_keys("s e r i f")?;
    camera.take(stage, "fonts/list-searched.png").await?;
    stage.press_keys("escape")?;
    #[cfg(feature = "launcher")]
    if stage.update(|_, cx| crate::launcher::is_shown(cx))? {
        stage.update(|window, cx| {
            fonts.update(cx, |fonts, cx| fonts.preview_log_font(window, cx))
        })?;
        stage.press_keys("enter")?;
        camera.take(stage, "fonts/log-list.png").await?;
        stage.press_keys("escape")?;
    }
    let written_in = |font: &str, locale| Prefs {
        font: Some(font.into()),
        locale,
        ..base.clone()
    };
    for (name, prefs) in [
        ("odd", written_in(ODD_FONT, Locale::ENGLISH)),
        ("odd-uk", written_in(ODD_FONT, Locale::named("uk"))),
        ("odd-tr", written_in(ODD_FONT, Locale::named("tr"))),
        ("gone", written_in("Uninstalled Sans", Locale::ENGLISH)),
    ] {
        apply(stage, prefs)?;
        stage.show(Route::Settings)?;
        camera
            .take(stage, &format!("fonts/settings-{name}.png"))
            .await?;
        stage.show(Route::Modpacks)?;
        camera
            .take(stage, &format!("fonts/modpacks-{name}.png"))
            .await?;
    }
    apply(stage, base)
}
