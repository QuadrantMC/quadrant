//! The language Quadrant speaks: the one that was chosen, else the first of
//! the system's that Quadrant has, else English.
//!
//! Supported languages are declared in `locales/languages.json` and compiled
//! in by `build.rs` whenever their `locales/<code>.json` file meets
//! [`MIN_COMPLETION_PERCENT`].

/// Share of English base keys a community translation must cover to ship.
pub const MIN_COMPLETION_PERCENT: u8 = 70;

/// CLDR integer cardinal plural rule families for i18next plural suffixes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PluralRule {
    /// English, German, Turkish, Spanish, etc.: 1 is `one`, all else `other`.
    OneOther,
    /// French, Brazilian Portuguese: 0 and 1 are `one`, all else `other`.
    OneZeroOther,
    /// Japanese, Korean, Chinese, Indonesian, Thai, Vietnamese: always `other`.
    Other,
    /// Ukrainian, Russian, Belarusian, Croatian, Serbian.
    EastSlavic,
    /// Polish.
    Polish,
    /// Czech, Slovak.
    WestSlavic,
    /// Romanian.
    Romanian,
    /// Lithuanian.
    Lithuanian,
    /// Latvian.
    Latvian,
    /// Slovenian.
    Slovenian,
    /// Arabic.
    Arabic,
    /// Hebrew.
    Hebrew,
    /// Irish.
    Irish,
    /// Welsh.
    Welsh,
}

impl PluralRule {
    /// The CLDR cardinal plural category for a whole `count`.
    pub fn category(self, count: usize) -> &'static str {
        let mod10 = count % 10;
        let mod100 = count % 100;
        match self {
            Self::OneOther => {
                if count == 1 {
                    "one"
                } else {
                    "other"
                }
            }
            Self::OneZeroOther => {
                if count <= 1 {
                    "one"
                } else {
                    "other"
                }
            }
            Self::Other => "other",
            Self::EastSlavic => match (mod10, mod100) {
                (1, rest) if rest != 11 => "one",
                (2..=4, rest) if !(12..=14).contains(&rest) => "few",
                _ => "many",
            },
            Self::Polish => match (count, mod10, mod100) {
                (1, _, _) => "one",
                (_, 2..=4, rest) if !(12..=14).contains(&rest) => "few",
                _ => "many",
            },
            Self::WestSlavic => match count {
                1 => "one",
                2..=4 => "few",
                _ => "other",
            },
            Self::Romanian => match (count, mod100) {
                (1, _) => "one",
                (0, _) | (_, 1..=19) => "few",
                _ => "other",
            },
            Self::Lithuanian => match (mod10, mod100) {
                (1, rest) if !(11..=19).contains(&rest) => "one",
                (2..=9, rest) if !(11..=19).contains(&rest) => "few",
                _ => "other",
            },
            Self::Latvian => match (mod10, mod100) {
                (0, _) | (_, 11..=19) => "zero",
                (1, _) => "one",
                _ => "other",
            },
            Self::Slovenian => match mod100 {
                1 => "one",
                2 => "two",
                3 | 4 => "few",
                _ => "other",
            },
            Self::Arabic => match (count, mod100) {
                (0, _) => "zero",
                (1, _) => "one",
                (2, _) => "two",
                (_, 3..=10) => "few",
                (_, 11..=99) => "many",
                _ => "other",
            },
            Self::Hebrew => match count {
                1 => "one",
                2 => "two",
                _ => "other",
            },
            Self::Irish => match count {
                1 => "one",
                2 => "two",
                3..=6 => "few",
                7..=10 => "many",
                _ => "other",
            },
            Self::Welsh => match count {
                0 => "zero",
                1 => "one",
                2 => "two",
                3 => "few",
                6 => "many",
                _ => "other",
            },
        }
    }
}

/// Metadata for a shipped language, compiled from `locales/languages.json`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Language {
    pub code: &'static str,
    pub native_name: &'static str,
    pub plural: PluralRule,
    /// Turkish and Azerbaijani uppercase `i` to dotted `İ`.
    pub dotted_i: bool,
    pub compact_decimal: char,
    pub compact_units: [&'static str; 4],
    /// Representative letters used to check whether a chosen font covers this
    /// language's script.
    pub sample_letters: &'static str,
    /// Whether this language's script is covered by the Launcher theme's
    /// European-subsetted bundled fonts.
    pub european_script: bool,
    /// Percentage of English base keys translated in `locales/<code>.json`.
    pub completion_percent: u8,
}

