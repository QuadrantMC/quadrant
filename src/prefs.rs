//! The settings that change how the whole window looks: the language, the
//! UI scale, the color theme, the fonts, round or rounded-square mod icons and
//! the OS title bar.
//!
//! [`Prefs`] is a gpui global read from the config before the window opens.
//! Setters apply a change at once and save it in the background; a reload
//! re-reads the config after the settings page or settings sync changed it.
//! Views that keep a string or a shape across frames observe the global.

use anyhow::Result;
use gpui::{App, Global, SharedString, Task};
use quadrant_core::settings::{self, Setting, SettingValue, Values};
use quadrant_host::QuadrantHost;

use crate::{
    backend::Backend,
    color_theme::{ThemeId, Themes},
    events::{HostEvents, SettingsChanged},
    fonts,
    i18n::{self, Locale},
    platform::backdrop,
    theme,
};

/// The UI scale, in percent of the 16.8px root font size.
pub const DEFAULT_UI_SCALE: u32 = 100;
pub const MIN_UI_SCALE: u32 = 50;
pub const MAX_UI_SCALE: u32 = 200;
pub const UI_SCALE_STEP: u32 = 10;

/// What stands in for a detail that streamer mode hides. Always as long, so it
/// doesn't tell how long the detail is.
const HIDDEN: &str = "••••••";

/// A saved UI scale made valid: anything but a finite number is the default;
/// numbers are rounded into range.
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
    /// The one strings are shown in.
    pub locale: Locale,
    /// The one that was chosen. `None` follows the system.
    pub chosen_locale: Option<Locale>,
    /// Percent, within [`MIN_UI_SCALE`]..=[`MAX_UI_SCALE`].
    pub ui_scale: u32,
    /// Round mod icons; rounded squares when off.
    pub clip_icons: bool,
    /// The OS draws the title bar and window buttons.
    pub native_decorations: bool,
    /// Who the account and its modpacks' members are stays off the screen.
    pub streamer_mode: bool,
    /// The kinds of a modpack's content that are folded, by their folders.
    pub folded_content: Vec<String>,
    /// As saved, which may name a theme this machine doesn't have.
    pub color_theme: ThemeId,
    /// The family in place of the theme's, as saved: it may not be installed.
    pub font: Option<String>,
    /// The family of logs, as saved. `None` is the system's monospace one.
    #[cfg(feature = "launcher")]
    pub log_font: Option<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self::among(&Values::new())
    }
}

impl Global for Prefs {}

impl Prefs {
    pub fn read(host: &QuadrantHost) -> Self {
        Self::among(&host.config_values().unwrap_or_default())
    }

    fn among(values: &Values) -> Self {
        let chosen = settings::LOCALE.read(values);
        Self {
            locale: Locale::parse(chosen.as_deref()),
            chosen_locale: chosen.map(|code| Locale::parse(Some(&code))),
            ui_scale: clamp_ui_scale(settings::UI_SCALE.read(values).as_f64()),
            clip_icons: settings::CLIP_ICONS.read(values),
            native_decorations: settings::NATIVE_DECORATIONS.read(values),
            streamer_mode: settings::STREAMER_MODE.read(values),
            folded_content: settings::FOLDED_CONTENT.read(values),
            color_theme: settings::COLOR_THEME
                .read(values)
                .map_or_else(ThemeId::default, ThemeId::new),
            font: settings::FONT.read(values),
            #[cfg(feature = "launcher")]
            log_font: settings::LOG_FONT.read(values),
        }
    }

    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// `private`, or dots in its place in streamer mode. For everything on
    /// screen that tells who someone's Quadrant ID belongs to.
    pub fn hide(private: &str, cx: &App) -> SharedString {
        if Self::global(cx).streamer_mode {
            HIDDEN.into()
        } else {
            private.to_string().into()
        }
    }

