//! How the app is started again: the `appPaths` setting, where the running
//! install records itself, and the marker that tells a launch which app
//! started it.
//!
//! Quadrant-Native, the app that became Quadrant, reads
//! `{"appPaths": {"quadrant": "..."}}` at startup: an install left behind
//! hands its launches to the one recorded there.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::{Map, Value};

use crate::{QuadrantHost, Result};

pub const KEY: &str = "appPaths";
/// Tells a launch which app started it, and why: [`Launch`].
const LAUNCH: &str = "QUADRANT_LAUNCH";

/// Who started this launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    /// The user, a link or the login item.
    Direct,
    /// The app it replaces, which is quitting. Its single
    /// instance claim takes the socket over rather than handing its links to
    /// the app that started it.
    Handoff,
}

impl Launch {
    /// Reads this launch's marker and removes it from the environment, so the
    /// processes this app starts later (a browser that opens a link back into
    /// it) don't inherit it. Call it first thing in `main`, before any thread
    /// starts.
    pub fn take() -> Launch {
        let launch = match std::env::var(LAUNCH).as_deref() {
            Ok("handoff") => Launch::Handoff,
            _ => Launch::Direct,
        };
        // SAFETY: called before other threads read or write the environment.
        unsafe { std::env::remove_var(LAUNCH) };
        launch
    }

    fn value(self) -> Option<&'static str> {
        match self {
            Launch::Direct => None,
            Launch::Handoff => Some("handoff"),
        }
    }

    /// Marks  as started by this kind of launch.
    pub fn mark(self, command: &mut Command) -> &mut Command {
        match self.value() {
            Some(value) => command.env(LAUNCH, value),
            None => command.env_remove(LAUNCH),
        }
    }
}

/// The file to start the running app again with: the AppImage rather than
/// the binary mounted from it, which is gone once it quits.
pub fn current_executable() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
}

/// Remembers `path` as Quadrant's. An install records itself at startup.
///
/// The path belongs to this machine, so, like `hardwareId`, it isn't synced
/// and doesn't bump `lastSettingsUpdated`. Writes only on a change.
pub fn record(host: &QuadrantHost, path: &Path) -> Result<()> {
    let mut paths = match host.get_config_value(KEY)? {
        Some(Value::Object(paths)) => paths,
        _ => Map::new(),
    };
    let path = Value::from(path.to_string_lossy());
    if paths.get("quadrant") == Some(&path) {
        return Ok(());
    }
    paths.insert("quadrant".to_string(), path);
    host.set_config_value(KEY, Value::Object(paths))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::QuadrantHostOptions;

    #[test]
    fn record_keeps_only_the_latest_path_and_leaves_sync_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut options = QuadrantHostOptions::new(dir.path().join("data"), "", "", "");
        options.mc_folder = Some(dir.path().join("mc"));
        options.keyring_service_name = "quadrant-host-app-paths-test".into();
        let host = QuadrantHost::new(options).unwrap();
        host.init_config().unwrap();
        let stamp = host.get_config_value("lastSettingsUpdated").unwrap();

        record(&host, Path::new("/opt/quadrant")).unwrap();
        record(&host, Path::new("/opt/quadrant2")).unwrap();
        assert_eq!(
            host.get_config_value(KEY).unwrap(),
            Some(json!({"quadrant": "/opt/quadrant2"}))
        );
        assert_eq!(host.get_config_value("lastSettingsUpdated").unwrap(), stamp);
    }
}
