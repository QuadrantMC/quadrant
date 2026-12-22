//! Reading config values, and turning what someone typed into one.

use anyhow::Result;
use quadrant_host::QuadrantHost;
use serde_json::Value;

pub fn get_string(host: &QuadrantHost, key: &str) -> Result<Option<String>> {
    Ok(host
        .get_config_value(key)?
        .and_then(|value| value.as_str().map(str::to_string)))
}

pub fn get_bool(host: &QuadrantHost, key: &str) -> Result<Option<bool>> {
    Ok(host
        .get_config_value(key)?
        .and_then(|value| value.as_bool()))
}

/// Settings the app stores as text even when the text looks like JSON, such
/// as a `1.21` version. Keys missing from a fresh config are listed too.
const TEXT_KEYS: &[&str] = &[
    "channel",
    "hardwareId",
    "lastPageName",
    "lastRSSfetched",
    "lastSettingsUpdated",
    "lastUsedAPI",
    "lastUsedModpack",
    "lastUsedVersion",
    "locale",
    "mcFolder",
    "oauthState",
    "oauthVerifier",
    "prismLauncherFolder",
];

/// Turns a typed value into what gets stored. JSON literals (`true`, `3`,
/// `{"a":1}`) are stored as JSON and anything else as text, except that a
/// text setting stays text.
pub fn parse_value(key: &str, raw: &str, current: Option<&Value>) -> Value {
    let is_text = TEXT_KEYS.contains(&key) || matches!(current, Some(Value::String(_)));
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::String(text)) => Value::String(text),
        Ok(value) if !is_text => value,
        _ => Value::String(raw.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn json_literals_parse_for_new_or_non_string_keys() {
        assert_eq!(parse_value("devMode", "true", None), json!(true));
        assert_eq!(parse_value("uiScale", "150", Some(&json!(100))), json!(150));
        assert_eq!(parse_value("custom", r#"{"a":1}"#, None), json!({"a": 1}));
        assert_eq!(
            parse_value("custom", "hello there", None),
            json!("hello there")
        );
    }

    #[test]
    fn string_keys_stay_strings() {
        assert_eq!(parse_value("lastUsedVersion", "1.21", None), json!("1.21"));
        assert_eq!(
            parse_value("custom", "1.21", Some(&json!("1.20.1"))),
            json!("1.21")
        );
        assert_eq!(parse_value("channel", "true", None), json!("true"));
        assert_eq!(
            parse_value("custom", r#""quoted""#, Some(&json!("x"))),
            json!("quoted")
        );
    }
}