include!(concat!(env!("OUT_DIR"), "/languages.rs"));

const ENGLISH: &str = "en";

/// Returns the raw JSON contents of the shipped language at `index` in
/// [`SHIPPED`].
#[cfg(feature = "locale-strings")]
pub fn raw_strings(index: usize) -> Option<&'static str> {
    SHIPPED_STRINGS.get(index).copied()
}

/// The language to use while `chosen` is the setting. One that Quadrant doesn't
/// have is English, since somebody asked for something else than the system's.
pub fn for_setting(chosen: Option<&str>) -> &'static str {
    match chosen.map(str::trim).filter(|code| !code.is_empty()) {
        Some(code) => shipped(code).unwrap_or(ENGLISH),
        None => of_system(),
    }
}

/// The language for who has chosen none.
pub fn of_system() -> &'static str {
    // A test reads the same texts on every computer.
    if cfg!(any(test, feature = "test-support")) {
        return ENGLISH;
    }
    first_shipped(sys_locale::get_locales())
}

fn first_shipped(wanted: impl Iterator<Item = String>) -> &'static str {
    wanted
        .into_iter()
        .find_map(|code| shipped(&code))
        .unwrap_or(ENGLISH)
}

/// Matches a BCP-47 or POSIX locale tag against [`SHIPPED`].
pub fn shipped(code: &str) -> Option<&'static str> {
    match_in(code, SHIPPED.iter().map(|language| language.code))
}

/// Resolves `code` (BCP-47 or POSIX, such as `pt_BR.UTF-8` or `zh-Hans`)
/// against `available`, preferring exact tags, then script/region aliases,
/// then the base language, then a regional variant of the base language.
fn match_in<'a>(code: &str, available: impl Iterator<Item = &'a str> + Clone) -> Option<&'a str> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (without_encoding, modifier) = match trimmed.split_once('@') {
        Some((before, after)) => (before, Some(after)),
        None => (trimmed, None),
    };
    let clean = without_encoding.split('.').next()?.trim();
    if clean.is_empty() {
        return None;
    }
    let normalized = clean.replace('_', "-");
    let find = |target: &str| {
        available
            .clone()
            .find(|each| each.eq_ignore_ascii_case(target))
    };

    if modifier.is_some_and(|m| m.eq_ignore_ascii_case("latin"))
        && let Some(found) = find(&format!(
            "{}-Latn",
            normalized.split('-').next().unwrap_or("")
        ))
    {
        return Some(found);
    }

    if let Some(exact) = find(&normalized) {
        return Some(exact);
    }

    let lower = normalized.to_ascii_lowercase();
    for alias in aliases(&lower) {
        if let Some(found) = find(alias) {
            return Some(found);
        }
    }

    let base = normalized.split('-').next()?;
    if let Some(exact_base) = find(base) {
        return Some(exact_base);
    }

    let prefix = format!("{}-", base.to_ascii_lowercase());
    available
        .clone()
        .find(|each| each.to_ascii_lowercase().starts_with(&prefix))
}

