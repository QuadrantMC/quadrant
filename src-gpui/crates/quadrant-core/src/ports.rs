//! What a host has to provide.

use crate::{
    Result,
    events::HostEvent,
    settings::{self, Setting, SettingValue, Values},
};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Where `config.json`'s values are kept. [`crate::settings`] declares the
/// settings among them, which [`Self::get`] and [`Self::set`] take.
///
/// Hosts should keep the current key names if they want compatibility with the
/// existing Quadrant app data format.
pub trait SettingsStore {
    fn get_value(&self, key: &str) -> Result<Option<Value>>;
    fn entries(&self) -> Result<Values>;

    /// Makes `change` in one write: other readers and writers see all of it or
    /// nothing, and so does the disk when it fails.
    fn edit(&self, change: impl FnOnce(&mut Values)) -> Result<()>;

    /// Stores a first value for every setting that has none, or one of another
    /// type, in one write. A host calls it before anything reads a setting.
    /// A setting whose being unset means something stays unset.
    fn initialize(&self) -> Result<()> {
        if settings::missing_from(&self.entries()?).is_empty() {
            return Ok(());
        }
        self.edit(|values| values.extend(settings::missing_from(values)))
    }

    fn get<T: SettingValue>(&self, setting: &Setting<T>) -> Result<T> {
        Ok(setting.parse(self.get_value(setting.key)?.as_ref()))
    }

    fn set<T: SettingValue>(&self, setting: &Setting<T>, value: T) -> Result<()> {
        self.edit(|values| setting.write(values, value))
    }
}

/// Secret persistence for tokens and other sensitive values.
pub trait SecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<String>>;
    fn set_secret(&self, key: &str, value: &str) -> Result<()>;
    fn delete_secret(&self, key: &str) -> Result<()>;
}

/// Takes the events the backend publishes. It never fails, because work already
/// done must not fail over a progress report.
pub trait EventSink {
    fn publish(&self, event: HostEvent);
}

/// Opening things and asking for a path, for a host to do. Only the retired
/// Tauri app uses it, and it goes with that app.
pub trait Shell {
    fn open_url(&self, url: &str) -> Result<()>;
    fn open_path(&self, path: &Path) -> Result<()>;
    fn choose_export_path(&self, suggested_name: &str) -> Result<Option<PathBuf>>;
}
