use std::sync::LazyLock;

use serde_json::{Map, Value};

type Strings = Map<String, Value>;

static ENGLISH: LazyLock<Strings> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../locales/en.json")).unwrap_or_default()
});

#[cfg(target_os = "linux")]
static SHIPPED: LazyLock<Vec<Strings>> = LazyLock::new(|| {
    (0..quadrant_core::language::SHIPPED.len())
        .map(|index| {
            quadrant_core::language::raw_strings(index)
                .and_then(|raw| serde_json::from_str(raw).ok())
                .unwrap_or_default()
        })
        .collect()
});

/// A language the desktop app ships. A terminal gets English; what shows on
/// the desktop gets the app's language.
#[derive(Clone, Copy)]
pub struct Language(
    #[cfg(target_os = "linux")] Option<usize>,
    #[cfg(not(target_os = "linux"))] (),
);

impl Language {
    #[cfg(target_os = "linux")]
    pub const ENGLISH: Self = Self(None);

    #[cfg(not(target_os = "linux"))]
    pub const ENGLISH: Self = Self(());

    /// The language to use while `locale` is the setting.
    #[cfg(target_os = "linux")]
    pub fn of(locale: Option<&str>) -> Self {
        let code = quadrant_core::language::for_setting(locale);
        let index = quadrant_core::language::SHIPPED
            .iter()
            .position(|lang| lang.code == code)
            .filter(|&index| index != 0);
        Self(index)
    }

    /// The text for an i18n key the desktop app ships, if it has one.
    pub fn translate(self, key: &str) -> Option<&'static str> {
        #[cfg(target_os = "linux")]
        if let Some(index) = self.0
            && let Some(text) = SHIPPED
                .get(index)
                .and_then(|strings| strings.get(key)?.as_str())
        {
            return Some(text);
        }
        ENGLISH.get(key)?.as_str()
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
