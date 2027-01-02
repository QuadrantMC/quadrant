//! Every visual token the app uses, with colors from Tailwind's palette. Views
//! name a role from here and never a raw color.
//!
//! The root font size is 16.8px, and gpui-component's `Root` makes it the
//! window's rem size, so gpui's Tailwind-named helpers (`h_10`, `px_4`,
//! `text_2xl`, ...) measure the same as the Tailwind classes they are named
//! after. A length in `rems(..)`, or [`rem`] when computed, follows the UI
//! scale; one in `px` stays the same at every scale.

use std::{
    sync::{
        PoisonError, RwLock,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use gpui::{App, BoxShadow, Pixels, Rgba, Styled, point, px, rems};
use gpui_component::{Theme, ThemeMode, ThemeToken};

use crate::fonts::{self, FontSet};

/// The root font size at 100% UI scale.
pub const FONT_SIZE: f32 = 16.8;

/// The UI scale in percent, as [`set_ui_scale`] last set it.
static UI_SCALE: AtomicU32 = AtomicU32::new(100);

/// The window's rem: [`FONT_SIZE`] at the UI scale. For lengths that are
/// computed rather than styled; a style takes `rems` as it is.
pub fn rem() -> gpui::Pixels {
    px(FONT_SIZE * UI_SCALE.load(Ordering::Relaxed) as f32 / 100.)
}

/// The current UI scale factor (`1.0` at 100%).
pub fn ui_scale_factor() -> f32 {
    UI_SCALE.load(Ordering::Relaxed) as f32 / 100.
}

/// Scales the whole UI through the root font size, which every rem derives
/// from. gpui-component's `Root` makes the theme's font size the window's rem
/// size.
pub fn set_ui_scale(percent: u32, cx: &mut App) {
    UI_SCALE.store(percent, Ordering::Relaxed);
    Theme::update(cx, size_components);
    cx.refresh_windows();
}

/// Gives gpui-component's own widgets the UI scale and the look's corners.
fn size_components(theme: &mut Theme) {
    theme.font_size = rem();
    theme.radius = rem() * look().corners;
    theme.radius_lg = rem() * 2. * look().corners;
}

/// One color per role the views name. [`QUADRANT`] is built on Tailwind's
/// slate palette; a color theme swaps the whole set at once.
macro_rules! palette {
    ($($(#[doc = $doc:literal])* $field:ident: $value:expr,)*) => {
        #[derive(Clone, Copy, PartialEq, Debug)]
        pub struct Palette {
            $($(#[doc = $doc])* pub $field: Rgba,)*
        }

        impl Palette {
            /// Every field's name, in declaration order.
            pub const FIELDS: &[&str] = &[$(stringify!($field)),*];

            pub fn field(&self, name: &str) -> Option<Rgba> {
                match name {
                    $(stringify!($field) => Some(self.$field),)*
                    _ => None,
                }
            }

            pub fn field_mut(&mut self, name: &str) -> Option<&mut Rgba> {
                match name {
                    $(stringify!($field) => Some(&mut self.$field),)*
                    _ => None,
                }
            }
        }

        /// The default theme.
        pub const QUADRANT: Palette = Palette {
            $($field: $value,)*
        };
    };
}

/// `gpui::rgb` as a `const fn`, the same arithmetic.
const fn hex(value: u32) -> Rgba {
    hexa(value << 8 | 0xff)
}

/// `gpui::rgba` as a `const fn`.
const fn hexa(value: u32) -> Rgba {
    let [r, g, b, a] = value.to_be_bytes();
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    }
}

palette! {
    /// slate-900: the window background ([`window_fill`]) and the large
    /// spinner's ring.
    page: hex(0x0f172a),
    /// slate-900: a card on a panel.
    card: hex(0x0f172a),
    /// A line around a card; none here.
    card_border: hexa(0x00000000),
    /// Over the window background, behind the rail and the title bar; none here.
    chrome: hexa(0x00000000),
    /// The same behind the title bar alone, for a theme that sets it apart
    /// from the rail.
    title_bar: hexa(0x00000000),
    /// slate-700: the line between those and the page.
    divider: hex(0x334155),
    /// slate-700: behind the open page's name in the title bar.
    title_fill: hex(0x334155),
    /// A short line under that name; none here.
    title_line: hexa(0x00000000),
    /// slate-800: panels, dialogs and menus.
    surface: hex(0x1e293b),
    /// slate-800: neutral buttons.
    neutral: hex(0x1e293b),
    neutral_hover: hex(0x334155),
    on_neutral: hex(0xf8fafc),
    /// slate-800, and slate-700 for the open page: the rail's buttons.
    rail_button: hex(0x1e293b),
    rail_button_active: hex(0x334155),
    /// A bar at the left edge of the open page's button; none here.
    rail_marker: hexa(0x00000000),
    /// A button that can't be pressed; transparent leaves it its own fill.
    disabled: hexa(0x00000000),
    /// slate-700: inputs, badges, round buttons, rules, and the large
    /// spinner's turning top.
    control: hex(0x334155),
    /// slate-600: hovered controls.
    control_hover: hex(0x475569),
    /// A line inside text fields and pickers; none here.
    field_border: hexa(0x00000000),
    /// slate-50
    text: hex(0xf8fafc),
    /// slate-400
    text_muted: hex(0x94a3b8),
    /// slate-200: badge labels.
    text_badge: hex(0xe2e8f0),
    /// slate-300: unpicked option labels.
    text_soft: hex(0xcbd5e1),
    /// slate-500: hints and secondary labels.
    text_subtle: hex(0x64748b),
    /// slate-600: disabled labels.
    text_disabled: hex(0x475569),
    /// slate-100: a hovered quiet icon button.
    text_bright: hex(0xf1f5f9),
    /// red-400: errors, a favorite's heart, a hovered "Clear all".
    text_danger: hex(0xf87171),
    /// emerald-300: a file the upload panel added to the pack.
    text_success: hex(0x6ee7b7),
    /// slate-50: labels on a colored fill that has no label color of its own,
    /// which a light theme keeps light while its `text` turns dark.
    on_accent: hex(0xf8fafc),
    /// blue-600: a picked option, the filter count.
    primary: hex(0x2563eb),
    primary_hover: hex(0x1d4ed8),
    on_primary: hex(0xf8fafc),
    /// blue-600: the share and update buttons.
    action: hex(0x2563eb),
    action_hover: hex(0x1d4ed8),
    on_action: hex(0xf8fafc),
    /// emerald-600: apply, create, sync, the "search further" arrow.
    positive: hex(0x059669),
    positive_hover: hex(0x047857),
    on_positive: hex(0xf8fafc),
    /// emerald-900: an action already in effect, e.g. "Applied".
    positive_done: hex(0x064e3b),
    on_positive_done: hex(0xf8fafc),
    /// red-700: a hovered delete, a confirmed deletion, a failed search.
    destructive_hover: hex(0xb91c1c),
    /// red-800
    danger_hover: hex(0x991b1b),
    /// Labels on the reds.
    on_danger: hex(0xf8fafc),
    /// red-600: the hovered bell while a notification is unread.
    alert_hover: hex(0xdc2626),
    /// slate-950 at 30%, behind dialogs.
    overlay: hexa(0x0206174d),
    /// slate-900 at 50%: a button on a colored surface, e.g. the snackbar's
    /// clear, and a repeat count on a remembered snackbar.
    scrim: hexa(0x0f172a80),
    /// slate-900 at 70%
    scrim_hover: hexa(0x0f172ab3),
    /// slate-900 at 15%: behind the notifications panel.
    backdrop: hexa(0x0f172a26),
    /// white at 10%: rules between filter sections.
    rule: hexa(0xffffff1a),
    /// white at 5%: a hovered filter option.
    option_hover: hexa(0xffffff0d),
    /// red-900 with red-200 text: a hovered filter chip, which removes it.
    chip_remove: hex(0x7f1d1d),
    chip_remove_text: hex(0xfecaca),
    /// slate-950: a hovered mod card.
    card_hover: hex(0x020617),
    /// amber-300: the icon of a note that something is wrong.
    warning_text: hex(0xfcd34d),
    warning_fill: hexa(0x78350f40),
    /// amber-600: a snackbar that warns, as a held-back sync update.
    caution: hex(0xd97706),
    /// sky-700 and sky-600: the Search button.
    search: hex(0x0369a1),
    search_hover: hex(0x0284c7),
    on_search: hex(0xf8fafc),
    /// slate-600 and emerald-400: the small spinner's ring and its top.
    spinner_ring: hex(0x475569),
    spinner_arc: hex(0x34d399),
    /// emerald-800: a switched-on track.
    switch_on: hex(0x065f46),
    /// emerald-700: a hovered switched-on track.
    switch_on_hover: hex(0x047857),
    /// sky-500 at 20% and sky-300: the Cloud badge.
    cloud_badge_fill: hexa(0x0ea5e933),
    cloud_badge_text: hex(0x7dd3fc),
    /// emerald-500 at 15% and emerald-400: the Synced badge.
    synced_badge_fill: hexa(0x10b98126),
    synced_badge_text: hex(0x34d399),
    /// orange-500 at 20% and orange-400: the CurseForge pill on a mod card.
    curseforge_pill_fill: hexa(0xf9731633),
    curseforge_pill_text: hex(0xfb923c),
    /// emerald-500 at 15% and emerald-400: the Modrinth and Installed pills.
    modrinth_pill_fill: hexa(0x10b98126),
    modrinth_pill_text: hex(0x34d399),
    /// sky-500 at 15% and sky-400: the Uploaded pill on a mod card.
    uploaded_pill_fill: hexa(0x0ea5e926),
    uploaded_pill_text: hex(0x38bdf8),
    /// The rail's hover accents, one per page.
    rail_modpacks: hex(0x34d399),
    rail_current_modpack: hex(0x60a5fa),
    rail_search: hex(0x38bdf8),
    rail_installed_content: hex(0xa78bfa),
    /// rose-400: the friends.
    rail_friends: hex(0xfb7185),
    rail_account: hex(0xfb923c),
    /// slate-400
    rail_settings: hex(0x94a3b8),
}

/// Colors that nothing is drawn in anymore. A theme file made while they were
/// in use may still set them.
pub const RETIRED: &[&str] = &[
    "warning_border",
    "warning_box_fill",
    "warning_box_border",
    "warning_box_text",
];

/// The colors a theme file may leave out: the color, the one it takes the
/// value of when the file sets that, and for a label its fill, since a label
/// chosen for another fill may not show on the file's. One that follows a
/// follower stands after it.
pub const FOLLOWS: &[(&str, &str, &str)] = &[
    ("card", "page", ""),
    ("title_bar", "chrome", ""),
    ("divider", "control", ""),
    ("title_fill", "control", ""),
    ("neutral", "surface", ""),
    ("neutral_hover", "control", ""),
    ("on_neutral", "text", "neutral"),
    ("rail_button", "neutral", ""),
    ("rail_button_active", "neutral_hover", ""),
    ("rail_friends", "rail_account", ""),
    ("rail_settings", "text_muted", ""),
    ("on_primary", "on_accent", "primary"),
    ("action", "primary", ""),
    ("action_hover", "primary_hover", ""),
    ("on_action", "on_primary", "action"),
    ("on_positive", "on_accent", "positive"),
    ("on_positive_done", "on_accent", "positive_done"),
    ("on_danger", "on_accent", "destructive_hover"),
    ("on_search", "on_accent", "search"),
];

/// All a theme decides: its colors, what is behind them, its shapes, its fonts
/// and how it moves.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub palette: Palette,
    pub background: Background,
    /// How round everything is, from 0, square, to 1.
    pub corners: f32,
    /// The line between the page and the rail and title bar.
    pub divider_width: f32,
    /// How wide the light and dark edges are that raise a box off the page, in
    /// pixels.
    pub bevel: f32,
    pub fonts: Fonts,
    pub motion: Motion,
}

impl Look {
    /// The default theme's.
    pub const QUADRANT: Self = Self {
        palette: QUADRANT,
        background: Background::OPAQUE,
        corners: 1.,
        divider_width: 4.,
        bevel: 0.,
        fonts: Fonts::QUADRANT,
        motion: Motion::QUADRANT,
    };
}

/// What a theme writes in.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Fonts {
    pub text: &'static FontSet,
    /// For `widgets::heading`, which minds that it may lack letters.
    pub heading: &'static FontSet,
    /// Whether headings are in capitals.
    pub uppercase: bool,
}

impl Fonts {
    pub const QUADRANT: Self = Self {
        text: &fonts::INTER,
        heading: &fonts::INTER,
        uppercase: false,
    };
}

/// How a theme moves. A time of zero turns its kind of motion off.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Motion {
    /// What a button or a card takes to answer the pointer.
    pub hover: Duration,
    /// What something takes to its new place.
    pub glide: Duration,
    /// What a page takes to come in; smaller things take a share of it.
    pub enter: Duration,
    /// What something takes to go.
    pub leave: Duration,
    /// How far things pass their place before they rest, from 0, not at all,
    /// to 1.
    pub bounce: f32,
    /// How far a page moves as it comes in; smaller things move a share of it.
    pub travel: Pixels,
}

impl Motion {
    pub const QUADRANT: Self = Self {
        hover: Duration::from_millis(120),
        glide: Duration::from_millis(240),
        enter: Duration::from_millis(350),
        leave: Duration::from_millis(200),
        bounce: 0.5,
        travel: px(24.),
    };
}

/// The look views draw with, as [`set_look`] last set it.
/// A reference, not the look itself: views read it for every color they
/// draw, and copying all of it each time would cost more than the read.
static LOOK: RwLock<&'static Look> = RwLock::new(&Look::QUADRANT);

pub fn look() -> &'static Look {
    #[cfg(test)]
    if let Some(look) = tests::LOOK.get() {
        return look;
    }
    *LOOK.read().unwrap_or_else(PoisonError::into_inner)
}

pub fn palette() -> &'static Palette {
    &look().palette
}

