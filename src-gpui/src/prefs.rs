//! The settings that change how the whole window looks: the language, the
//! UI scale, the color theme, round or rounded-square mod icons and the OS
//! title bar.
//!
//! [`Prefs`] is a gpui global read from the config before the window opens.
//! Setters apply a change at once and save it in the background; a reload
//! re-reads the config after the settings page or settings sync changed it.
//! Views that keep a string or a shape across frames observe the global.

use std::sync::LazyLock;

use anyhow::Result;
use gpui::{App, Global, Task};
use quadrant_host::QuadrantHost;
use serde_json::Value;

use crate::{
    backend::Backend,
    color_theme::{ThemeId, Themes},
    events,
    i18n::{self, Locale},
    theme,
};

const LOCALE_KEY: &str = "locale";
const UI_SCALE_KEY: &str = "uiScale";
const CLIP_ICONS_KEY: &str = "clipIcons";
const NATIVE_DECORATIONS_KEY: &str = "nativeDecorations";
const COLOR_THEME_KEY: &str = "colorTheme";

/// The desktop app's `uiScale.ts`: percent of the 16.8px root font size.
pub const DEFAULT_UI_SCALE: u32 = 100;
pub const MIN_UI_SCALE: u32 = 50;
pub const MAX_UI_SCALE: u32 = 200;
pub const UI_SCALE_STEP: u32 = 10;

/// `clampUiScale`: anything but a finite number is the default; numbers are
/// rounded into range.
pub fn clamp_ui_scale(scale: Option<f64>) -> u32 {
    match scale {
        Some(scale) if scale.is_finite() => scale
            .round()
            .clamp(f64::from(MIN_UI_SCALE), f64::from(MAX_UI_SCALE))
            as u32,
        _ => DEFAULT_UI_SCALE,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub locale: Locale,
    /// Percent, within [`MIN_UI_SCALE`]..=[`MAX_UI_SCALE`].
    pub ui_scale: u32,
    /// Round mod icons; rounded squares when off.
    pub clip_icons: bool,
    /// The OS draws the title bar and window buttons.
    pub native_decorations: bool,
    /// As saved, which may name a theme this machine doesn't have.
    pub color_theme: ThemeId,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            locale: Locale::English,
            ui_scale: DEFAULT_UI_SCALE,
            clip_icons: true,
            native_decorations: false,
            color_theme: ThemeId::default(),
        }
    }
}

impl Global for Prefs {}

impl Prefs {
    /// Each key as the desktop app reads it, with its defaults.
    pub fn read(host: &QuadrantHost) -> Self {
        let value = |key: &str| host.get_config_value(key).ok().flatten();
        let defaults = Self::default();
        Self {
            locale: Locale::parse(value(LOCALE_KEY).as_ref().and_then(Value::as_str)),
            ui_scale: clamp_ui_scale(value(UI_SCALE_KEY).as_ref().and_then(Value::as_f64)),
            clip_icons: value(CLIP_ICONS_KEY)
                .and_then(|value| value.as_bool())
                .unwrap_or(defaults.clip_icons),
            native_decorations: value(NATIVE_DECORATIONS_KEY)
                .and_then(|value| value.as_bool())
                .unwrap_or(defaults.native_decorations),
            color_theme: value(COLOR_THEME_KEY)
                .as_ref()
                .and_then(Value::as_str)
                .map_or(defaults.color_theme, |id| ThemeId::new(id.to_string())),
        }
    }

    pub fn global(cx: &App) -> &Self {
        static DEFAULT: LazyLock<Prefs> = LazyLock::new(Prefs::default);
        cx.try_global::<Self>().unwrap_or(&DEFAULT)
    }

