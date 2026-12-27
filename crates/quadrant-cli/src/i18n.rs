use std::sync::LazyLock;

use serde_json::{Map, Value};

type Strings = LazyLock<Map<String, Value>>;

static ENGLISH: Strings = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../locales/en.json")).unwrap_or_default()
});
#[cfg(target_os = "linux")]
static UKRAINIAN: Strings = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../locales/uk.json")).unwrap_or_default()
});
#[cfg(target_os = "linux")]
static TURKISH: Strings = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../locales/tr.json")).unwrap_or_default()
});

/// A language the desktop app ships. A terminal gets English; what shows on
/// the desktop gets the app's language.
#[derive(Clone, Copy)]
pub struct Language(&'static Strings);

impl Language {
    pub const ENGLISH: Self = Self(&ENGLISH);

    /// The language a `locale` setting names, or English.
    #[cfg(target_os = "linux")]
    pub fn of(locale: Option<&str>) -> Self {
        match locale.and_then(|code| code.split(['-', '_']).next()) {
            Some("uk") => Self(&UKRAINIAN),
            Some("tr") => Self(&TURKISH),
            _ => Self::ENGLISH,
        }
    }

    /// The text for an i18n key the desktop app ships, if it has one.
    pub fn translate(self, key: &str) -> Option<&'static str> {
        [self.0, &ENGLISH]
            .iter()
            .find_map(|strings| strings.get(key)?.as_str())
    }

    /// The text for `key`, or `key` itself when there is none.
    #[cfg(target_os = "linux")]
    pub fn text(self, key: &'static str) -> &'static str {
        self.translate(key).unwrap_or(key)
    }

    /// The text to show for a failed operation, as the desktop app words it.
    pub fn describe(self, error: anyhow::Error) -> String {
        match quadrant_core::error::describe(error, |key| self.translate(key)) {
            Ok(text) => text.to_string(),
            Err(words) if words.is_empty() => self
                .translate("errorUnknownNoDetails")
                .unwrap_or("Something went wrong.")
                .to_string(),
            Err(words) => words,
        }
    }
}

/// [`Language::describe`] for a terminal.
pub fn describe(error: anyhow::Error) -> String {
    Language::ENGLISH.describe(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use quadrant_core::error::ErrorCode;

    #[test]
    #[cfg(target_os = "linux")]
    fn the_desktop_gets_the_apps_language() {
        for (locale, applied) in [
            (Some("uk"), "Встановлено"),
            (Some("tr-TR"), "Uygulandı"),
            (Some("xx"), "Applied"),
            (None, "Applied"),
        ] {
            assert_eq!(Language::of(locale).text("applied"), applied, "{locale:?}");
        }
        assert_eq!(
            Language::of(Some("tr")).describe(ErrorCode::ModpackMissing.into()),
            "O modpack artık mevcut değil."
        );
    }

    #[test]
    fn failures_read_as_the_app_words_them_or_in_their_own_words() {
        assert_eq!(
            describe(ErrorCode::CloudSyncNewer.into()),
            "The cloud copy of that modpack is newer than the one on this computer."
        );
        assert_eq!(
            describe(anyhow!("failed to parse config.json")),
            "failed to parse config.json"
        );
        assert_eq!(
            describe(anyhow!("  ")),
            "Something went wrong. Please try again."
        );
    }
}
