//! The font logs are written in: the system's monospace one, or the one the
//! user picked.
//!
//! gpui draws a family it doesn't know in whichever of a few proportional ones
//! it finds, so only a family that is here is handed to it. What the system
//! wants is asked for once, in the background ([`find`]).

use gpui::{App, Font, FontFallbacks, FontFeatures, Global, SharedString, Styled, font};

use super::first_installed;
use crate::theme;

/// Families to try when the system names none, or one that isn't here.
#[cfg(target_os = "windows")]
const USUAL: &[&str] = &["Cascadia Mono", "Consolas", "Courier New"];
#[cfg(target_os = "macos")]
const USUAL: &[&str] = &["SF Mono", "Menlo", "Monaco"];
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const USUAL: &[&str] = &[
    "DejaVu Sans Mono",
    "Noto Sans Mono",
    "Liberation Mono",
    "Adwaita Mono",
    "Hack",
    "Ubuntu Mono",
    "Source Code Pro",
    "FreeMono",
];

/// Changes with what logs are written in.
pub struct LogFont {
    /// The system's, once it is known.
    system: Option<SharedString>,
    /// What the user picked, which may not be installed.
    chosen: Option<String>,
    /// What to draw with. `None` when there is no monospace font at all.
    font: Option<Font>,
}

impl Global for LogFont {}

impl LogFont {
    fn change(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let mut log = cx.try_global::<Self>().map_or(
            Self {
                system: None,
                chosen: None,
                font: None,
            },
            |log| Self {
                system: log.system.clone(),
                chosen: log.chosen.clone(),
                font: None,
            },
        );
        change(&mut log);
        let is_here =
            |family: &&String| first_installed(std::slice::from_ref(*family), cx).is_some();
        let chosen = log.chosen.as_ref().filter(is_here);
        let family = chosen.map(SharedString::from).or(log.system.clone());
        log.font = family.map(|family| Font {
            // Letters drawn as one can't be selected one by one.
            features: FontFeatures::disable_ligatures(),
            // Rather than in the app's font, which is of another width.
            fallbacks: log
                .system
                .as_ref()
                .map(|system| FontFallbacks::from_fonts(vec![system.to_string()])),
            ..font(family)
        });
        cx.set_global(log);
        cx.refresh_windows();
    }
}

/// Writes logs in `family`, or in the system's font again. While `family` isn't
/// installed they are in the system's too.
pub fn choose(family: Option<String>, cx: &mut App) {
    LogFont::change(cx, |log| log.chosen = family);
}

/// The system's monospace family, once it is known.
pub fn system(cx: &App) -> Option<SharedString> {
    cx.try_global::<LogFont>()?.system.clone()
}

/// Has `element` and what is in it written in the font of logs.
pub fn in_log_font<E: Styled>(element: E, cx: &App) -> E {
    match cx.try_global::<LogFont>().and_then(|log| log.font.clone()) {
        Some(font) => element.font(font),
        None => element.font_family(theme::text_family()),
    }
}

/// Finds the system's monospace font in the background and writes logs in it
/// from then on.
pub fn find(cx: &mut App) {
    let executor = cx.background_executor().clone();
    let wanted = executor.clone().spawn(async move {
        let wanted = asked(executor).await;
        let usual = USUAL.iter().map(ToString::to_string);
        wanted.into_iter().chain(usual).collect::<Vec<_>>()
    });
    cx.spawn(async move |cx| {
        let wanted = wanted.await;
        cx.update(|cx| {
            let system = first_installed(&wanted, cx).map(SharedString::from);
            if system.is_none() {
                log::warn!("No monospace font found for logs");
            }
            LogFont::change(cx, |log| log.system = system);
        });
    })
    .detach();
}

