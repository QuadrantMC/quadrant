//! The app's strings (`locales/`, in i18next's JSON format) and how one is
//! picked: the language in use first, then English, then the key itself.
//!
//! Supported languages come from `locales/languages.json` via
//! [`quadrant_core::language::SHIPPED`]. Any translation whose file meets the
//! completion threshold is compiled in automatically; untranslated keys fall
//! back to English.

use std::{
    fmt,
    sync::{
        LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use gpui::SharedString;
use quadrant_core::language::{self, Language};
use serde_json::{Map, Value};

type Strings = Map<String, Value>;

static STRINGS: LazyLock<Vec<Strings>> = LazyLock::new(|| {
    (0..language::SHIPPED.len())
        .map(|index| {
            language::raw_strings(index)
                .and_then(|raw| serde_json::from_str(raw).ok())
                .unwrap_or_default()
        })
        .collect()
});

static ALL: LazyLock<Vec<Locale>> =
    LazyLock::new(|| (0..language::SHIPPED.len()).map(Locale).collect());

/// A language the app ships, kept under the `locale` setting.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Locale(usize);

impl fmt::Debug for Locale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Locale({:?})", self.code())
    }
}

impl Locale {
    /// English, the source language (always first in [`language::SHIPPED`]).
    pub const ENGLISH: Self = Self(0);

    /// Every shipped language, in the order Settings lists them.
    pub fn all() -> &'static [Locale] {
        &ALL
    }

    /// Looks up a shipped language by its exact BCP-47 code.
    pub fn by_code(code: &str) -> Option<Self> {
        language::SHIPPED
            .iter()
            .position(|lang| lang.code.eq_ignore_ascii_case(code))
            .map(Self)
    }

    /// Looks up a shipped language by code, panicking if missing. Used in tests
    /// and screenshot harnesses for the bundled locales.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn named(code: &str) -> Self {
        Self::by_code(code).unwrap_or_else(|| panic!("shipped locale {code:?} not found"))
    }

    /// The metadata entry for this language from `locales/languages.json`.
    pub fn info(self) -> &'static Language {
        language::SHIPPED
            .get(self.0)
            .unwrap_or(&language::SHIPPED[0])
    }

    /// The `locale` setting's value.
    pub fn code(self) -> &'static str {
        self.info().code
    }

    /// The picker's label: the language's own name, never translated.
    pub fn native_name(self) -> &'static str {
        self.info().native_name
    }

    /// The language to show while `code` is the `locale` setting, which is the
    /// system's while that is unset.
    pub fn parse(code: Option<&str>) -> Self {
        let matched = language::for_setting(code);
        Self::by_code(matched).unwrap_or(Self::ENGLISH)
    }

    fn strings(self) -> &'static Strings {
        STRINGS.get(self.0).unwrap_or(&STRINGS[0])
    }

    /// The CLDR plural category of a whole `count`, as `Intl.PluralRules`
    /// names it.
    fn plural(self, count: usize) -> &'static str {
        self.info().plural.category(count)
    }

    /// The languages a key is looked up in, in order.
    fn chain(self) -> impl Iterator<Item = Locale> {
        std::iter::once(self).chain((self != Self::ENGLISH).then_some(Self::ENGLISH))
    }
}

static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// The language strings are shown in.
pub fn locale() -> Locale {
    #[cfg(test)]
    if let Some(locale) = tests::LOCALE.get() {
        return locale;
    }
    let index = CURRENT.load(Ordering::Relaxed);
    Locale::all().get(index).copied().unwrap_or(Locale::ENGLISH)
}

/// Shows strings in `locale` from now on. Views pick it up on their next
/// render; [`crate::prefs`] asks every window to render again.
pub fn set_locale(locale: Locale) {
    CURRENT.store(locale.0, Ordering::Relaxed);
}

fn lookup_in(locale: Locale, key: &str) -> Option<&'static str> {
    locale
        .strings()
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

fn lookup(key: &str) -> Option<&'static str> {
    locale().chain().find_map(|locale| lookup_in(locale, key))
}

fn fill(text: &str, values: &[(&str, &str)]) -> String {
    let mut text = text.to_string();
    for (name, value) in values {
        text = text.replace(&format!("{{{{{name}}}}}"), value);
    }
    text
}

/// The text for `key`, or the key itself when there is no such string, so a
/// typo shows up on screen instead of as a blank.
pub fn t(key: &str) -> SharedString {
    lookup(key).map_or_else(|| key.to_string().into(), SharedString::new_static)
}

/// [`t`] with i18next-style `{{name}}` placeholders filled in.
pub fn t_with(key: &str, values: &[(&str, &str)]) -> SharedString {
    fill(lookup(key).unwrap_or(key), values).into()
}