    /// Applies `self` and keeps following settings sync. Before the window
    /// opens, so it opens in the right language, scale and decorations.
    pub fn install(self, cx: &mut App) {
        self.apply(cx);
        let mut events = Backend::global(cx).subscribe_events();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |cx| {
            while events::next_burst(&mut events, &["configChanged"], &executor).await {
                cx.update(Self::reload);
            }
        })
        .detach();
    }

    /// Shows `self` now, without saving it.
    pub fn apply(self, cx: &mut App) {
        let old = cx.try_global::<Self>().cloned();
        if old.as_ref().map(|old| old.locale) != Some(self.locale) {
            i18n::set_locale(self.locale);
        }
        if old.as_ref().map(|old| old.ui_scale) != Some(self.ui_scale) {
            theme::set_ui_scale(self.ui_scale, cx);
        }
        show_color_theme(&self.color_theme, cx);
        // Only Linux can swap a window's decorations once it is open; elsewhere
        // the next window, at the next start, has them.
        #[cfg(target_os = "linux")]
        if old
            .as_ref()
            .is_some_and(|old| old.native_decorations != self.native_decorations)
        {
            for window in cx.windows() {
                let _ = window.update(cx, |_, window, _| {
                    window.request_decorations(window_decorations(&self))
                });
            }
        }
        if old.as_ref() != Some(&self) {
            cx.set_global(self);
            cx.refresh_windows();
        }
    }

    /// Re-reads the config, after something other than these setters
    /// changed it.
    pub fn reload(cx: &mut App) {
        cx.default_global::<Exchange>().stale = true;
        run_exchange(cx);
    }

    pub fn set_locale(locale: Locale, cx: &mut App) {
        Self {
            locale,
            ..Self::global(cx).clone()
        }
        .apply(cx);
        save(cx, LOCALE_KEY, locale.code().into());
    }

    /// `setUiScale`: clamps, applies, saves.
    pub fn set_ui_scale(scale: i64, cx: &mut App) {
        let ui_scale = clamp_ui_scale(Some(scale as f64));
        Self {
            ui_scale,
            ..Self::global(cx).clone()
        }
        .apply(cx);
        save(cx, UI_SCALE_KEY, ui_scale.into());
    }

    pub fn set_color_theme(color_theme: ThemeId, cx: &mut App) {
        let saved = color_theme.as_str().to_string();
        Self {
            color_theme,
            ..Self::global(cx).clone()
        }
        .apply(cx);
        save(cx, COLOR_THEME_KEY, saved.into());
    }

    /// One [`UI_SCALE_STEP`] up for a positive `direction`, down for a
    /// negative one, as the desktop app's zoom shortcuts.
    pub fn zoom(direction: i64, cx: &mut App) {
        let scale = i64::from(Self::global(cx).ui_scale);
        Self::set_ui_scale(scale + direction * i64::from(UI_SCALE_STEP), cx);
    }
}

/// Switches to `id`'s theme as [`Themes`] has it now, unless it shows
/// already; a rescan can change a theme's colors without changing its id.
pub fn show_color_theme(id: &ThemeId, cx: &mut App) {
    let wanted = Themes::global(cx).resolve(id);
    let (palette, mode) = (wanted.palette, wanted.mode);
    if *theme::palette() != palette || gpui_component::Theme::global(cx).mode != mode {
        theme::set_palette(palette, mode, cx);
    }
}

/// What the window asks the platform for.
pub fn window_decorations(prefs: &Prefs) -> gpui::WindowDecorations {
    if prefs.native_decorations {
        gpui::WindowDecorations::Server
    } else {
        gpui::WindowDecorations::Client
    }
}

/// What the config and the window still have to tell each other. One request
/// runs at a time, so a burst of zoom steps can't be saved out of order, and
/// an answer that something newer overtook is asked for again instead of
/// shown.
#[derive(Default)]
struct Exchange {
    /// Settings waiting to be written, in the order they changed.
    unsaved: Vec<(&'static str, Value)>,
    /// The config changed since it was last read.
    stale: bool,
    running: bool,
}

impl Global for Exchange {}

impl Exchange {
    /// Whether nothing changed since the request that just ended.
    fn settled(&self) -> bool {
        self.unsaved.is_empty() && !self.stale
    }
}

fn save(cx: &mut App, key: &'static str, value: Value) {
    let exchange = cx.default_global::<Exchange>();
    exchange.unsaved.retain(|(each, _)| *each != key);
    exchange.unsaved.push((key, value));
    run_exchange(cx);
}

fn run_exchange(cx: &mut App) {
    if std::mem::replace(&mut cx.default_global::<Exchange>().running, true) {
        return;
    }
    cx.spawn(async move |cx| {
        while let Some(request) = cx.update(next_request) {
            let Ok(Some(read)) = request.await else {
                continue;
            };
            cx.update(|cx| {
                let exchange = cx.global_mut::<Exchange>();
                if exchange.settled() {
                    read.apply(cx);
                } else {
                    exchange.stale = true;
                }
            });
        }
    })
    .detach();
}

/// Writes what is unsaved and then reads the config again if it is stale.
fn next_request(cx: &mut App) -> Option<Task<Result<Option<Prefs>>>> {
    let exchange = cx.global_mut::<Exchange>();
    exchange.running = !exchange.settled();
    if !exchange.running {
        return None;
    }
    let unsaved = std::mem::take(&mut exchange.unsaved);
    let stale = std::mem::take(&mut exchange.stale);
    Some(Backend::global(cx).run(cx, move |host| async move {
        for (key, value) in unsaved {
            if let Err(error) = host.set_config_value(key, value) {
                log::warn!("Failed to save a setting: {error:#}");
            }
        }
        Ok(stale.then(|| Prefs::read(&host)))
    }))
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc, time::Duration};

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::test_app;