/// The font family of everything but headings.
pub fn text_family() -> &'static str {
    look().fonts.text.family()
}

/// What the system does to what shows through a see-through window.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Blur {
    #[default]
    None,
    Mica,
    MicaAlt,
    Acrylic,
}

impl Blur {
    pub const ALL: [Self; 4] = [Self::None, Self::Mica, Self::MicaAlt, Self::Acrylic];

    /// Its name in a theme file.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Mica => "mica",
            Self::MicaAlt => "micaAlt",
            Self::Acrylic => "acrylic",
        }
    }
}

/// How a theme lets the desktop show through the window's background.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Background {
    /// From 0, invisible, to 1, opaque. Only the window's own background
    /// takes it; cards, buttons and text keep their colors.
    pub opacity: f32,
    /// Shows only through a background that isn't opaque.
    pub blur: Blur,
    /// Whether the background is opaque where the system has no Mica, rather
    /// than let the desktop through in another way.
    pub solid_without_mica: bool,
    pub gradient: Option<Gradient>,
}

/// A second color the window's background runs into from `page`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Gradient {
    pub to: Rgba,
    /// In degrees, as CSS counts them: 180 runs from top to bottom.
    pub angle: f32,
}

impl Background {
    /// This on a system that has Mica or, as `has_mica` says, doesn't.
    pub fn on_a_system(self, has_mica: bool) -> Self {
        if self.solid_without_mica && !has_mica {
            Self {
                opacity: 1.,
                blur: Blur::None,
                ..self
            }
        } else {
            self
        }
    }

