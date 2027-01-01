//! Color themes: the built-ins in `assets/themes` and the user's own JSON
//! files in `<data dir>/themes`, both read by [`parse`] into a [`Look`].
//!
//! A file names its theme, its `mode` (`dark` or `light`), the built-in it
//! `extends` (Quadrant unless it says) and any of the palette's colors under
//! their camelCase names, as `#rrggbb` or `#rrggbbaa`; the rest come from the
//! theme it extends, or follow a color the file does set ([`theme::FOLLOWS`]).
//! `corners`, `dividerWidth`, `bevel`, `backgroundGradient`, the `fonts`
//! ([`crate::fonts`]) and each of the `animations` ([`theme::Motion`]) come
//! from there too.
//! `backgroundOpacity` (0 to 1) and `backgroundBlur` say how the desktop shows
//! through the window, which is opaque without them, and `backgroundFallback`
//! whether it stays opaque where there is no Mica.

use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};

use gpui::{App, Global, Rgba, SharedString, px};
use gpui_component::ThemeMode;
use serde_json::{Map, Value};

use crate::{
    fonts::{self, FontSet},
    theme::{self, Background, Blur, Fonts, Gradient, Look, Motion, Palette},
};

/// A theme's id as `colorTheme` keeps it: a built-in's slug, or
/// `custom:<file stem>` for a user's file. Settings sync can bring one this
/// machine doesn't have; it resolves to Quadrant and is kept as it is.
#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub struct ThemeId(SharedString);

impl ThemeId {
    pub const QUADRANT: &str = "quadrant";
    const CUSTOM: &str = "custom:";

    pub fn new(id: impl Into<SharedString>) -> Self {
        Self(id.into())
    }

