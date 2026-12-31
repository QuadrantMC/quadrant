//! Which fonts Quadrant is written in: the app's, and that of the logs where
//! they can be seen.

use gpui::{
    App, AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Window, prelude::FluentBuilder as _,
};
use gpui_component::v_flex;

use super::setting;
use crate::{
    color_theme::Themes,
    fonts,
    i18n::{t, t_with},
    prefs::Prefs,
    widgets::{self, Choice, Picker},
};

type Family = Option<String>;

pub struct Fonts {
    /// Every family there is, once they are listed.
    families: Option<Vec<String>>,
    font: Picker<Family>,
    #[cfg(feature = "launcher")]
    log_font: Picker<Family>,
}

impl Fonts {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_global_in::<Prefs>(window, Self::offer).detach();
        cx.observe_global_in::<Themes>(window, Self::offer).detach();
        #[cfg(feature = "launcher")]
        {
            cx.observe_global_in::<fonts::LogFont>(window, Self::offer)
                .detach();
            crate::launcher::observe(cx, |_: &mut Self, cx| cx.notify());
        }

        let text = cx.text_system().clone();
        let families = cx.background_spawn(async move { fonts::families(&text) });
        cx.spawn_in(window, async move |this, cx| {
            let families = families.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.families = Some(families);
                this.offer(window, cx);
            });
        })
        .detach();

        let mut picker =
            |save: fn(Family, &mut App)| Picker::searchable(Vec::new(), &None, save, window, cx);
        let mut this = Self {
            families: None,
            font: picker(Prefs::set_font),
            #[cfg(feature = "launcher")]
            log_font: picker(Prefs::set_log_font),
        };
        this.offer(window, cx);
        this
    }

    /// Has the next key press go to the picker of the app's font.
    #[cfg(feature = "screenshot")]
    pub fn preview_font(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.font.focus(window, cx);
    }

    #[cfg(all(feature = "launcher", feature = "screenshot"))]
    pub fn preview_log_font(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.log_font.focus(window, cx);
    }

    /// Lists what can be chosen, with what is chosen shown.
    fn offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prefs = Prefs::global(cx).clone();
        let of_theme = Themes::global(cx)
            .resolve(&prefs.color_theme)
            .look
            .fonts
            .text;
        let of_theme = fonts::load(of_theme, cx).name().map(SharedString::from);
        let first = named("fontOfTheme", "fontOfThemeNamed", of_theme);
        let choices = self.choices(first, &prefs.font);
        self.font.offer(choices, &prefs.font, window, cx);
        #[cfg(feature = "launcher")]
        {
            let system = fonts::system_log_font(cx);
            let first = named("logFontSystem", "logFontSystemNamed", system);
            let choices = self.choices(first, &prefs.log_font);
            self.log_font.offer(choices, &prefs.log_font, window, cx);
        }
        cx.notify();
    }

    /// Says so when the `chosen` font can't write the language in use. The list
    /// says it of one that isn't installed.
    fn lacking(&self, chosen: &Family, cx: &App) -> Option<SharedString> {
        let font = chosen.as_ref()?;
        let is_installed = self.families.as_ref()?.contains(font);
        let locale = Prefs::global(cx).locale;
        (is_installed && fonts::lacks_letters(font, locale, cx))
            .then(|| t_with("fontLacksLetters", &[("font", font)]))
    }

    /// `first`, which stands for no choice, then every family. A `chosen` one
    /// that isn't installed stays in the list.
    fn choices(&self, first: SharedString, chosen: &Family) -> Vec<Choice<Family>> {
        let of = |family: &String| Choice::new(family.clone(), Some(family.clone()));
        let families = self.families.as_deref();
        let is_listed = |family: &&String| families.is_some_and(|all| all.contains(family));
        let missing = chosen.as_ref().filter(|family| !is_listed(family));
        // Before they are listed, nobody knows whether it is missing.
        let missing = missing.map(|family| match families {
            Some(_) => of(family).noted("fontMissing"),
            None => of(family),
        });
        std::iter::once(Choice::new(first, None))
            .chain(missing)
            .chain(families.unwrap_or_default().iter().map(of))
            .collect()
    }
}

/// The name of a choice that stands for a font which may have a name itself.
fn named(key: &'static str, with_font: &'static str, font: Option<SharedString>) -> SharedString {
    match font {
        Some(font) => t_with(with_font, &[("font", &font)]),
        None => t(key),
    }
}