/// Script and region aliases for languages whose variants differ by script or
/// region in `locales/languages.json`.
fn aliases(lower: &str) -> &'static [&'static str] {
    if lower.starts_with("zh-hans") || matches!(lower, "zh-cn" | "zh-sg") {
        return &["zh-CN"];
    }
    if lower.starts_with("zh-hant") || matches!(lower, "zh-tw" | "zh-hk" | "zh-mo") {
        return &["zh-TW"];
    }
    if lower == "no" || lower.starts_with("no-") || lower.starts_with("nb-") {
        return &["nb"];
    }
    if matches!(
        lower,
        "es-419"
            | "es-ar"
            | "es-bo"
            | "es-cl"
            | "es-co"
            | "es-cr"
            | "es-cu"
            | "es-do"
            | "es-ec"
            | "es-gt"
            | "es-hn"
            | "es-mx"
            | "es-ni"
            | "es-pa"
            | "es-pe"
            | "es-pr"
            | "es-py"
            | "es-sv"
            | "es-uy"
            | "es-ve"
    ) {
        return &["es-419", "es"];
    }
    if lower.starts_with("sr-latn") || matches!(lower, "sr-me" | "sr-ba") {
        return &["sr-Latn", "sr"];
    }
    &[]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_language_of_the_system_that_quadrant_has_is_used() {
        for (system, language) in [
            (&["uk-UA", "en-US"][..], "uk"),
            (&["de-DE", "tr", "en"], "tr"),
            (&["tr_TR.UTF-8"], "tr"),
            (&["ukrainian", "C", "de"], "en"),
            (&[], "en"),
        ] {
            let system = system.iter().map(ToString::to_string);
            assert_eq!(first_shipped(system), language);
        }
    }

    #[test]
    fn a_choice_wins_over_the_system() {
        for (chosen, language) in [
            (Some("tr-TR"), "tr"),
            (Some("uk"), "uk"),
            (Some("xx"), "en"),
            (Some(" "), of_system()),
            (None, of_system()),
        ] {
            assert_eq!(for_setting(chosen), language, "{chosen:?}");
        }
    }

    #[test]
    fn regional_and_script_tags_match_precisely() {
        let available = [
            "en", "uk", "tr", "es", "es-419", "pt-BR", "pt-PT", "zh-CN", "zh-TW", "nb", "sr",
            "sr-Latn",
        ];
        let resolve = |tag| match_in(tag, available.into_iter());

        assert_eq!(resolve("pt_BR.UTF-8"), Some("pt-BR"));
        assert_eq!(resolve("pt-PT"), Some("pt-PT"));
        assert_eq!(resolve("pt"), Some("pt-BR"));
        assert_eq!(resolve("zh-Hans-CN"), Some("zh-CN"));
        assert_eq!(resolve("zh-SG"), Some("zh-CN"));
        assert_eq!(resolve("zh-Hant"), Some("zh-TW"));
        assert_eq!(resolve("zh-HK"), Some("zh-TW"));
        assert_eq!(resolve("es-MX"), Some("es-419"));
        assert_eq!(resolve("es-ES"), Some("es"));
        assert_eq!(resolve("no_NO.UTF-8"), Some("nb"));
        assert_eq!(resolve("sr_RS@latin"), Some("sr-Latn"));
        assert_eq!(resolve("sr-RS"), Some("sr"));
        assert_eq!(resolve("fr-FR"), None);
    }

    #[test]
    fn plural_rules_match_cldr_cardinals() {
        assert_eq!(
            [0, 1, 2, 5].map(|n| PluralRule::OneOther.category(n)),
            ["other", "one", "other", "other"]
        );
        assert_eq!(
            [0, 1, 2, 5].map(|n| PluralRule::OneZeroOther.category(n)),
            ["one", "one", "other", "other"]
        );
        assert_eq!(
            [0, 1, 2, 100].map(|n| PluralRule::Other.category(n)),
            ["other", "other", "other", "other"]
        );
        assert_eq!(
            [0, 1, 2, 4, 5, 11, 12, 21, 22, 25].map(|n| PluralRule::EastSlavic.category(n)),
            [
                "many", "one", "few", "few", "many", "many", "many", "one", "few", "many"
            ]
        );
        assert_eq!(
            [0, 1, 2, 4, 5, 12, 21, 22].map(|n| PluralRule::Polish.category(n)),
            ["many", "one", "few", "few", "many", "many", "many", "few"]
        );
        assert_eq!(
            [0, 1, 2, 4, 5].map(|n| PluralRule::WestSlavic.category(n)),
            ["other", "one", "few", "few", "other"]
        );
        assert_eq!(
            [0, 1, 2, 19, 20, 101].map(|n| PluralRule::Romanian.category(n)),
            ["few", "one", "few", "few", "other", "few"]
        );
        assert_eq!(
            [0, 1, 2, 11, 21, 22].map(|n| PluralRule::Lithuanian.category(n)),
            ["other", "one", "few", "other", "one", "few"]
        );
        assert_eq!(
            [0, 1, 2, 10, 11, 21].map(|n| PluralRule::Latvian.category(n)),
            ["zero", "one", "other", "zero", "zero", "one"]
        );
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 101, 102, 103].map(|n| PluralRule::Slovenian.category(n)),
            [
                "other", "one", "two", "few", "few", "other", "one", "two", "few"
            ]
        );
        assert_eq!(
            [0, 1, 2, 3, 10, 11, 99, 100].map(|n| PluralRule::Arabic.category(n)),
            ["zero", "one", "two", "few", "few", "many", "many", "other"]
        );
    }

    #[test]
    fn shipped_always_starts_with_english() {
        assert_eq!(SHIPPED[0].code, "en");
        assert_eq!(SHIPPED[0].completion_percent, 100);
        assert!(
            SHIPPED
                .iter()
                .all(|l| l.completion_percent >= MIN_COMPLETION_PERCENT)
        );
    }
}