/// [`t_with`] for an i18next plural key, with `{{count}}` filled in besides
/// `values`. Each language in the chain is asked for its own plural form
/// (`key_few` in Ukrainian, `key_other` in English), then `_other`, then the
/// bare key.
pub fn t_count(key: &str, count: usize, values: &[(&str, &str)]) -> SharedString {
    let text = locale()
        .chain()
        .find_map(|locale| {
            let zero = (count == 0).then(|| format!("{key}_zero"));
            let category = locale.plural(count);
            let plural = format!("{key}_{category}");
            let other = (category != "other").then(|| format!("{key}_other"));
            zero.into_iter()
                .chain(std::iter::once(plural))
                .chain(other)
                .chain(std::iter::once(key.to_string()))
                .find_map(|candidate| lookup_in(locale, &candidate))
        })
        .unwrap_or(key);
    let count = count.to_string();
    let mut all = vec![("count", count.as_str())];
    all.extend_from_slice(values);
    fill(text, &all).into()
}

/// `text` in capitals, as the chosen language writes them: Turkish and
/// Azerbaijani have a capital of their own for the dotted i.
pub fn uppercase(text: &str) -> SharedString {
    if locale().info().dotted_i {
        text.replace('i', "İ").to_uppercase().into()
    } else {
        text.to_uppercase().into()
    }
}

/// A count the way `Intl.NumberFormat(language, { notation: "compact",
/// compactDisplay: "short", maximumFractionDigits: 1 })` writes it: "999",
/// "1.5K" in English, "1,5 B" in Turkish, "1,5 тис." in Ukrainian.
pub fn compact_count(count: i64) -> String {
    let info = locale().info();
    let (units, decimal) = (info.compact_units, info.compact_decimal);
    let value = count as f64;
    let scale = |unit: usize| 1000f64.powi(unit as i32);
    let mut unit = (1..=units.len())
        .rev()
        .find(|unit| value.abs() >= scale(*unit))
        .unwrap_or(0);
    let tenths = |unit: usize| (value / scale(unit) * 10.).round() / 10.;
    // 999,960 rounds to 1000K, which reads as the next unit up.
    if unit > 0 && unit < units.len() && tenths(unit).abs() >= 1000. {
        unit += 1;
    }
    let shown = if unit == 0 { value } else { tenths(unit) };
    let digits = if shown.fract() == 0. { 0 } else { 1 };
    let number = format!("{shown:.digits$}").replace('.', &decimal.to_string());
    match unit {
        0 => number,
        unit => number + units[unit - 1],
    }
}

/// The text for a failed host call. One nobody recognised is shown in its own
/// words.
pub fn describe(error: anyhow::Error) -> SharedString {
    match quadrant_core::error::describe(error, lookup) {
        Ok(text) => SharedString::new_static(text),
        Err(words) if words.is_empty() => t("errorUnknownNoDetails"),
        Err(words) => t_with("errorUnknown", &[("details", &words)]),
    }
}

#[cfg(test)]
pub mod tests {
    use std::{
        collections::{BTreeSet, HashMap},
        fs,
        path::Path,
    };

    use super::*;
    use quadrant_host::ErrorCode;

    thread_local! {
        /// A test's language, so tests running side by side don't see each
        /// other's.
        pub static LOCALE: std::cell::Cell<Option<Locale>> = const { std::cell::Cell::new(None) };
    }

    pub fn in_locale<R>(locale: Locale, f: impl FnOnce() -> R) -> R {
        LOCALE.set(Some(locale));
        let result = f();
        LOCALE.set(None);
        result
    }

    const PLURAL_SUFFIXES: [&str; 6] = ["_zero", "_one", "_two", "_few", "_many", "_other"];

    fn split_plural(key: &str) -> (&str, Option<&str>) {
        for suffix in PLURAL_SUFFIXES {
            if let Some(base) = key.strip_suffix(suffix) {
                return (base, Some(suffix));
            }
        }
        (key, None)
    }

    fn extract_placeholders(text: &str) -> Result<BTreeSet<String>, String> {
        let mut names = BTreeSet::new();
        let mut rest = text;
        while let Some(start) = rest.find("{{") {
            let after = &rest[start + 2..];
            let Some(end) = after.find("}}") else {
                return Err(format!("unclosed placeholder in {text:?}"));
            };
            let name = &after[..end];
            if name.is_empty() || name.contains('{') || name.contains('}') {
                return Err(format!("malformed placeholder {{{{{name}}}}} in {text:?}"));
            }
            names.insert(name.to_string());
            rest = &after[end + 2..];
        }
        if rest.contains("}}") {
            return Err(format!("stray closing braces in {text:?}"));
        }
        Ok(names)
    }