impl Render for Fonts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = Prefs::global(cx);
        let field = |name: &'static str, picker: &Picker<Family>, chosen| {
            v_flex()
                .gap_2()
                .child(picker.field().debug_selector(move || name.into()))
                .children(self.lacking(chosen, cx).map(widgets::hint))
        };
        let font = field("font", &self.font, &prefs.font);
        v_flex().child(setting(t("font"), font)).map(|this| {
            #[cfg(feature = "launcher")]
            if crate::launcher::is_shown(cx) {
                let font = field("log-font", &self.log_font, &prefs.log_font);
                return this.child(setting(t("logFont"), font));
            }
            this
        })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::test_app;

    fn titles(choices: Vec<Choice<Family>>) -> Vec<String> {
        use gpui_component::select::SelectItem as _;
        let titles = choices.iter().map(|choice| choice.title().to_string());
        titles.collect()
    }

    #[gpui::test]
    fn a_font_that_was_uninstalled_stays_in_the_list(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (fonts, mut cx) = test_app::open(dir.path(), cx, Fonts::new);
        let list = |families: Option<&[&str]>, chosen: Option<&str>, cx: &mut VisualTestContext| {
            let families = families.map(|all| all.iter().map(ToString::to_string).collect());
            fonts.update(cx, |fonts, _| {
                fonts.families = families;
                titles(fonts.choices("First".into(), &chosen.map(Into::into)))
            })
        };
        assert_eq!(list(Some(&["A", "B"]), None, &mut cx), ["First", "A", "B"]);
        let here = list(Some(&["A", "B"]), Some("B"), &mut cx);
        assert_eq!(here, ["First", "A", "B"]);
        let gone = list(Some(&["A"]), Some("B"), &mut cx);
        assert_eq!(gone, ["First", "B (not installed)", "A"]);
        assert_eq!(list(None, Some("B"), &mut cx), ["First", "B"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_font_without_letters_says_so() {
        let mut cx = test_app::with_real_text();
        let dir = tempfile::tempdir().unwrap();
        let (fonts, mut cx) = test_app::open(dir.path(), &mut cx, Fonts::new);
        let mut says = |listed: Option<&[&str]>, chosen: Option<&str>| {
            let listed = listed.map(|all| all.iter().map(ToString::to_string).collect());
            fonts.update(&mut cx, |fonts, cx| {
                fonts.families = listed;
                let hint = fonts.lacking(&chosen.map(Into::into), cx);
                hint.map(|hint| hint.to_string())
            })
        };
        let all: &[&str] = &["Inter", "Only Symbols"];
        assert_eq!(says(Some(all), None), None);
        assert_eq!(says(Some(all), Some("Inter")), None);
        let hint = says(Some(all), Some("Only Symbols")).expect("a hint");
        assert!(hint.starts_with("Only Symbols lacks"), "{hint}");
        // The list says it of that one.
        assert_eq!(says(Some(all), Some("Gone")), None);
        assert_eq!(says(None, Some("Only Symbols")), None);
    }

    #[gpui::test]
    fn a_font_is_searched_for_and_picked(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (fonts, mut cx) = test_app::open(dir.path(), cx, Fonts::new);
        test_app::wait_for(&mut cx, "the families", |cx| {
            fonts.read_with(cx, |fonts, _| fonts.families.is_some())
        });
        fonts.update_in(&mut cx, |fonts, window, cx| {
            fonts.families = Some(vec!["Comic Neue".into(), "Inter".into()]);
            fonts.offer(window, cx);
        });
        test_app::click(&mut cx, "font");
        cx.simulate_input("comic");
        cx.simulate_keystrokes("enter");
        let chosen = |cx: &mut VisualTestContext| cx.update(|_, cx| Prefs::global(cx).font.clone());
        assert_eq!(chosen(&mut cx).as_deref(), Some("Comic Neue"));
        cx.update(|_, cx| Prefs::set_font(None, cx));
        cx.run_until_parked();
        assert_eq!(
            fonts.read_with(&cx, |fonts, cx| fonts.font.selected(cx).cloned()),
            Some(None)
        );
    }

    #[cfg(feature = "launcher")]
    #[gpui::test]
    fn the_font_of_logs_shows_only_where_there_are_logs(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut without) = test_app::open(dir.path(), cx, Fonts::new);
        without.run_until_parked();
        assert!(without.debug_bounds("font").is_some());
        assert!(without.debug_bounds("log-font").is_none());
    }

    #[cfg(feature = "launcher")]
    #[gpui::test]
    fn the_font_of_logs_can_be_chosen(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open_showing(&["launcher"], dir.path(), cx, Fonts::new);
        cx.run_until_parked();
        assert!(cx.debug_bounds("log-font").is_some());
    }
}