    #[test]
    fn clamps_the_ui_scale_like_the_desktop_app() {
        assert_eq!(clamp_ui_scale(None), 100);
        assert_eq!(clamp_ui_scale(Some(f64::NAN)), 100);
        assert_eq!(clamp_ui_scale(Some(10.)), 50);
        assert_eq!(clamp_ui_scale(Some(400.)), 200);
        assert_eq!(clamp_ui_scale(Some(114.6)), 115);
        assert_eq!(clamp_ui_scale(Some(120.)), 120);
    }

    #[test]
    fn reads_each_key_with_its_default() {
        let temp = tempfile::tempdir().unwrap();
        let mut options =
            quadrant_host::QuadrantHostOptions::new(temp.path().join("data"), "", "", "");
        options.mc_folder = Some(temp.path().join("mc"));
        options.keyring_service_name = "quadrant-gpui-tests".into();
        let host = QuadrantHost::new(options).unwrap();
        host.init_config().unwrap();
        assert_eq!(Prefs::read(&host), Prefs::default());

        host.set_config_value(LOCALE_KEY, "uk".into()).unwrap();
        host.set_config_value(UI_SCALE_KEY, 130.into()).unwrap();
        host.set_config_value(CLIP_ICONS_KEY, false.into()).unwrap();
        host.set_config_value(NATIVE_DECORATIONS_KEY, true.into())
            .unwrap();
        assert_eq!(
            Prefs::read(&host),
            Prefs {
                locale: Locale::Ukrainian,
                ui_scale: 130,
                clip_icons: false,
                native_decorations: true,
                color_theme: ThemeId::default(),
            }
        );
        host.set_config_value(UI_SCALE_KEY, "big".into()).unwrap();
        assert_eq!(Prefs::read(&host).ui_scale, DEFAULT_UI_SCALE);

        host.set_config_value(COLOR_THEME_KEY, "custom:from-elsewhere".into())
            .unwrap();
        assert_eq!(
            Prefs::read(&host).color_theme,
            ThemeId::new("custom:from-elsewhere"),
            "kept as saved, even when this machine has no such theme"
        );
        host.set_config_value(COLOR_THEME_KEY, 3.into()).unwrap();
        assert_eq!(Prefs::read(&host).color_theme, ThemeId::default());
    }

    /// Opens an empty window and hands over the host behind it.
    fn open(dir: &std::path::Path, cx: &mut TestAppContext) -> (QuadrantHost, VisualTestContext) {
        let (_, mut cx) = test_app::open(dir, cx, |_, _| gpui::Empty);
        cx.run_until_parked();
        (cx.update(|_, cx| Backend::global(cx).host()), cx)
    }

    /// Long enough for the host's threads to answer a read that already runs.
    fn let_the_host_answer() {
        std::thread::sleep(Duration::from_millis(50));
    }

    #[gpui::test]
    fn a_setting_changed_during_a_reload_stays_as_it_was_set(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let (host, mut cx) = open(temp.path(), cx);
        let theme = ThemeId::new("custom:from-elsewhere");
        cx.update(|_, cx| Prefs::reload(cx));
        let_the_host_answer();
        cx.update(|_, cx| Prefs::set_color_theme(theme.clone(), cx));

        let shown = Rc::new(RefCell::new(Vec::new()));
        let _watching = cx.update(|_, cx| {
            let shown = shown.clone();
            cx.observe_global::<Prefs>(move |cx| {
                shown
                    .borrow_mut()
                    .push(Prefs::global(cx).color_theme.clone())
            })
        });
        test_app::wait_for(&mut cx, "the setting to be saved", |_| {
            Prefs::read(&host).color_theme == theme
        });
        let_the_host_answer();
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| Prefs::global(cx).color_theme.clone()),
            theme
        );
        assert!(
            shown.borrow().iter().all(|each| *each == theme),
            "the older answer showed: {:?}",
            shown.borrow()
        );
    }

    #[gpui::test(iterations = 20)]
    fn the_newest_of_overlapping_reloads_shows(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let (host, mut cx) = open(temp.path(), cx);
        for round in [false, true, false] {
            host.set_config_value(CLIP_ICONS_KEY, round.into()).unwrap();
            cx.update(|_, cx| Prefs::reload(cx));
            let_the_host_answer();
        }
        test_app::wait_for(&mut cx, "the newest setting", |cx| {
            !cx.update(|_, cx| Prefs::global(cx).clip_icons)
        });
        let_the_host_answer();
        cx.run_until_parked();
        assert!(!cx.update(|_, cx| Prefs::global(cx).clip_icons));
    }
}