    #[test]
    fn error_codes_become_english() {
        in_locale(Locale::ENGLISH, || {
            assert_eq!(
                describe(ErrorCode::ModpackExists.into()),
                "A modpack with that name already exists. Choose a different name."
            );
        });
    }

    #[test]
    fn every_error_code_has_an_english_translation() {
        for code in ErrorCode::ALL {
            assert!(
                lookup_in(Locale::ENGLISH, code.key()).is_some(),
                "English has no {}",
                code.key()
            );
        }
    }

    #[test]
    fn capitals_are_the_languages_own() {
        for (locale, text, capitals) in [
            (Locale::ENGLISH, "Installed content", "INSTALLED CONTENT"),
            (Locale::named("tr"), "Giriş yapılıyor", "GİRİŞ YAPILIYOR"),
            (Locale::named("uk"), "Її пакунки, ґ", "ЇЇ ПАКУНКИ, Ґ"),
        ] {
            in_locale(locale, || assert_eq!(uppercase(text), capitals));
        }
    }

    #[test]
    fn unclassified_errors_pass_through() {
        in_locale(Locale::ENGLISH, || {
            assert_eq!(
                describe(anyhow::anyhow!("failed to parse config.json")),
                "Something went wrong: failed to parse config.json"
            );
            assert_eq!(
                describe(anyhow::anyhow!(" ")),
                "Something went wrong. Please try again."
            );
        });
    }

    #[test]
    fn fills_placeholders() {
        in_locale(Locale::ENGLISH, || {
            let date = [("date", "today")];
            assert_eq!(t_with("localSyncDate", &date), "Local version: today");
            assert_eq!(t("noSuchKey"), "noSuchKey");
        });
    }

    #[test]
    fn picks_the_plural_form() {
        in_locale(Locale::ENGLISH, || {
            assert_eq!(
                t_count("installedContentDeletedCount", 1, &[]),
                "Deleted 1 pack"
            );
            assert_eq!(
                t_count("installedContentCopied", 3, &[("name", "Prism")]),
                "Copied 3 packs to Prism"
            );
            assert_eq!(t_count("noSuchKey", 3, &[]), "noSuchKey");
        });
    }

    #[test]
    fn ukrainian_has_four_plural_forms() {
        let uk = Locale::named("uk");
        let category = |count| uk.plural(count);
        assert_eq!(
            [1, 21, 2, 4, 22, 5, 11, 12, 14, 0, 100, 111].map(category),
            [
                "one", "one", "few", "few", "few", "many", "many", "many", "many", "many", "many",
                "many"
            ]
        );
        in_locale(uk, || {
            assert_eq!(
                t_count("installedContentDeletedCount", 3, &[]),
                lookup_in(uk, "installedContentDeletedCount_few")
                    .unwrap()
                    .replace("{{count}}", "3")
            );
        });
    }

    #[test]
    fn switches_language_and_falls_back_to_english() {
        let tr = Locale::named("tr");
        let uk = Locale::named("uk");
        in_locale(tr, || {
            assert_eq!(t("language"), "Dil");
            assert_eq!(t("noSuchKey"), "noSuchKey");
        });
        in_locale(uk, || {
            assert_eq!(t("language"), "Мова");
        });
        // A key only English has, as one that isn't translated yet, shows
        // the English string.
        assert!(lookup_in(tr, "productName").is_some());
        let only_english = Locale::ENGLISH
            .strings()
            .keys()
            .find(|key| lookup_in(tr, key).is_none());
        if let Some(key) = only_english {
            in_locale(tr, || {
                assert_eq!(t(key), lookup_in(Locale::ENGLISH, key).unwrap())
            });
        }
    }