    pub const OPAQUE: Self = Self {
        opacity: 1.,
        blur: Blur::None,
        solid_without_mica: false,
        gradient: None,
    };
}

pub fn background() -> Background {
    look().background
}

/// The window's own background: the page color at the theme's opacity.
pub fn window_fill() -> Rgba {
    palette().page.opacity(background().opacity)
}

/// [`window_fill`] with the theme's gradient.
fn window_background() -> gpui::Background {
    let Background {
        opacity, gradient, ..
    } = background();
    match gradient {
        None => window_fill().into(),
        Some(Gradient { to, angle }) => gpui::linear_gradient(
            angle,
            gpui::linear_color_stop(window_fill(), 0.),
            gpui::linear_color_stop(to.opacity(opacity), 1.),
        ),
    }
}

/// Whether anything behind the window shows through it.
pub fn is_see_through() -> bool {
    let Background {
        opacity, gradient, ..
    } = background();
    window_fill().a < 1. || gradient.is_some_and(|gradient| gradient.to.a * opacity < 1.)
}

/// The color that hides what is under a whole page; `None` when the
/// background isn't one opaque color, so nothing painted could pass for it.
pub fn page_cover() -> Option<Rgba> {
    (!is_see_through() && background().gradient.is_none()).then(window_fill)
}

