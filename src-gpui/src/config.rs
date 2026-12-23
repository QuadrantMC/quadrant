//! The one-time move of a setting an older Quadrant kept in a file of its own.

use anyhow::Result;
use quadrant_host::QuadrantHost;
use serde_json::Value;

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
        Some(channel) => host.set_config_value("channel", channel),
        None => Ok(()),
    }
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
        host.remove_config_value("channel").unwrap();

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
}
