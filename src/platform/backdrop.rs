//! What shows behind the window while its theme lets anything through: the
//! desktop as it is, or one of the system's materials.

use gpui::{App, Context, Window, WindowBackgroundAppearance};
use gpui_component::{Root, Theme};

use crate::theme::{self, Blur};

/// Gives `window` the backdrop its theme asks for, now and after each change
/// of theme.
pub fn follow_theme(window: &mut Window, cx: &mut Context<Root>) {
    let mut shown = WindowBackgroundAppearance::Opaque;
    let mut follow = move |window: &mut Window, cx: &App| {
        let wanted = appearance(theme::is_see_through(), theme::background().blur);
        if wanted != shown {
            shown = wanted;
            show(wanted, window);
        }
        #[cfg(windows)]
        material::match_mode(window, cx);
        #[cfg(not(windows))]
        let _ = cx;
    };
    follow(window, cx);
    cx.observe_global_in::<Theme>(window, move |_, window, cx| follow(window, cx))
        .detach();
    // GPUI puts the window into the system's mode right after telling of it.
    #[cfg(windows)]
    cx.observe_window_appearance(window, |_, window, cx| {
        cx.spawn_in(window, async move |_, cx| {
            let _ = cx.update(|window, cx| material::match_mode(window, cx));
        })
        .detach();
    })
    .detach();
}

/// Only Windows has Mica. Elsewhere any material is the system's blur.
fn appearance(see_through: bool, blur: Blur) -> WindowBackgroundAppearance {
    match blur {
        _ if !see_through => WindowBackgroundAppearance::Opaque,
        Blur::None => WindowBackgroundAppearance::Transparent,
        Blur::Mica if cfg!(windows) => WindowBackgroundAppearance::MicaBackdrop,
        Blur::MicaAlt if cfg!(windows) => WindowBackgroundAppearance::MicaAltBackdrop,
        Blur::Mica | Blur::MicaAlt | Blur::Acrylic => WindowBackgroundAppearance::Blurred,
    }
}

#[cfg(not(windows))]
fn show(wanted: WindowBackgroundAppearance, window: &Window) {
    window.set_background_appearance(wanted);
}

#[cfg(windows)]
fn show(wanted: WindowBackgroundAppearance, window: &Window) {
    // GPUI sets Mica and the other backdrops through two different calls, and
    // neither takes back what the other did.
    window.set_background_appearance(WindowBackgroundAppearance::Opaque);
    let has_mica = material::clear_mica(window);
    window.set_background_appearance(if is_mica(wanted) && !has_mica {
        WindowBackgroundAppearance::Blurred
    } else {
        wanted
    });
}

#[cfg(windows)]
fn is_mica(appearance: WindowBackgroundAppearance) -> bool {
    matches!(
        appearance,
        WindowBackgroundAppearance::MicaBackdrop | WindowBackgroundAppearance::MicaAltBackdrop
    )
}

#[cfg(windows)]
mod material {
    use gpui::{App, Window, WindowAppearance};
    use gpui_component::Theme;
    use windows::{
        Win32::Graphics::Dwm::{
            DWMSBT_NONE, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
            DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
        },
        core::BOOL,
    };

    use crate::theme::{self, Blur};

    /// Whether this Windows has Mica to clear: 11 22H2 and later do.
    pub fn clear_mica(window: &Window) -> bool {
        set(window, DWMWA_SYSTEMBACKDROP_TYPE, &DWMSBT_NONE)
    }

    /// Mica is light or dark as the window is, which follows the system and
    /// not the theme unless told to.
    pub fn match_mode(window: &Window, cx: &App) {
        let mica = theme::is_see_through()
            && matches!(theme::background().blur, Blur::Mica | Blur::MicaAlt);
        let dark = if mica {
            Theme::global(cx).mode.is_dark()
        } else {
            matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            )
        };
        set(window, DWMWA_USE_IMMERSIVE_DARK_MODE, &BOOL::from(dark));
    }

    fn set<T>(window: &Window, attribute: DWMWINDOWATTRIBUTE, value: &T) -> bool {
        let Some(hwnd) = crate::platform::hwnd(window) else {
            return false;
        };
        let size = size_of::<T>() as u32;
        unsafe { DwmSetWindowAttribute(hwnd, attribute, std::ptr::from_ref(value).cast(), size) }
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_gets_a_material_only_where_it_shows() {
        for blur in [Blur::None, Blur::Mica, Blur::MicaAlt, Blur::Acrylic] {
            assert_eq!(appearance(false, blur), WindowBackgroundAppearance::Opaque);
        }
        assert_eq!(
            appearance(true, Blur::None),
            WindowBackgroundAppearance::Transparent
        );
        assert_eq!(
            appearance(true, Blur::Acrylic),
            WindowBackgroundAppearance::Blurred
        );
        let mica = if cfg!(windows) {
            WindowBackgroundAppearance::MicaBackdrop
        } else {
            WindowBackgroundAppearance::Blurred
        };
        assert_eq!(appearance(true, Blur::Mica), mica);
    }
}