/// Switches every window to `look`, with gpui-component's own widgets
/// (selects, inputs, dialogs, scrollbars) in `mode`.
pub fn set_look(look: Look, mode: ThemeMode, cx: &mut App) {
    // Leaked once per switch the user makes; `Prefs` calls this only when
    // the look changes.
    let look = Box::leak(Box::new(look));
    #[cfg(test)]
    tests::LOOK.set(Some(look));
    #[cfg(not(test))]
    {
        *LOOK.write().unwrap_or_else(PoisonError::into_inner) = look;
    }
    Theme::change(mode, None, cx);
    apply_component_theme(cx);
    cx.refresh_windows();
}

/// Corners of `rem` rems, as round as the theme has them.
pub fn radius(rem: f32) -> gpui::Rems {
    rems(rem * look().corners)
}

/// Tailwind's `rounded-4xl`: a panel's or a large card's corners.
pub fn radius_card() -> gpui::Rems {
    radius(2.)
}

/// `rounded-2xl`: a small card's corners.
pub fn radius_tile() -> gpui::Rems {
    radius(1.)
}

/// `rounded-[28px]`: a panel's corners.
pub fn radius_panel() -> gpui::Pixels {
    px(28. * look().corners)
}

/// The corners of buttons, fields and badges: fully round, until the theme
/// makes corners less so.
pub fn radius_pill() -> gpui::Pixels {
    let corners = look().corners;
    if corners < 1. {
        rem() * 1.25 * corners
    } else {
        px(999.)
    }
}