/// The families the system names, the best one first.
#[cfg(any(target_os = "windows", target_os = "macos"))]
async fn asked(_: gpui::BackgroundExecutor) -> Vec<String> {
    Vec::new()
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
async fn asked(executor: gpui::BackgroundExecutor) -> Vec<String> {
    let late = executor.timer(std::time::Duration::from_secs(2));
    let desktop = std::pin::pin!(linux::desktop());
    let mut wanted = match futures::future::select(desktop, late).await {
        futures::future::Either::Left((families, _)) => families,
        futures::future::Either::Right(_) => Vec::new(),
    };
    wanted.extend(linux::fontconfig());
    wanted
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod linux {
    use zbus::zvariant::OwnedValue;

    /// What Plasma uses while the user has picked no other.
    const PLASMA: &str = "Hack";

    /// The fixed-width font set in Plasma or GNOME. The settings portal has
    /// both, inside a sandbox too.
    pub async fn desktop() -> Vec<String> {
        let is_plasma = std::env::var("XDG_CURRENT_DESKTOP")
            .is_ok_and(|names| names.split(':').any(|name| name == "KDE"));
        if is_plasma {
            let font = setting("org.kde.kdeglobals.General", "fixed").await;
            return vec![font.map_or_else(|| PLASMA.into(), |font| of_qt(&font))];
        }
        let font = setting("org.gnome.desktop.interface", "monospace-font-name").await;
        font.map(|font| of_pango(&font)).unwrap_or_default()
    }

    async fn setting(group: &str, key: &str) -> Option<String> {
        let ask = async {
            let answer = zbus::Connection::session()
                .await?
                .call_method(
                    Some("org.freedesktop.portal.Desktop"),
                    "/org/freedesktop/portal/desktop",
                    Some("org.freedesktop.portal.Settings"),
                    "ReadOne",
                    &(group, key),
                )
                .await?;
            let value: OwnedValue = answer.body().deserialize()?;
            zbus::Result::Ok(String::try_from(value)?)
        };
        ask.await
            .inspect_err(|error| log::debug!("The desktop names no {key} font: {error}"))
            .ok()
    }

    /// The family of a font as Qt writes one: `Hack,10,-1,5,400,0,…`.
    pub fn of_qt(font: &str) -> String {
        font.split(',').next().unwrap_or_default().trim().into()
    }

    /// The families of a font as Pango writes one: `Source Code Pro Medium 11`.
    /// Whether its last words are a style isn't said, so it is with them first.
    pub fn of_pango(font: &str) -> Vec<String> {
        const STYLES: &[&str] = &[
            "thin",
            "light",
            "book",
            "regular",
            "normal",
            "medium",
            "bold",
            "heavy",
            "black",
            "roman",
            "italic",
            "oblique",
            "condensed",
            "expanded",
        ];
        let font = font.trim();
        let mut family = match font.rsplit_once(' ') {
            Some((family, size)) if size.starts_with(|it: char| it.is_ascii_digit()) => family,
            _ => font,
        }
        .trim();
        let mut families = vec![family.to_string()];
        while let Some((rest, style)) = family.rsplit_once(' ') {
            let style = style.to_lowercase();
            if !STYLES.iter().any(|known| style.ends_with(known)) {
                break;
            }
            family = rest.trim();
            families.push(family.into());
        }
        families
    }

    /// What fontconfig answers for "monospace".
    pub fn fontconfig() -> Option<String> {
        let answer = std::process::Command::new("fc-match")
            .args(["--format", "%{family[0]}", "monospace"])
            .stdin(std::process::Stdio::null())
            .output()
            .inspect_err(|error| log::debug!("fontconfig can't be asked: {error}"))
            .ok()?;
        let family = String::from_utf8(answer.stdout).ok()?.trim().to_string();
        (answer.status.success() && !family.is_empty()).then_some(family)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{IntoElement as _, div};

    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_desktops_font_is_read_as_a_family() {
        let qt = "FiraCode Nerd Font Mono,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1,,0,0";
        assert_eq!(linux::of_qt(qt), "FiraCode Nerd Font Mono");
        assert_eq!(linux::of_qt("Hack"), "Hack");
        assert_eq!(linux::of_pango("Adwaita Mono 11"), ["Adwaita Mono"]);
        assert_eq!(linux::of_pango("FiraCode Mono  10.5"), ["FiraCode Mono"]);
        assert_eq!(linux::of_pango("Ubuntu Mono"), ["Ubuntu Mono"]);
        assert_eq!(
            linux::of_pango("Source Code Pro Semi-Bold Italic 10"),
            [
                "Source Code Pro Semi-Bold Italic",
                "Source Code Pro Semi-Bold",
                "Source Code Pro"
            ]
        );
    }

    /// The families this computer has, of which a test may need some.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_log_is_in_a_font_that_is_here() {
        let cx = crate::test_app::with_real_text();
        cx.update(|cx| {
            super::super::load_inter(cx);
            let family = |cx: &App| {
                let mut element = in_log_font(div(), cx);
                element.style().text.font_family.clone().unwrap()
            };
            assert_eq!(family(cx), theme::text_family(), "nothing is known yet");

            LogFont::change(cx, |log| log.system = Some("Inter".into()));
            assert_eq!(family(cx), "Inter");
            choose(Some("No Such Mono".into()), cx);
            assert_eq!(family(cx), "Inter", "it was uninstalled");

            let usual: Vec<_> = USUAL.iter().map(ToString::to_string).collect();
            if let Some(mono) = first_installed(&usual, cx) {
                choose(Some(mono.into()), cx);
                assert_eq!(family(cx), mono);
                let i = cx.text_system().resolve_font(&font(mono));
                let width = |char| cx.text_system().advance(i, gpui::px(10.), char).unwrap();
                assert_eq!(width('i').width, width('W').width);
            }
            choose(None, cx);
            assert_eq!(family(cx), "Inter");
            let _ = div().into_any_element();
        });
    }
}