    /// Applies `self` and keeps following settings sync. Before the window
    /// opens, so it opens in the right language, scale and decorations.
    pub fn install(self, cx: &mut App) {
        self.apply(cx);
        cx.subscribe(&HostEvents::global(cx), |_, _: &SettingsChanged, cx| {
            Self::reload(cx)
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
        self.show_look(cx);
        #[cfg(feature = "launcher")]
        if old.as_ref().map(|old| &old.log_font) != Some(&self.log_font) {
            fonts::choose_log_font(self.log_font.clone(), cx);
        }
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

    /// Switches to the color theme as [`Themes`] has it now, in the chosen font,
    /// unless it shows already; a rescan can change a theme's colors without
    /// changing its id.
    pub fn show_look(&self, cx: &mut App) {
        let wanted = Themes::global(cx).resolve(&self.color_theme);
        let (mut look, mode) = (wanted.look, wanted.mode);
        let chosen = self.font.as_ref();
        if let Some(font) = chosen.and_then(|family| fonts::chosen(family, cx)) {
            (look.fonts.text, look.fonts.heading) = (font, font);
        }
        for set in [&mut look.fonts.text, &mut look.fonts.heading] {
            *set = fonts::load(set, cx);
        }
        look.background = look.background.on_a_system(backdrop::has_mica());
        if *theme::look() != look || gpui_component::Theme::global(cx).mode != mode {
            theme::set_look(look, mode, cx);
        }
    }

    /// Re-reads the config, after something other than these setters
    /// changed it.
    pub fn reload(cx: &mut App) {
        cx.default_global::<Exchange>().stale = true;
        run_exchange(cx);
    }

    /// Shows `chosen`, or the system's language again.
    pub fn set_locale(chosen: Option<Locale>, cx: &mut App) {
        Self {
            locale: chosen.unwrap_or_else(|| Locale::parse(None)),
            chosen_locale: chosen,
            ..Self::global(cx).clone()
        }
        .apply(cx);
        save(
            cx,
            &settings::LOCALE,
            chosen.map(|locale| locale.code().to_string()),
        );
    }

    /// Folds the content that is in `folder` on the page of every modpack, or
    /// unfolds it.
    pub fn fold_content(folder: &str, folded: bool, cx: &mut App) {
        let mut prefs = Self::global(cx).clone();
        prefs.folded_content.retain(|it| it != folder);
        if folded {
            prefs.folded_content.push(folder.to_string());
        }
        let saved = prefs.folded_content.clone();
        prefs.apply(cx);
        save(cx, &settings::FOLDED_CONTENT, saved);
    }

    /// Clamps, applies and saves the UI scale.
    pub fn set_ui_scale(scale: i64, cx: &mut App) {
        let ui_scale = clamp_ui_scale(Some(scale as f64));
        Self {
            ui_scale,
            ..Self::global(cx).clone()
        }
        .apply(cx);
        save(cx, &settings::UI_SCALE, ui_scale.into());
    }

    pub fn set_color_theme(color_theme: ThemeId, cx: &mut App) {
        let saved = color_theme.as_str().to_string();
        Self {
            color_theme,
            ..Self::global(cx).clone()
        }
        .apply(cx);
        save(cx, &settings::COLOR_THEME, Some(saved));
    }

    /// Writes the app in `font`, or in the theme's fonts again.
    pub fn set_font(font: Option<String>, cx: &mut App) {
        Self {
            font: font.clone(),
            ..Self::global(cx).clone()
        }
        .apply(cx);
        save(cx, &settings::FONT, font);
    }

    /// Writes logs in `font`, or in the system's monospace one again.
    #[cfg(feature = "launcher")]
    pub fn set_log_font(font: Option<String>, cx: &mut App) {
        Self {
            log_font: font.clone(),
            ..Self::global(cx).clone()
        }
        .apply(cx);
        save(cx, &settings::LOG_FONT, font);
    }

    /// One [`UI_SCALE_STEP`] up for a positive `direction`, down for a
    /// negative one.
    pub fn zoom(direction: i64, cx: &mut App) {
        let scale = i64::from(Self::global(cx).ui_scale);
        Self::set_ui_scale(scale + direction * i64::from(UI_SCALE_STEP), cx);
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

/// Writes a setting, or takes it out.
type Save = Box<dyn FnOnce(&mut Values) + Send>;

/// What the config and the window still have to tell each other. One request
/// runs at a time, so a burst of zoom steps can't be saved out of order, and
/// an answer that something newer overtook is asked for again instead of
/// shown.
#[derive(Default)]
struct Exchange {
    /// Settings waiting to be written.
    unsaved: Vec<Save>,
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

fn save<T: SettingValue + Send>(cx: &mut App, setting: &'static Setting<T>, value: T) {
    let unsaved = &mut cx.default_global::<Exchange>().unsaved;
    unsaved.push(Box::new(move |values| setting.write(values, value)));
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
        if let Err(error) = host.change_settings(|values| {
            for save in unsaved {
                save(values);
            }
        }) {
            log::warn!("Failed to save a setting: {error:#}");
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
        assert_eq!(Prefs::read(&host), Prefs::default());

        host.set_config_value("locale", "uk".into()).unwrap();
        host.set_config_value("uiScale", 130.into()).unwrap();
        host.set_config_value("clipIcons", false.into()).unwrap();
        host.set_config_value("streamerMode", true.into()).unwrap();
        host.set_config_value("nativeDecorations", true.into())
            .unwrap();
        host.set_config_value("foldedContent", vec!["mods"].into())
            .unwrap();
        host.set_config_value("font", "Comic Neue".into()).unwrap();
        #[cfg(feature = "launcher")]
        host.set_config_value("logFont", "Hack".into()).unwrap();
        let uk = Locale::named("uk");
        assert_eq!(
            Prefs::read(&host),
            Prefs {
                locale: uk,
                chosen_locale: Some(uk),
                ui_scale: 130,
                clip_icons: false,
                native_decorations: true,
                streamer_mode: true,
                folded_content: vec!["mods".into()],
                color_theme: ThemeId::default(),
                font: Some("Comic Neue".into()),
                #[cfg(feature = "launcher")]
                log_font: Some("Hack".into()),
            }
        );
        host.set_config_value("uiScale", "big".into()).unwrap();
        assert_eq!(Prefs::read(&host).ui_scale, DEFAULT_UI_SCALE);

        host.set_config_value("colorTheme", "custom:from-elsewhere".into())
            .unwrap();
        assert_eq!(
            Prefs::read(&host).color_theme,
            ThemeId::new("custom:from-elsewhere"),
            "kept as saved, even when this machine has no such theme"
        );
        host.set_config_value("colorTheme", 3.into()).unwrap();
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

    #[gpui::test]
    fn picking_a_theme_changes_the_fonts_everywhere(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let (_, mut cx) = open(temp.path(), cx);
        let mut families = |theme: &str| {
            cx.update(|_, cx| {
                Prefs::set_color_theme(ThemeId::new(theme.to_string()), cx);
                let widgets = gpui_component::Theme::global(cx).font_family.clone();
                assert_eq!(widgets, theme::text_family());
                theme::look().fonts
            })
        };
        let launcher = families("launcher");
        assert_ne!(launcher, theme::Fonts::QUADRANT);
        assert_eq!(families("quadrant"), theme::Fonts::QUADRANT);
        assert_eq!(families("launcher"), launcher);
    }

    #[gpui::test]
    fn the_systems_language_is_saved_as_no_choice(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let (host, mut cx) = open(temp.path(), cx);
        for chosen in [Some(Locale::parse(None)), None] {
            cx.update(|_, cx| Prefs::set_locale(chosen, cx));
            test_app::wait_for(&mut cx, "the language to be saved", |_| {
                Prefs::read(&host).chosen_locale == chosen
            });
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_chosen_font_is_in_place_of_every_themes() {
        let mut cx = test_app::with_real_text();
        let temp = tempfile::tempdir().unwrap();
        let (host, mut cx) = open(temp.path(), &mut cx);
        let families = |theme: &str, cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                Prefs::set_color_theme(ThemeId::new(theme.to_string()), cx);
                let fonts = theme::look().fonts;
                assert_eq!(
                    gpui_component::Theme::global(cx).font_family,
                    fonts.text.family()
                );
                (fonts.text.family(), fonts.heading.family())
            })
        };
        let launcher = families("launcher", &mut cx);
        assert_ne!(launcher.0, "Inter");
        let choose = |font: Option<&str>, cx: &mut VisualTestContext| {
            cx.update(|_, cx| Prefs::set_font(font.map(Into::into), cx));
        };

        choose(Some("Inter"), &mut cx);
        for theme in ["quadrant", "launcher"] {
            assert_eq!(families(theme, &mut cx), ("Inter", "Inter"), "{theme}");
        }

        choose(Some("No Such Font"), &mut cx);
        assert_eq!(
            families("launcher", &mut cx),
            launcher,
            "it isn't installed"
        );
        test_app::wait_for(&mut cx, "the font to be saved", |_| {
            Prefs::read(&host).font.as_deref() == Some("No Such Font")
        });

        choose(None, &mut cx);
        assert_eq!(families("launcher", &mut cx), launcher);
        test_app::wait_for(&mut cx, "the font to be forgotten", |_| {
            Prefs::read(&host).font.is_none()
        });
    }

    #[gpui::test(iterations = 20)]
    fn the_newest_of_overlapping_reloads_shows(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let (host, mut cx) = open(temp.path(), cx);
        for round in [false, true, false] {
            host.set_config_value("clipIcons", round.into()).unwrap();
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