/// `from` with `share` of the way to `to` gone.
pub fn mix(from: Rgba, to: Rgba, share: f32) -> Rgba {
    if share <= 0. {
        return from;
    }
    if share >= 1. {
        return to;
    }
    let mix = |from: f32, to: f32| from + (to - from) * share;
    Rgba {
        r: mix(from.r, to.r),
        g: mix(from.g, to.g),
        b: mix(from.b, to.b),
        a: mix(from.a, to.a),
    }
}

/// A hard line inside a box's edge, all around it when it isn't moved by
/// `offset`. It takes no room, so a theme with one lays out as a theme without.
fn inner_line(color: Rgba, width: f32, offset: (f32, f32)) -> BoxShadow {
    BoxShadow {
        color: color.into(),
        offset: point(px(offset.0), px(offset.1)),
        blur_radius: px(0.),
        spread_radius: px(width),
        inset: true,
    }
}

/// The edges that raise a box by the theme's bevel, light at the top left and
/// dark at the bottom right. As `sunk` goes to 1 they trade places. Empty
/// without a bevel.
pub fn edges(sunk: f32) -> Vec<BoxShadow> {
    const LIGHT: Rgba = hexa(0xffffff29);
    const DARK: Rgba = hexa(0x00000073);
    let bevel = look().bevel;
    if bevel == 0. {
        return Vec::new();
    }
    vec![
        inner_line(mix(LIGHT, DARK, sunk), 0., (bevel, bevel)),
        inner_line(mix(DARK, LIGHT, sunk), 0., (-bevel, -bevel)),
    ]
}

/// `fill` while something presses it, as `share` goes to 1: in a theme with a
/// bevel as dark as the lip below it.
pub fn pressed(fill: Rgba, share: f32) -> Rgba {
    if look().bevel == 0. {
        darker(fill, 0.12 * share)
    } else {
        mix(fill, lip(fill), share)
    }
}

/// Raises a button filled with `fill` by the theme's bevel: with light edges
/// around its face, on a lip. As `sunk` goes to 1 the edges fade and
/// [`pressed`] makes one of face and lip. The lip has its room from a border,
/// so that the label is centered on the face, and is drawn as a shadow, since a
/// `Button` gives its border colors of its own.
pub fn raise<E: Styled>(element: E, fill: Rgba, sunk: f32) -> E {
    let bevel = look().bevel;
    if bevel == 0. {
        return element;
    }
    let height = lip_height();
    let edge = |on_dark: f32, on_light: f32, offset| {
        let strength = on_dark + (on_light - on_dark) * lightness(fill);
        inner_line(hex(0xffffff).alpha(strength * (1. - sunk)), 0., offset)
    };
    element.border_b(px(height)).shadow(vec![
        edge(0.2, 0.6, (bevel, bevel)),
        edge(0.1, 0.4, (-bevel, -bevel - height)),
        inner_line(lip(fill), 0., (0., -height)),
    ])
}

/// How high that is, in pixels: none without a bevel.
pub fn lip_height() -> f32 {
    3. * look().bevel
}

