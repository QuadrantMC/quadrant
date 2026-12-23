use std::sync::LazyLock;

use serde_json::{Map, Value};

static ENGLISH: LazyLock<Map<String, Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../locales/en.json")).unwrap_or_default()
});

/// The English text for an i18n key the desktop app ships, if it has one.
pub fn translate(key: &str) -> Option<&'static str> {
    ENGLISH.get(key).and_then(Value::as_str)
}

/// The text to show for a failed operation, as the desktop app words it.
pub fn describe(error: anyhow::Error) -> String {
    match quadrant_core::error::describe(error, translate) {
        Ok(text) => text.to_string(),
        Err(words) if words.is_empty() => translate("errorUnknownNoDetails")
            .unwrap_or("Something went wrong.")
            .to_string(),
        Err(words) => words,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use quadrant_core::error::ErrorCode;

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