    /// Validates every `locales/*.json` translation file on disk (even partial
    /// community translations not yet at the shipping threshold) against
    /// `locales/en.json` and `locales/languages.json`.
    #[test]
    fn every_locale_file_is_valid_and_matches_english_placeholders() {
        let locales_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
        let catalog_raw = fs::read_to_string(locales_dir.join("languages.json")).unwrap();
        let catalog: Vec<Value> = serde_json::from_str(&catalog_raw).unwrap();
        let catalog_codes: BTreeSet<String> = catalog
            .iter()
            .map(|entry| entry["code"].as_str().unwrap().to_string())
            .collect();

        let english = Locale::ENGLISH.strings();
        let mut english_bases: HashMap<&str, BTreeSet<String>> = HashMap::new();
        let mut english_plural_bases: BTreeSet<&str> = BTreeSet::new();
        for (key, value) in english {
            let text = value
                .as_str()
                .unwrap_or_else(|| panic!("en.json key {key:?} is not a string"));
            assert!(!text.trim().is_empty(), "en.json key {key:?} is empty");
            let ph = extract_placeholders(text).unwrap_or_else(|e| panic!("en.json {key}: {e}"));
            let (base, suffix) = split_plural(key);
            english_bases.entry(base).or_default().extend(ph);
            if suffix.is_some() {
                english_plural_bases.insert(base);
            }
        }

        for entry in fs::read_dir(&locales_dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let stem = path.file_stem().unwrap().to_str().unwrap();
            if stem == "languages" || stem == "en" {
                continue;
            }
            assert!(
                catalog_codes.contains(stem),
                "{} is not declared in locales/languages.json",
                path.display()
            );
            let raw = fs::read_to_string(&path).unwrap();
            let strings: Map<String, Value> = serde_json::from_str(&raw)
                .unwrap_or_else(|e| panic!("{}: invalid JSON: {e}", path.display()));
            for (key, value) in &strings {
                let text = value
                    .as_str()
                    .unwrap_or_else(|| panic!("{stem}.json key {key:?} is not a string"));
                // Crowdin's JSON exporter may emit empty strings for
                // untranslated keys; `lookup_in` skips them and falls back to
                // English.
                if text.trim().is_empty() {
                    continue;
                }
                let got =
                    extract_placeholders(text).unwrap_or_else(|e| panic!("{stem}.json {key}: {e}"));
                let (base, suffix) = split_plural(key);
                if suffix.is_some() && english_plural_bases.contains(base) {
                    let expected: BTreeSet<&str> = english_bases[base]
                        .iter()
                        .map(String::as_str)
                        .filter(|name| *name != "count")
                        .collect();
                    let got_non_count: BTreeSet<&str> = got
                        .iter()
                        .map(String::as_str)
                        .filter(|name| *name != "count")
                        .collect();
                    assert_eq!(
                        got_non_count, expected,
                        "{stem}.json {key}: plural placeholder mismatch (got {got:?}, expected {expected:?} + optional count)"
                    );
                } else if let Some(en_text) = english.get(key).and_then(Value::as_str) {
                    let expected = extract_placeholders(en_text).unwrap();
                    assert_eq!(
                        got, expected,
                        "{stem}.json {key}: placeholder mismatch (got {got:?}, expected {expected:?})"
                    );
                } else {
                    panic!("{stem}.json has unknown key {key:?} not in en.json");
                }
            }
        }
    }

    /// Only Prism Launcher has instances. What Quadrant plays has a name of its
    /// own, or is a modpack.
    #[test]
    fn only_prism_launcher_has_instances() {
        for (locale, word) in [
            (Locale::ENGLISH, "instance"),
            (Locale::named("uk"), "інстанс"),
            (Locale::named("tr"), "instance"),
        ] {
            let keys = Locale::ENGLISH.strings().keys().filter(|key| {
                let text = lookup_in(locale, key).unwrap_or_default();
                let text = text.replace("{{instances}}", "").to_lowercase();
                let of_prism = key.starts_with("prism") || key.starts_with("errorPrism");
                text.contains(word) && !of_prism
            });
            let keys: Vec<_> = keys.collect();
            assert!(keys.is_empty(), "{locale:?}: {keys:?}");
        }
    }

    #[test]
    fn parses_the_locale_setting_like_i18next() {
        assert_eq!(Locale::parse(None), Locale::ENGLISH);
        assert_eq!(Locale::parse(Some("uk")), Locale::named("uk"));
        assert_eq!(Locale::parse(Some("tr-TR")), Locale::named("tr"));
        assert_eq!(Locale::parse(Some("de")), Locale::ENGLISH);
    }

    /// Node's `Intl.NumberFormat` output for each, with the options
    /// [`compact_count`] names.
    #[test]
    fn compact_counts_match_intl() {
        let cases: [(i64, &str, &str, &str); 8] = [
            (999, "999", "999", "999"),
            (1000, "1K", "1\u{a0}B", "1\u{a0}тис."),
            (1500, "1.5K", "1,5\u{a0}B", "1,5\u{a0}тис."),
            (90_312, "90.3K", "90,3\u{a0}B", "90,3\u{a0}тис."),
            (999_960, "1M", "1\u{a0}Mn", "1\u{a0}млн"),
            (174_200_000, "174.2M", "174,2\u{a0}Mn", "174,2\u{a0}млн"),
            (2_000_000_000, "2B", "2\u{a0}Mr", "2\u{a0}млрд"),
            (1_000_000_000_000, "1T", "1\u{a0}Tn", "1\u{a0}трлн"),
        ];
        for (count, english, turkish, ukrainian) in cases {
            for (locale, expected) in [
                (Locale::ENGLISH, english),
                (Locale::named("tr"), turkish),
                (Locale::named("uk"), ukrainian),
            ] {
                assert_eq!(in_locale(locale, || compact_count(count)), expected);
            }
        }
    }
}