/// What is under a raised button's face. A light fill needs less of a shade.
fn lip(fill: Rgba) -> Rgba {
    darker(fill, 0.28 - 0.1 * lightness(fill))
}

/// Whether `fill` is a dark one, 0, or a light one, 1. Few are between.
fn lightness(fill: Rgba) -> f32 {
    let luminance = 0.2126 * fill.r + 0.7152 * fill.g + 0.0722 * fill.b;
    ((luminance - 0.55) / 0.15).clamp(0., 1.)
}

fn darker(color: Rgba, share: f32) -> Rgba {
    mix(color, hex(0x000000).alpha(color.a), share)
}

/// Fills a card and draws the theme's edges and line inside it.
pub fn card<E: Styled>(element: E) -> E {
    let p = palette();
    let mut lines = edges(0.);
    if p.card_border.a > 0. {
        lines.push(inner_line(p.card_border, 1., (0., 0.)));
    }
    element.bg(p.card).shadow(lines)
}

/// The band across the edge of a box that says what is wrong with it: a step
/// from the box's own color towards the text, whichever that is.
pub fn strip() -> Rgba {
    strip_of(palette())
}

pub fn strip_of(palette: &Palette) -> Rgba {
    palette.text.alpha(0.06)
}

/// Fills a text field or a picker and draws the theme's line inside it.
pub fn field<E: Styled>(element: E) -> E {
    let p = palette();
    let element = element.bg(p.control);
    if p.field_border.a == 0. {
        return element;
    }
    // A border of the field's own would cover part of the line.
    element
        .border_color(p.field_border)
        .shadow(vec![inner_line(p.field_border, 2., (0., 0.))])
}

/// Loads Inter and points gpui-component's theme at the palette.
pub fn install(cx: &mut App) {
    fonts::load_inter(cx);
    Theme::change(ThemeMode::Dark, None, cx);
    apply_component_theme(cx);
}

/// gpui-component's fonts, shapes, motion and colors after ours. `Theme::change`
/// loads its own registered theme, so this follows each change of mode.
fn apply_component_theme(cx: &mut App) {
    let p = palette();
    Theme::update(cx, |theme| {
        theme.font_family = text_family().into();
        size_components(theme);
        theme.shadow = false;
        // What its dialogs come and go by.
        let motion = look().motion;
        theme.motion.duration_normal = motion.enter.mul_f32(0.7);
        theme.motion.distance_short = rems(motion.travel / px(FONT_SIZE) / 3.);
        let colors = &mut theme.colors;
        colors.foreground = p.text.into();
        colors.muted = p.surface.into();
        colors.muted_foreground = p.text_muted.into();
        colors.border = p.control.into();
        colors.input = p.control.into();
        colors.ring = p.control_hover.into();
        colors.popover = p.surface.into();
        colors.popover_foreground = p.text.into();
        colors.list = p.surface.into();
        colors.list_hover = p.control.into();
        colors.list_active = p.control.into();
        colors.accent = p.control.into();
        colors.accent_foreground = p.text.into();
        colors.selection = p.primary.into();
        colors.overlay = p.overlay.into();
        colors.title_bar = p.page.into();
        colors.window_border = p.control.into();
        colors.scrollbar_thumb = p.control_hover.into();
        theme.tokens.background = ThemeToken::new(window_fill().into(), window_background());
    });
}

/// The button colorways.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    /// blue-600: see mods, update.
    Primary,
    /// emerald-600: apply, create, sync.
    Positive,
    /// emerald-900: an action already in effect.
    Done,
    /// slate-800 on a card: export, details.
    Neutral,
    /// slate-800 on a slate-700 bar, where [`Self::Neutral`]'s hover would
    /// melt into the bar: slate-600 on hover.
    #[cfg_attr(not(feature = "launcher"), expect(dead_code))]
    Inset,
    /// slate-800 that turns red-700 on hover: delete.
    Destructive,
    /// red-700: stopping a game.
    #[cfg_attr(not(feature = "launcher"), expect(dead_code))]
    Danger,
    /// slate-700 round toolbar and window buttons.
    Control,
    /// Translucent slate-900 over a colored surface: the snackbar's clear.
    Scrim,
    /// red-700 that turns red-600 on hover: the bell with unread notifications.
    Alert,
    /// slate-700 that turns red-700 on hover, on a slate-800 panel: kicking a
    /// Quadrant Sync member, disconnecting Minecraft.
    DestructiveControl,
    /// sky-700: the Search button.
    Search,
}