    fn custom(stem: &str) -> Self {
        Self(format!("{}{stem}", Self::CUSTOM).into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for ThemeId {
    fn default() -> Self {
        Self::new(Self::QUADRANT)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColorTheme {
    pub id: ThemeId,
    pub name: SharedString,
    pub mode: ThemeMode,
    pub look: Look,
}

/// A user's theme file that didn't load, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct BrokenTheme {
    pub file: SharedString,
    pub error: SharedString,
}

const BUILT_IN_FILES: [(&str, &str); 12] = [
    ("quadrant", include_str!("../assets/themes/quadrant.json")),
    ("dracula", include_str!("../assets/themes/dracula.json")),
    (
        "tokyo-night",
        include_str!("../assets/themes/tokyo-night.json"),
    ),
    ("nord", include_str!("../assets/themes/nord.json")),
    (
        "catppuccin-mocha",
        include_str!("../assets/themes/catppuccin-mocha.json"),
    ),
    ("vaporwave", include_str!("../assets/themes/vaporwave.json")),
    ("light", include_str!("../assets/themes/light.json")),
    (
        "gruvbox-dark",
        include_str!("../assets/themes/gruvbox-dark.json"),
    ),
    ("ayu-dark", include_str!("../assets/themes/ayu-dark.json")),
    ("launcher", include_str!("../assets/themes/launcher.json")),
    ("fluent", include_str!("../assets/themes/fluent.json")),
    (
        "fluent-light",
        include_str!("../assets/themes/fluent-light.json"),
    ),
];

/// The built-ins in the picker's order, Quadrant first. Each lists every
/// color, which a test checks, so it extends nothing.
static BUILT_IN: LazyLock<Vec<ColorTheme>> = LazyLock::new(|| {
    BUILT_IN_FILES
        .iter()
        .map(|(slug, json)| {
            parse(ThemeId::new(*slug), json, |_| None, fonts::bundled)
                .unwrap_or_else(|error| panic!("built-in theme {slug}: {error}"))
        })
        .collect()
});

pub fn built_in() -> &'static [ColorTheme] {
    &BUILT_IN
}

fn built_in_look(slug: &str) -> Option<Look> {
    if slug == ThemeId::QUADRANT {
        return Some(Look::QUADRANT);
    }
    built_in()
        .iter()
        .find(|theme| theme.id.as_str() == slug)
        .map(|theme| theme.look)
}

/// Reads a theme file. `base` resolves `extends`; the built-ins pass none,
/// so they can only extend Quadrant. `font` reads the font file of a name.
pub fn parse(
    id: ThemeId,
    json: &str,
    base: impl Fn(&str) -> Option<Look>,
    font: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<ColorTheme, String> {
    let Value::Object(mut file) = serde_json::from_str::<Value>(json).map_err(|e| e.to_string())?
    else {
        return Err("a theme is a JSON object".into());
    };
    let name = match file.remove("name") {
        Some(Value::String(name)) if !name.trim().is_empty() => name,
        _ => return Err("\"name\" must be a non-empty string".into()),
    };
    let mode = match file.remove("mode") {
        None => ThemeMode::Dark,
        Some(Value::String(mode)) if mode == "dark" => ThemeMode::Dark,
        Some(Value::String(mode)) if mode == "light" => ThemeMode::Light,
        Some(_) => return Err("\"mode\" must be \"dark\" or \"light\"".into()),
    };
    let base = match file.remove("extends") {
        None => Look::QUADRANT,
        Some(Value::String(slug)) => base(&slug)
            .or_else(|| (slug == ThemeId::QUADRANT).then_some(Look::QUADRANT))
            .ok_or_else(|| format!("\"extends\": no built-in theme is called \"{slug}\""))?,
        Some(_) => return Err("\"extends\" must be a built-in theme's id".into()),
    };
    let opacity = number(&mut file, "backgroundOpacity", 1.)?.unwrap_or(Background::OPAQUE.opacity);
    let corners = number(&mut file, "corners", 1.)?.unwrap_or(base.corners);
    let divider_width =
        number(&mut file, "dividerWidth", MAX_DIVIDER_WIDTH)?.unwrap_or(base.divider_width);
    let bevel = number(&mut file, "bevel", MAX_BEVEL)?.unwrap_or(base.bevel);
    let motion = match file.remove("animations") {
        None => base.motion,
        Some(value) => parse_motion(value, base.motion)?,
    };
    let fonts = match file.remove("fonts") {
        None => base.fonts,
        Some(value) => parse_fonts(value, base.fonts, font)?,
    };
    let blur = match file.remove("backgroundBlur") {
        None => Blur::None,
        Some(value) => Blur::ALL
            .into_iter()
            .find(|blur| value == blur.as_str())
            .ok_or_else(|| {
                let names = Blur::ALL.map(|blur| format!("\"{}\"", blur.as_str()));
                format!(
                    "\"backgroundBlur\" must be one of {}, got {value}",
                    names.join(", ")
                )
            })?,
    };
    let solid_without_mica = match file.remove("backgroundFallback") {
        None => false,
        Some(value) if value == "blur" => false,
        Some(value) if value == "solid" => true,
        Some(value) => {
            return Err(format!(
                "\"backgroundFallback\" must be \"blur\" or \"solid\", got {value}"
            ));
        }
    };
    let gradient = file
        .remove("backgroundGradient")
        .map(|value| parse_gradient(&value))
        .transpose()?;
    let colors = match file.remove("colors") {
        None => Map::new(),
        Some(Value::Object(colors)) => colors,
        Some(_) => return Err("\"colors\" must be an object".into()),
    };
    if let Some(key) = file.keys().next() {
        return Err(format!("unknown key \"{key}\""));
    }
    let mut palette = base.palette;
    let mut given = Vec::new();
    for (key, value) in colors {
        if theme::RETIRED.iter().any(|name| camel_case(name) == key) {
            continue;
        }
        let field = Palette::FIELDS
            .iter()
            .copied()
            .find(|field| camel_case(field) == key)
            .ok_or_else(|| format!("\"colors\": unknown color \"{key}\""))?;
        let color = parse_color(&key, &value)?;
        set(&mut palette, field, color);
        given.push(field);
    }
    for &(follower, leader, fill) in theme::FOLLOWS {
        let follows = given.contains(&leader) || given.contains(&fill);
        if follows
            && !given.contains(&follower)
            && let Some(color) = palette.field(leader)
        {
            set(&mut palette, follower, color);
            given.push(follower);
        }
    }
    // A gradient runs from `page`, so one made for another page goes with it.
    let inherited = base
        .background
        .gradient
        .filter(|_| !given.contains(&"page"));
    Ok(ColorTheme {
        id,
        name: name.into(),
        mode,
        look: Look {
            palette,
            background: Background {
                opacity,
                blur,
                solid_without_mica,
                gradient: gradient.or(inherited),
            },
            corners,
            divider_width,
            bevel,
            fonts,
            motion,
        },
    })
}

/// The widest `dividerWidth`, in pixels.
const MAX_DIVIDER_WIDTH: f32 = 8.;
/// The widest `bevel`, in pixels.
const MAX_BEVEL: f32 = 4.;
/// The longest time of `animations`, in milliseconds, and the longest way, in
/// pixels.
const MAX_TIME: f32 = 1000.;
const MAX_TRAVEL: f32 = 64.;
/// The most files or families `fonts` lists for one of its keys.
const MAX_FONTS: usize = 8;

fn set(palette: &mut Palette, field: &str, color: Rgba) {
    if let Some(slot) = palette.field_mut(field) {
        *slot = color;
    }
}

/// Takes `key` out of `file`: a number from 0 to `max`.
fn number(file: &mut Map<String, Value>, key: &str, max: f32) -> Result<Option<f32>, String> {
    let Some(value) = file.remove(key) else {
        return Ok(None);
    };
    match value.as_f64().map(|number| number as f32) {
        Some(number) if (0. ..=max).contains(&number) => Ok(Some(number)),
        _ => Err(format!(
            "\"{key}\" must be a number from 0 to {max}, got {value}"
        )),
    }
}

/// Reads `animations`; what it leaves out stays as in `base`.
fn parse_motion(value: Value, base: Motion) -> Result<Motion, String> {
    let Value::Object(mut keys) = value else {
        return Err("\"animations\" must be an object".into());
    };
    let mut time = |key: &str, base: Duration| -> Result<Duration, String> {
        let given = number(&mut keys, key, MAX_TIME)?;
        Ok(given.map_or(base, |ms| Duration::from_millis(ms.round() as u64)))
    };
    let motion = Motion {
        hover: time("hover", base.hover)?,
        glide: time("glide", base.glide)?,
        enter: time("enter", base.enter)?,
        leave: time("leave", base.leave)?,
        bounce: number(&mut keys, "bounce", 1.)?.unwrap_or(base.bounce),
        travel: number(&mut keys, "travel", MAX_TRAVEL)?.map_or(base.travel, px),
    };
    match keys.keys().next() {
        Some(key) => Err(format!("\"animations\": unknown key \"{key}\"")),
        None => Ok(motion),
    }
}

/// Reads `fonts`; what it leaves out stays as in `base`, except that headings
/// follow a `text` the file sets.
fn parse_fonts(
    value: Value,
    base: Fonts,
    read: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Fonts, String> {
    let Value::Object(mut keys) = value else {
        return Err("\"fonts\" must be an object".into());
    };
    let mut set = |key: &str| -> Result<Option<&'static FontSet>, String> {
        let Some(value) = keys.remove(key) else {
            return Ok(None);
        };
        let installed = value
            .as_object()
            .filter(|keys| keys.len() == 1)
            .and_then(|keys| keys.get("installed"));
        let names = installed
            .unwrap_or(&value)
            .as_array()
            .filter(|names| (1..=MAX_FONTS).contains(&names.len()))
            .and_then(|names| names.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
            .ok_or_else(|| {
                format!(
                    "\"{key}\" must list 1 to {MAX_FONTS} font files, or be {{ \"installed\": [families] }}, got {value}"
                )
            })?;
        if installed.is_some() {
            let families = names.into_iter().map(str::to_owned).collect();
            return Ok(Some(fonts::installed(families)));
        }
        names
            .into_iter()
            .map(|name| Ok((name.to_owned(), read(name)?)))
            .collect::<Result<_, _>>()
            .and_then(fonts::set)
            .map(Some)
            .map_err(|error| format!("\"{key}\": {error}"))
    };
    let (text, heading) = (set("text")?, set("heading")?);
    let uppercase = match keys.remove("uppercase") {
        None => base.uppercase,
        Some(Value::Bool(uppercase)) => uppercase,
        Some(_) => return Err("\"uppercase\" must be true or false".into()),
    };
    match keys.keys().next() {
        Some(key) => Err(format!("\"fonts\": unknown key \"{key}\"")),
        None => Ok(Fonts {
            text: text.unwrap_or(base.text),
            heading: heading.or(text).unwrap_or(base.heading),
            uppercase,
        }),
    }
}

fn parse_gradient(value: &Value) -> Result<Gradient, String> {
    let expected = || {
        format!(
            "\"backgroundGradient\" must be {{ \"to\": \"#rrggbb\", \"angle\": degrees }}, got {value}"
        )
    };
    let mut gradient = value.as_object().ok_or_else(expected)?.clone();
    let to = gradient.remove("to").ok_or_else(expected)?;
    let angle = match gradient.remove("angle") {
        None => 180.,
        Some(angle) => angle.as_f64().ok_or_else(expected)? as f32,
    };
    if !gradient.is_empty() {
        return Err(expected());
    }
    Ok(Gradient {
        to: parse_color("backgroundGradient", &to)?,
        angle,
    })
}

fn parse_color(key: &str, value: &Value) -> Result<Rgba, String> {
    value
        .as_str()
        .and_then(parse_hex)
        .ok_or_else(|| format!("\"{key}\": expected #rrggbb or #rrggbbaa, got {value}"))
}

fn parse_hex(text: &str) -> Option<Rgba> {
    let digits = text.strip_prefix('#')?;
    if !digits.chars().all(|char| char.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    match digits.len() {
        6 => Some(gpui::rgb(value)),
        8 => Some(gpui::rgba(value)),
        _ => None,
    }
}

fn to_hex(color: Rgba) -> String {
    let byte = |channel: f32| (channel * 255.).round() as u8;
    let mut hex = format!(
        "#{:02x}{:02x}{:02x}",
        byte(color.r),
        byte(color.g),
        byte(color.b)
    );
    if color.a < 1. {
        hex.push_str(&format!("{:02x}", byte(color.a)));
    }
    hex
}

fn camel_case(snake: &str) -> String {
    let mut words = snake.split('_');
    let mut camel = words.next().unwrap_or_default().to_string();
    for word in words {
        let mut chars = word.chars();
        camel.extend(chars.next().map(|first| first.to_ascii_uppercase()));
        camel.push_str(chars.as_str());
    }
    camel
}

/// Quadrant as a theme file that lists every key but `backgroundGradient` and
/// `fonts`, which it has none of.
pub fn example_json(name: &str) -> String {
    let Look {
        palette,
        background,
        corners,
        divider_width,
        bevel,
        fonts: _,
        motion,
    } = Look::QUADRANT;
    let colors: Map<String, Value> = Palette::FIELDS
        .iter()
        .filter_map(|field| Some((camel_case(field), to_hex(palette.field(field)?).into())))
        .collect();
    let file = serde_json::json!({
        "name": name,
        "mode": "dark",
        "backgroundOpacity": background.opacity,
        "backgroundBlur": background.blur.as_str(),
        "backgroundFallback": "blur",
        "corners": corners,
        "dividerWidth": divider_width,
        "bevel": bevel,
        "animations": {
            "hover": motion.hover.as_millis() as u64,
            "glide": motion.glide.as_millis() as u64,
            "enter": motion.enter.as_millis() as u64,
            "leave": motion.leave.as_millis() as u64,
            "bounce": motion.bounce,
            "travel": f32::from(motion.travel),
        },
        "colors": colors,
    });
    serde_json::to_string_pretty(&file).unwrap_or_default() + "\n"
}

pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("themes")
}

/// The built-ins and the user's themes, a gpui global.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Themes {
    /// The user's files that loaded, by file name.
    pub custom: Vec<ColorTheme>,
    pub broken: Vec<BrokenTheme>,
}

impl Global for Themes {}

impl Themes {
    /// Every `*.json` in `folder`, by file name. A missing folder has none.
    pub fn scan(folder: &Path) -> Self {
        let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            })
            .collect();
        files.sort();
        let mut themes = Self::default();
        for path in files {
            let file_name = path.file_name().unwrap_or_default().to_string_lossy();
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let loaded = std::fs::read_to_string(&path)
                .map_err(|error| error.to_string())
                .and_then(|json| {
                    parse(ThemeId::custom(&stem), &json, built_in_look, |name| {
                        fonts::read(folder, name)
                    })
                });
            match loaded {
                Ok(theme) => themes.custom.push(theme),
                Err(error) => themes.broken.push(BrokenTheme {
                    file: file_name.into_owned().into(),
                    error: error.into(),
                }),
            }
        }
        themes
    }

    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// The picker's list: the built-ins, then the user's.
    pub fn all(&self) -> impl Iterator<Item = &ColorTheme> {
        built_in().iter().chain(&self.custom)
    }

    /// `id`'s theme, or Quadrant when there is none by that id here.
    pub fn resolve(&self, id: &ThemeId) -> &ColorTheme {
        self.all()
            .find(|theme| theme.id == *id)
            .unwrap_or(&built_in()[0])
    }
}

/// Makes `folder` and, while it holds no theme, `example.json`: Quadrant's
/// every color, for the user to copy.
pub fn prepare_folder(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let has_theme = std::fs::read_dir(folder)?.flatten().any(|entry| {
        entry
            .path()
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    });
    if !has_theme {
        std::fs::write(folder.join("example.json"), example_json("Example"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Locale, tests::in_locale};

    fn keys(json: &str) -> Vec<String> {
        let file: Value = serde_json::from_str(json).unwrap();
        let mut keys: Vec<String> = file["colors"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        keys.sort();
        keys
    }

    #[test]
    fn every_built_in_lists_every_color() {
        let mut expected: Vec<String> = Palette::FIELDS.iter().map(|f| camel_case(f)).collect();
        expected.sort();
        for (slug, json) in BUILT_IN_FILES {
            assert_eq!(keys(json), expected, "{slug}");
        }
        let slugs: Vec<&str> = built_in().iter().map(|theme| theme.id.as_str()).collect();
        assert_eq!(
            slugs,
            [
                "quadrant",
                "dracula",
                "tokyo-night",
                "nord",
                "catppuccin-mocha",
                "vaporwave",
                "light",
                "gruvbox-dark",
                "ayu-dark",
                "launcher",
                "fluent",
                "fluent-light"
            ]
        );
        assert_eq!(built_in()[6].mode, ThemeMode::Light);
    }

    #[test]
    fn the_quadrant_file_is_the_default_look() {
        assert_eq!(built_in()[0].look, Look::QUADRANT);
        assert_eq!(built_in()[0].name, "Quadrant");
    }

    #[test]
    fn the_example_round_trips() {
        let example = parse(
            ThemeId::custom("example"),
            &example_json("Example"),
            |_| None,
            fonts::bundled,
        )
        .unwrap();
        assert_eq!(example.look, Look::QUADRANT);
        assert_eq!(example.name, "Example");
        assert_eq!(example.id.as_str(), "custom:example");
    }

    #[test]
    fn missing_colors_come_from_the_theme_it_extends() {
        let theme = parse(
            ThemeId::custom("mine"),
            r##"{ "name": "Mine", "mode": "light", "extends": "dracula", "colors": { "page": "#000000", "scrim": "#ff000080" } }"##,
            built_in_look,
            fonts::bundled,
        )
        .unwrap();
        let dracula = built_in_look("dracula").unwrap().palette;
        assert_eq!(theme.mode, ThemeMode::Light);
        assert_eq!(theme.look.palette.page, gpui::rgb(0x000000));
        assert_eq!(theme.look.palette.scrim, gpui::rgba(0xff000080));
        assert_eq!(theme.look.palette.surface, dracula.surface);

        let plain = parse(
            ThemeId::custom("plain"),
            r##"{ "name": "Plain" }"##,
            built_in_look,
            fonts::bundled,
        )
        .unwrap();
        assert_eq!(plain.look, Look::QUADRANT);
        assert_eq!(plain.mode, ThemeMode::Dark);
    }

    #[test]
    fn colors_that_are_no_longer_drawn_are_still_taken() {
        let of = |colors: &str| {
            let json = format!(r##"{{ "name": "Mine", "colors": {{ "{colors}": "#ff0000" }} }}"##);
            parse(
                ThemeId::custom("mine"),
                &json,
                built_in_look,
                fonts::bundled,
            )
        };
        assert_eq!(of("warningBoxFill").unwrap().look, Look::QUADRANT);
        assert!(of("warningBoxes").is_err());
    }

    #[test]
    fn a_theme_says_how_the_desktop_shows_through() {
        let background = |keys: &str| {
            let json = format!(r##"{{ "name": "Glass"{keys} }}"##);
            parse(
                ThemeId::custom("glass"),
                &json,
                built_in_look,
                fonts::bundled,
            )
            .map(|theme| theme.look.background)
        };
        assert_eq!(background(""), Ok(Background::OPAQUE));
        for (name, blur) in [
            ("none", Blur::None),
            ("mica", Blur::Mica),
            ("micaAlt", Blur::MicaAlt),
            ("acrylic", Blur::Acrylic),
        ] {
            let keys = format!(r##", "backgroundOpacity": 0.75, "backgroundBlur": "{name}""##);
            let expected = Background {
                opacity: 0.75,
                blur,
                ..Background::OPAQUE
            };
            assert_eq!(background(&keys), Ok(expected));
        }
        for (fallback, solid) in [("blur", false), ("solid", true)] {
            let keys = format!(
                r##", "backgroundOpacity": 0, "backgroundBlur": "mica", "backgroundFallback": "{fallback}""##
            );
            let background = background(&keys).unwrap();
            assert_eq!(background.on_a_system(true), background);
            let elsewhere = background.on_a_system(false);
            let expected = if solid {
                (1., Blur::None)
            } else {
                (0., Blur::Mica)
            };
            assert_eq!((elsewhere.opacity, elsewhere.blur), expected);
        }
        let error = background(r##", "backgroundFallback": "none""##).unwrap_err();
        assert!(error.contains("solid"), "{error}");
        for opacity in ["0", "1", "1.0"] {
            assert!(background(&format!(r##", "backgroundOpacity": {opacity}"##)).is_ok());
        }
        for opacity in ["-0.1", "1.01", "80", "\"0.8\"", "null"] {
            let error = background(&format!(r##", "backgroundOpacity": {opacity}"##)).unwrap_err();
            assert!(error.contains("backgroundOpacity"), "{error}");
        }
        for blur in ["\"Mica\"", "\"glass\"", "true"] {
            let error = background(&format!(r##", "backgroundBlur": {blur}"##)).unwrap_err();
            assert!(error.contains("micaAlt"), "{error}");
        }
    }

    fn custom(json: &str) -> Look {
        parse(ThemeId::custom("mine"), json, built_in_look, fonts::bundled)
            .unwrap()
            .look
    }

    #[test]
    fn colors_a_file_leaves_out_follow_the_ones_it_sets() {
        let base = built_in_look("nord").unwrap().palette;
        let followed = custom(
            r##"{ "name": "A", "extends": "nord", "colors": { "page": "#010101", "primary": "#020202", "onAccent": "#030303", "positive": "#040404" } }"##,
        )
        .palette;
        assert_eq!(followed.card, gpui::rgb(0x010101));
        assert_eq!(followed.action, gpui::rgb(0x020202));
        assert_eq!(followed.on_action, gpui::rgb(0x030303));
        assert_eq!(followed.on_positive, gpui::rgb(0x030303));
        assert_eq!(followed.neutral, base.neutral, "nothing it follows was set");

        let refilled = custom(
            r##"{ "name": "A", "extends": "nord", "colors": { "action": "#020202", "positive": "#040404" } }"##,
        )
        .palette;
        assert_eq!(
            refilled.on_action, base.on_primary,
            "nord's label was chosen for nord's fill"
        );
        assert_eq!(refilled.on_positive, base.on_accent);

        let bar = custom(
            r##"{ "name": "A", "extends": "nord", "colors": { "chrome": "#010101", "neutral": "#020202" } }"##,
        )
        .palette;
        assert_eq!(bar.title_bar, gpui::rgb(0x010101));
        assert_eq!(bar.on_neutral, base.text);

        let told = custom(
            r##"{ "name": "A", "extends": "nord", "colors": { "page": "#010101", "card": "#020202" } }"##,
        )
        .palette;
        assert_eq!(told.card, gpui::rgb(0x020202));
    }

    #[test]
    fn a_theme_says_its_shapes_and_gradient() {
        let look = custom(
            r##"{ "name": "A", "corners": 0.5, "dividerWidth": 1, "backgroundGradient": { "to": "#010203", "angle": 90 } }"##,
        );
        assert_eq!((look.corners, look.divider_width), (0.5, 1.));
        let gradient = Gradient {
            to: gpui::rgb(0x010203),
            angle: 90.,
        };
        assert_eq!(look.background.gradient, Some(gradient));

        let vaporwave = built_in_look("vaporwave").unwrap();
        assert!(vaporwave.background.gradient.is_some());
        let child = custom(r##"{ "name": "A", "extends": "vaporwave" }"##);
        assert_eq!(child, vaporwave);
        let repainted =
            custom(r##"{ "name": "A", "extends": "vaporwave", "colors": { "page": "#000000" } }"##);
        assert_eq!(repainted.background.gradient, None);

        let error = |keys: &str| {
            let json = format!(r##"{{ "name": "A", {keys} }}"##);
            parse(ThemeId::custom("bad"), &json, built_in_look, fonts::bundled).unwrap_err()
        };
        assert!(error(r##""corners": 2"##).contains("corners"));
        assert!(error(r##""dividerWidth": 9"##).contains("dividerWidth"));
        for gradient in [
            r##""#000000""##,
            r##"{ "angle": 90 }"##,
            r##"{ "to": "red" }"##,
            r##"{ "to": "#000000", "angle": "down" }"##,
            r##"{ "to": "#000000", "from": "#000000" }"##,
        ] {
            let error = error(&format!(r##""backgroundGradient": {gradient}"##));
            assert!(error.contains("backgroundGradient"), "{error}");
        }
    }

    #[test]
    fn a_theme_says_how_it_moves() {
        let keys = |keys: &str| {
            let json = format!(r##"{{ "name": "A", {keys} }}"##);
            parse(
                ThemeId::custom("mine"),
                &json,
                built_in_look,
                fonts::bundled,
            )
            .map(|theme| theme.look)
        };
        let look = keys(
            r##""bevel": 1.5, "animations": { "hover": 0, "leave": 80, "bounce": 1, "travel": 8 }"##,
        )
        .unwrap();
        assert_eq!(look.bevel, 1.5);
        let told = Motion {
            hover: Duration::ZERO,
            leave: Duration::from_millis(80),
            bounce: 1.,
            travel: px(8.),
            ..Motion::QUADRANT
        };
        assert_eq!(look.motion, told);

        let of_that = |json: &str| {
            parse(
                ThemeId::custom("child"),
                json,
                |_| Some(look),
                fonts::bundled,
            )
        };
        let child = of_that(
            r##"{ "name": "B", "extends": "a", "animations": { "glide": 300, "leave": 90 } }"##,
        )
        .unwrap()
        .look;
        assert_eq!(child.bevel, 1.5);
        let inherited = Motion {
            glide: Duration::from_millis(300),
            leave: Duration::from_millis(90),
            ..told
        };
        assert_eq!(child.motion, inherited);

        for (bad, error) in [
            (
                r##""bevel": 5"##,
                "\"bevel\" must be a number from 0 to 4, got 5",
            ),
            (
                r##""animations": { "enter": 5000 }"##,
                "\"enter\" must be a number from 0 to 1000, got 5000",
            ),
            (
                r##""animations": { "bounce": "high" }"##,
                "\"bounce\" must be a number from 0 to 1, got \"high\"",
            ),
            (
                r##""animations": { "travel": -1 }"##,
                "\"travel\" must be a number from 0 to 64, got -1",
            ),
            (
                r##""animations": { "speed": 2 }"##,
                "\"animations\": unknown key \"speed\"",
            ),
            (r##""animations": 120"##, "\"animations\" must be an object"),
        ] {
            assert_eq!(keys(bad).unwrap_err(), error);
        }
    }

    #[test]
    fn a_theme_brings_its_fonts() {
        let temp = tempfile::tempdir().unwrap();
        for name in [
            "QuadrantNotoSans-Regular.ttf",
            "QuadrantNotoSans-Bold.ttf",
            "QuadrantTiny5-Regular.ttf",
        ] {
            std::fs::write(temp.path().join(name), fonts::bundled(name).unwrap()).unwrap();
        }
        let of = |fonts: &str, base: Look| {
            let json = format!(r##"{{ "name": "A", "extends": "a", "fonts": {fonts} }}"##);
            parse(
                ThemeId::custom("mine"),
                &json,
                |_| Some(base),
                |name| fonts::read(temp.path(), name),
            )
            .map(|theme| theme.look)
        };
        let text = r##""text": ["QuadrantNotoSans-Regular.ttf", "QuadrantNotoSans-Bold.ttf"]"##;
        let heading = r##""heading": ["QuadrantTiny5-Regular.ttf"]"##;

        let plain = of(&format!("{{ {text} }}"), Look::QUADRANT).unwrap();
        assert_ne!(plain.fonts.text, Fonts::QUADRANT.text);
        assert_eq!(plain.fonts.heading, plain.fonts.text, "headings follow");
        assert!(!plain.fonts.uppercase);

        let full = format!(r##"{{ {text}, {heading}, "uppercase": true }}"##);
        let full = of(&full, Look::QUADRANT).unwrap();
        assert_eq!(full.fonts.text, plain.fonts.text);
        assert_ne!(full.fonts.heading, full.fonts.text);
        assert!(full.fonts.uppercase);

        assert_eq!(of("{}", full), Ok(full));
        let lowercase = Fonts {
            uppercase: false,
            ..full.fonts
        };
        let kept = of(r##"{ "uppercase": false }"##, full).unwrap();
        assert_eq!(kept.fonts, lowercase);
        let retyped = of(&format!("{{ {text} }}"), full).unwrap();
        assert_eq!(retyped.fonts.heading, full.fonts.text);

        let system = of(r##"{ "text": { "installed": ["A", "B"] } }"##, full).unwrap();
        assert_eq!(
            system.fonts.text,
            fonts::installed(vec!["A".into(), "B".into()])
        );
        assert_eq!(system.fonts.heading, system.fonts.text);

        for (bad, error) in [
            ("[]", "\"fonts\" must be an object"),
            (
                r##"{ "body": ["a.ttf"] }"##,
                "\"fonts\": unknown key \"body\"",
            ),
            (
                r##"{ "text": "Arial" }"##,
                "\"text\" must list 1 to 8 font files, or be { \"installed\": [families] }, got \"Arial\"",
            ),
            (
                r##"{ "text": [] }"##,
                "\"text\" must list 1 to 8 font files, or be { \"installed\": [families] }, got []",
            ),
            (
                r##"{ "heading": [7] }"##,
                "\"heading\" must list 1 to 8 font files, or be { \"installed\": [families] }, got [7]",
            ),
            (
                r##"{ "heading": ["1","2","3","4","5","6","7","8","9"] }"##,
                "\"heading\" must list 1 to 8 font files, or be { \"installed\": [families] }, got [\"1\",\"2\",\"3\",\"4\",\"5\",\"6\",\"7\",\"8\",\"9\"]",
            ),
            (
                r##"{ "text": { "installed": [] } }"##,
                "\"text\" must list 1 to 8 font files, or be { \"installed\": [families] }, got {\"installed\":[]}",
            ),
            (
                r##"{ "text": ["../a.ttf"] }"##,
                "\"text\": \"../a.ttf\" must be the name of a file beside the theme",
            ),
            (
                r##"{ "uppercase": "yes" }"##,
                "\"uppercase\" must be true or false",
            ),
        ] {
            assert_eq!(of(bad, Look::QUADRANT).unwrap_err(), error);
        }
    }

    #[test]
    fn the_launcher_fonts_have_every_letter_of_the_app() {
        let fonts = built_in_look("launcher").unwrap().fonts;
        assert_ne!(fonts.text, fonts.heading);
        assert!(fonts.uppercase);
        for (index, &locale) in Locale::all().iter().enumerate() {
            if !locale.info().european_script {
                continue;
            }
            let raw = quadrant_core::language::raw_strings(index).unwrap();
            let strings: Map<String, Value> = serde_json::from_str(raw).unwrap();
            for text in strings.values().filter_map(Value::as_str) {
                let capitals = in_locale(locale, || i18n::uppercase(text));
                assert!(fonts.text.covers(text), "{locale:?} text: {text}");
                assert!(fonts.text.covers(&capitals), "{locale:?} text: {capitals}");
                assert!(
                    fonts.heading.covers(&capitals),
                    "{locale:?} heading: {capitals}"
                );
            }
        }
    }

    /// WCAG's contrast ratio, with a see-through `front` laid on `back`.
    fn contrast(front: Rgba, back: Rgba) -> f32 {
        let front = back.blend(front);
        let luminance = |color: Rgba| {
            let linear = |channel: f32| {
                if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
        };
        let (a, b) = (luminance(front), luminance(back));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Quadrant is left out: its look is settled.
    #[test]
    fn built_ins_are_readable() {
        let mut faint = Vec::new();
        for theme in &built_in()[1..] {
            let mut p = theme.look.palette;
            let on = |back: Rgba, front: Rgba| back.blend(front);
            // A see-through card lets the page through.
            for card in [&mut p.card, &mut p.card_hover] {
                *card = on(p.page, *card);
            }
            let mut check = |what: &str, front: Rgba, back: Rgba, least: f32| {
                let ratio = contrast(front, back);
                if ratio < least {
                    faint.push(format!("{} {what}: {ratio:.2} < {least}", theme.name));
                }
            };
            for (place, back) in [
                ("page", p.page),
                ("panel", p.surface),
                ("card", p.card),
                ("hovered card", p.card_hover),
                ("rail", on(p.page, p.chrome)),
            ] {
                check(&format!("text on {place}"), p.text, back, 7.);
                check(&format!("muted on {place}"), p.text_muted, back, 4.5);
                check(&format!("subtle on {place}"), p.text_subtle, back, 3.);
            }
            for (place, box_fill) in [
                ("panel", p.surface),
                ("card", on(p.surface, theme.look.palette.card)),
            ] {
                let strip = on(box_fill, theme::strip_of(&theme.look.palette));
                check(&format!("text on a {place}'s strip"), p.text, strip, 7.);
                check(
                    &format!("muted on a {place}'s strip"),
                    p.text_muted,
                    strip,
                    4.5,
                );
                check(
                    &format!("icon on a {place}'s strip"),
                    p.warning_text,
                    strip,
                    3.,
                );
                check(&format!("{place}'s strip"), strip, box_fill, 1.1);
            }
            for (what, label, fill) in [
                ("badge", p.text_badge, p.control),
                ("neutral", p.on_neutral, p.neutral),
                ("neutral hover", p.on_neutral, p.neutral_hover),
                ("control", p.text, p.control),
                ("control hover", p.text, p.control_hover),
                (
                    "open page",
                    p.text,
                    on(on(p.page, p.chrome), p.rail_button_active),
                ),
                ("hovered modpacks", p.text, p.rail_modpacks),
                ("hovered modpack", p.text, p.rail_current_modpack),
                ("hovered search", p.text, p.rail_search),
                ("hovered content", p.text, p.rail_installed_content),
                ("hovered friends", p.text, p.rail_friends),
                ("hovered account", p.text, p.rail_account),
                ("hovered settings", p.text, p.rail_settings),
                ("title", p.text, on(on(p.page, p.title_bar), p.title_fill)),
                ("primary", p.on_primary, p.primary),
                ("primary hover", p.on_primary, p.primary_hover),
                ("action", p.on_action, p.action),
                ("action hover", p.on_action, p.action_hover),
                ("positive", p.on_positive, p.positive),
                ("positive hover", p.on_positive, p.positive_hover),
                ("done", p.on_positive_done, p.positive_done),
                ("danger", p.on_danger, p.destructive_hover),
                ("danger hover", p.on_danger, p.danger_hover),
                ("alert hover", p.on_danger, p.alert_hover),
                ("search", p.on_search, p.search),
                ("search hover", p.on_search, p.search_hover),
                ("caution", p.on_accent, p.caution),
                ("chip", p.chip_remove_text, p.chip_remove),
                ("warning", p.warning_text, on(p.card, p.warning_fill)),
                (
                    "curseforge",
                    p.curseforge_pill_text,
                    on(p.card, p.curseforge_pill_fill),
                ),
                (
                    "modrinth",
                    p.modrinth_pill_text,
                    on(p.card, p.modrinth_pill_fill),
                ),
                (
                    "uploaded",
                    p.uploaded_pill_text,
                    on(p.card, p.uploaded_pill_fill),
                ),
                (
                    "cloud",
                    p.cloud_badge_text,
                    on(p.surface, p.cloud_badge_fill),
                ),
                (
                    "synced",
                    p.synced_badge_text,
                    on(p.surface, p.synced_badge_fill),
                ),
            ] {
                check(what, label, fill, 4.5);
            }
            for (kind, fill) in [
                ("neutral", p.control),
                ("success", p.positive),
                ("error", p.destructive_hover),
                ("warning", p.caution),
            ] {
                let button = on(fill, p.scrim);
                check(
                    &format!("clear on {kind} snackbar"),
                    p.on_accent,
                    button,
                    4.5,
                );
            }
        }
        assert!(faint.is_empty(), "{}", faint.join("\n"));
    }

    #[test]
    fn errors_name_the_key() {
        let error = |json: &str| {
            parse(ThemeId::custom("bad"), json, built_in_look, fonts::bundled).unwrap_err()
        };
        assert!(error(r##"{ "name": "A", "colors": { "pgae": "#000000" } }"##).contains("pgae"));
        assert!(error(r##"{ "name": "A", "colors": { "page": "#00000" } }"##).contains("page"));
        assert!(error(r##"{ "name": "A", "colors": { "page": "red" } }"##).contains("page"));
        assert!(error(r##"{ "name": "A", "colors": { "page": 7 } }"##).contains("page"));
        assert!(error(r##"{ "name": "A", "colour": {} }"##).contains("colour"));
        assert!(error(r##"{ "name": "A", "extends": "solarized" }"##).contains("solarized"));
        assert!(error(r##"{ "name": "A", "mode": "dim" }"##).contains("mode"));
        assert!(error(r##"{ "colors": {} }"##).contains("name"));
        assert!(!error("{").is_empty());
    }

    #[test]
    fn scanning_loads_good_files_and_reports_broken_ones() {
        let temp = tempfile::tempdir().unwrap();
        let folder = folder(temp.path());
        assert_eq!(Themes::scan(&folder), Themes::default());

        prepare_folder(&folder).unwrap();
        std::fs::write(
            folder.join("broken.json"),
            r##"{ "name": "B", "colors": { "nope": "#000000" } }"##,
        )
        .unwrap();
        std::fs::write(folder.join("notes.txt"), "not a theme").unwrap();
        let themes = Themes::scan(&folder);
        assert_eq!(themes.custom.len(), 1);
        assert_eq!(themes.custom[0].id.as_str(), "custom:example");
        assert_eq!(themes.broken.len(), 1);
        assert_eq!(themes.broken[0].file, "broken.json");
        assert!(themes.broken[0].error.contains("nope"));

        let font = "QuadrantTiny5-Regular.ttf";
        std::fs::write(
            folder.join("broken.json"),
            r##"{ "name": "B", "fonts": { "text": ["Mine.ttf"] } }"##,
        )
        .unwrap();
        std::fs::write(folder.join("Mine.ttf"), "not a font").unwrap();
        assert_eq!(
            Themes::scan(&folder).broken[0].error,
            "\"text\": Mine.ttf isn't a whole TrueType or OpenType font"
        );
        std::fs::write(folder.join("Mine.ttf"), fonts::bundled(font).unwrap()).unwrap();
        let fixed = Themes::scan(&folder);
        assert_eq!(fixed.broken, []);
        assert_ne!(fixed.custom[0].look.fonts, Fonts::QUADRANT);
        assert_eq!(
            fixed,
            Themes::scan(&folder),
            "the same files, the same fonts"
        );

        std::fs::remove_file(folder.join("example.json")).unwrap();
        prepare_folder(&folder).unwrap();
        assert!(
            !folder.join("example.json").exists(),
            "a folder with a theme file gets no example"
        );
    }

    #[test]
    fn unknown_ids_resolve_to_quadrant() {
        let themes = Themes::default();
        assert_eq!(
            themes
                .resolve(&ThemeId::new("custom:elsewhere"))
                .id
                .as_str(),
            "quadrant"
        );
        assert_eq!(themes.resolve(&ThemeId::new("nord")).name, "Nord");
    }
}
