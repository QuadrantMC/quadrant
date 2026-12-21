//! Every config write the app makes, so settings sync sees it.
//!
//! Settings sync (`quadrant_settings_sync.rs` in quadrant-core) pushes the
//! local settings when their `lastSettingsUpdated` is newer than the cloud
//! copy's and pulls them when it is older. Like the desktop app
//! (`settingsSync.ts`), only a user's edit of a synced setting moves that
//! clock: a page change, a sign-in's OAuth state or a remembered folder
//! would make the local copy look newer than the cloud one, and the next
//! sync would push it over another device's changes. The host never moves
//! it, so the app has to. `clippy.toml` keeps the host's own setters out of
//! every other module.

use anyhow::Result;
use chrono::{SecondsFormat, Utc};
use quadrant_core::account::quadrant_settings_sync::SYNCED_KEYS;
use quadrant_host::QuadrantHost;
use serde_json::Value;

const LAST_SETTINGS_UPDATED: &str = "lastSettingsUpdated";

pub fn set(host: &QuadrantHost, key: &str, value: Value) -> Result<()> {
    #[expect(clippy::disallowed_methods, reason = "the one writer")]
    host.set_config_value(key, value)?;
    touch(host, key)
}

pub fn unset(host: &QuadrantHost, key: &str) -> Result<()> {
    #[expect(clippy::disallowed_methods, reason = "the one writer")]
    host.remove_config_value(key)?;
    touch(host, key)
}

/// Synced, minus the keys that track navigation rather than an edit.
fn moves_settings_clock(key: &str) -> bool {
    SYNCED_KEYS.contains(&key) && !matches!(key, "lastPage" | "lastPageName")
}

fn touch(host: &QuadrantHost, key: &str) -> Result<()> {
    if !moves_settings_clock(key) {
        return Ok(());
    }
    #[expect(clippy::disallowed_methods, reason = "the one writer")]
    host.set_config_value(LAST_SETTINGS_UPDATED, Value::String(now()))
}

/// The update channel used to live in its own `updateConfig.json`. The
/// desktop app folds it into the config on startup; an install that goes
/// from an old Quadrant straight to this app needs the same.
pub fn migrate_legacy_channel(host: &QuadrantHost) -> Result<()> {
    if host.get_config_value("channel")?.is_some() {
        return Ok(());
    }
    let legacy = host.options().data_dir.join("updateConfig.json");
    let Ok(contents) = std::fs::read_to_string(&legacy) else {
        return Ok(());
    };
    let channel = serde_json::from_str::<Value>(&contents)
        .ok()
        .and_then(|json| json.get("channel").cloned());
    match channel {
        Some(channel) => set(host, "channel", channel),
        None => Ok(()),
    }
}

/// What JavaScript's `new Date().toISOString()` writes: UTC, milliseconds,
/// a `Z`.
fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use quadrant_host::QuadrantHostOptions;

    #[test]
    fn the_legacy_channel_moves_into_the_config_once() {
        let temp = tempfile::tempdir().unwrap();
        let mut options = QuadrantHostOptions::new(temp.path().join("data"), "", "", "");
        options.mc_folder = Some(temp.path().join("mc"));
        options.keyring_service_name = "quadrant-gpui-tests".into();
        let host = QuadrantHost::new(options).unwrap();
        host.init_config().unwrap();
        let channel = || host.get_config_value("channel").unwrap();
        unset(&host, "channel").unwrap();

        migrate_legacy_channel(&host).unwrap();
        assert_eq!(channel(), None, "no legacy file, nothing to move");

        let legacy = temp.path().join("data").join("updateConfig.json");
        std::fs::write(&legacy, r#"{"channel":"preview"}"#).unwrap();
        migrate_legacy_channel(&host).unwrap();
        assert_eq!(channel(), Some("preview".into()));

        std::fs::write(&legacy, r#"{"channel":"stable"}"#).unwrap();
        migrate_legacy_channel(&host).unwrap();
        assert_eq!(channel(), Some("preview".into()), "a set channel wins");
    }

    #[test]
    fn only_edits_of_synced_settings_move_the_clock() {
        let temp = tempfile::tempdir().unwrap();
        let mut options = QuadrantHostOptions::new(temp.path().join("data"), "", "", "");
        options.mc_folder = Some(temp.path().join("mc"));
        options.keyring_service_name = "quadrant-gpui-tests".into();
        let host = QuadrantHost::new(options).unwrap();
        host.init_config().unwrap();
        let stamp = || {
            host.get_config_value(LAST_SETTINGS_UPDATED)
                .unwrap()
                .and_then(|value| value.as_str().map(str::to_string))
                .unwrap()
        };

        let before = stamp();
        std::thread::sleep(std::time::Duration::from_millis(5));
        set(&host, "clipIcons", false.into()).unwrap();
        let after_set = stamp();
        assert!(after_set > before, "{after_set} after {before}");
        // `2026-11-05T12:34:56.789Z`, as `toISOString` writes it.
        assert_eq!(after_set.len(), 24, "{after_set}");
        assert!(after_set.ends_with('Z'));
        assert!(chrono::DateTime::parse_from_rfc3339(&after_set).is_ok());

        std::thread::sleep(std::time::Duration::from_millis(5));
        unset(&host, "clipIcons").unwrap();
        assert!(stamp() > after_set);

        set(
            &host,
            LAST_SETTINGS_UPDATED,
            "2020-01-01T00:00:00.000Z".into(),
        )
        .unwrap();
        assert_eq!(stamp(), "2020-01-01T00:00:00.000Z");

        for key in [
            "lastPageName",
            "oauthState",
            "mcFolder",
            "locale",
            "searchFilters",
        ] {
            set(&host, key, "x".into()).unwrap();
            unset(&host, key).unwrap();
            assert_eq!(stamp(), "2020-01-01T00:00:00.000Z", "{key} moved the clock");
        }
        set(&host, "colorTheme", "quadrant".into()).unwrap();
        assert!(stamp().as_str() > "2020-01-01T00:00:00.000Z");
    }
}