/// The fill and the label's color of what is clicked, at rest and hovered.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Colors {
    pub fill: Rgba,
    pub hover: Rgba,
    pub label: Rgba,
    pub hover_label: Rgba,
}

impl From<Tone> for Colors {
    fn from(tone: Tone) -> Self {
        tone.colors()
    }
}

impl Colors {
    /// With one label color for both fills.
    pub fn new(fill: Rgba, hover: Rgba, label: Rgba) -> Self {
        Self {
            fill,
            hover,
            label,
            hover_label: label,
        }
    }
}

impl Tone {
    pub fn colors(self) -> Colors {
        let p = palette();
        match self {
            Self::Primary => Colors::new(p.action, p.action_hover, p.on_action),
            Self::Positive => Colors::new(p.positive, p.positive_hover, p.on_positive),
            Self::Done => Colors::new(p.positive_done, p.positive_done, p.on_positive_done),
            Self::Neutral => Colors::new(p.neutral, p.neutral_hover, p.on_neutral),
            Self::Inset => Colors {
                hover_label: p.text,
                ..Colors::new(p.neutral, p.control_hover, p.on_neutral)
            },
            Self::Destructive => Colors {
                hover_label: p.on_danger,
                ..Colors::new(p.neutral, p.destructive_hover, p.on_neutral)
            },
            Self::Danger => Colors::new(p.destructive_hover, p.danger_hover, p.on_danger),
            Self::Control => Colors::new(p.control, p.control_hover, p.text),
            Self::Alert => Colors::new(p.destructive_hover, p.alert_hover, p.on_danger),
            Self::Scrim => Colors::new(p.scrim, p.scrim_hover, p.on_accent),
            Self::DestructiveControl => Colors {
                hover_label: p.on_danger,
                ..Colors::new(p.control, p.destructive_hover, p.text)
            },
            Self::Search => Colors::new(p.search, p.search_hover, p.on_search),
        }
    }
}

/// The providers' brand dots, the same in every theme.
pub const CURSEFORGE_DOT: u32 = 0xf16436;
pub const MODRINTH_DOT: u32 = 0x1bd96a;

#[cfg(test)]
pub mod tests {
    use super::*;
    use gpui::{rgb, rgba};

    thread_local! {
        /// The look a test set, so tests running side by side don't see each
        /// other's.
        pub static LOOK: std::cell::Cell<Option<&'static Look>> =
            const { std::cell::Cell::new(None) };
    }

    pub fn in_look<R>(look: Look, f: impl FnOnce() -> R) -> R {
        LOOK.set(Some(Box::leak(Box::new(look))));
        let result = f();
        LOOK.set(None);
        result
    }

    #[test]
    fn const_hex_matches_gpuis_conversion() {
        for value in [0x0f172a, 0xf8fafc, 0x000000, 0xffffff, 0x2563eb] {
            assert_eq!(hex(value), rgb(value));
        }
        for value in [0x0206174d, 0xffffff0d, 0x00000000, 0xf8717166] {
            assert_eq!(hexa(value), rgba(value));
        }
    }

    #[gpui::test]
    fn a_zoom_keeps_the_corners_of_the_look(cx: &mut gpui::TestAppContext) {
        let look = Look {
            corners: 0.5,
            ..*look()
        };
        cx.update(|cx| {
            gpui_component::init(cx);
            // The scale there is, which other tests share.
            in_look(look, || set_ui_scale(UI_SCALE.load(Ordering::Relaxed), cx));
            let theme = Theme::global(cx);
            assert_eq!((theme.radius, theme.radius_lg), (rem() * 0.5, rem()));
        });
    }

    #[test]
    fn a_mix_starts_and_ends_on_its_two_colors() {
        let (from, to) = (hexa(0x20406080), hexa(0xf0c0a010));
        for share in [-0.2, 0.] {
            assert_eq!(mix(from, to, share), from);
        }
        for share in [1., 1.3] {
            assert_eq!(mix(from, to, share), to);
        }
        let halfway = mix(hexa(0x00000000), hexa(0x204060fe), 0.5);
        assert_eq!(halfway, hexa(0x1020307f));
    }
}
