//! `config.json`, which holds the settings and is shared by every Quadrant
//! process on the data folder.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Context as _;
use chrono::{SecondsFormat, Utc};
use quadrant_core::{
    Result,
    error::ErrorCode,
    fs::{lock_file, write_file_atomically},
    ports::SettingsStore,
    settings::{self, Values},
};
use serde_json::Value;

/// The values in `config.json`. Clones share what was last read of it.
#[derive(Clone)]
pub(crate) struct ConfigStore {
    path: PathBuf,
    cached: Arc<Mutex<CachedValues>>,
}

/// The values as last read or written, with the file's stamp at that time.
#[derive(Default)]
struct CachedValues {
    values: Values,
    stamp: Option<FileStamp>,
}

/// What a file's metadata says about its contents. `None` when the file
/// does not exist.
type FileStamp = Option<(SystemTime, u64)>;

/// A file changed this recently may change again within the timestamp
/// granularity of some file systems, so its stamp proves nothing yet.
const STAMP_SETTLE_TIME: Duration = Duration::from_secs(2);

impl ConfigStore {
    pub(crate) fn open(path: PathBuf) -> Result<Self> {
        let store = Self {
            path,
            cached: Arc::new(Mutex::new(CachedValues::default())),
        };
        let values = store.load_or_set_aside()?;
        store.lock_cached()?.values = values;
        Ok(store)
    }

    /// Changes the settings for the person using Quadrant, in one write. The
    /// settings clock moves if that edits a synced setting, so settings sync
    /// takes the copy here as the newest. What Quadrant stores by itself, such
    /// as defaults or a pulled cloud copy, is a plain [`Self::edit`].
    pub(crate) fn change(&self, change: impl FnOnce(&mut Values)) -> Result<()> {
        self.edit(|values| {
            let before = values.clone();
            change(values);
            if settings::is_edit(&before, values) {
                let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
                settings::LAST_SETTINGS_UPDATED.write(values, now);
            }
        })
    }

    /// The data folder, where this is kept.
    #[cfg(feature = "launcher")]
    pub(crate) fn folder(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new(""))
    }

    pub(crate) fn minecraft_folder(&self) -> Result<PathBuf> {
        Ok(self.get(&settings::MC_FOLDER)?.into())
    }

    fn lock_cached(&self) -> Result<MutexGuard<'_, CachedValues>> {
        self.cached
            .lock()
            .map_err(|_| anyhow::Error::from(ErrorCode::Busy))
    }

    /// The values on disk. A file that does not parse (a bad hand edit) is
    /// moved aside to `<name>.corrupt-<unix ms>` and the store starts empty, so
    /// the host fills in defaults instead of failing to start.
    fn load_or_set_aside(&self) -> Result<Values> {
        let error = match Self::read_values_from_disk(&self.path) {
            Ok(values) => return Ok(values),
            Err(error) if error.downcast_ref::<serde_json::Error>().is_some() => error,
            Err(error) => return Err(error),
        };
        let _lock = self.lock_file()?;
        // Another process starting at the same time may have done this already.
        match Self::read_values_from_disk(&self.path) {
            Ok(values) => return Ok(values),
            Err(error) if error.downcast_ref::<serde_json::Error>().is_some() => {}
            Err(error) => return Err(error),
        }
        let file_name = self
            .path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let backup = self.path.with_file_name(format!(
            "{file_name}.corrupt-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
        ));
        fs::rename(&self.path, &backup)?;
        log::error!(
            "{error:#}. Moved it to {} and started from the defaults",
            backup.display()
        );
        Ok(Values::new())
    }

    pub(crate) fn read_values_from_disk(path: &Path) -> Result<Values> {
        let raw = match fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Values::new());
            }
            Err(error) => return Err(error.into()),
        };
        serde_json::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))
    }

    /// Held around every reload-modify-persist, so a write from another
    /// process sharing the data folder is never overwritten with an older copy.
    fn lock_file(&self) -> Result<fs::File> {
        let mut lock_path = self.path.clone().into_os_string();
        lock_path.push(".lock");
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        Ok(lock_file(Path::new(&lock_path))?)
    }

    fn stamp(&self) -> Result<FileStamp> {
        match fs::metadata(&self.path) {
            Ok(metadata) => Ok(Some((metadata.modified()?, metadata.len()))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn reload(&self, cached: &mut CachedValues) -> Result<()> {
        // The stamp is taken first, so a write landing during the read leaves
        // a stamp that no longer matches and the next read loads it.
        let stamp = self.stamp()?;
        // Do not let a failed reload turn the next write into an overwrite of
        // disk contents using a stale in-memory snapshot.
        cached.values = Self::read_values_from_disk(&self.path)?;
        cached.stamp = Some(stamp);
        Ok(())
    }

    /// Reloads only when the file changed since it was last read or written,
    /// so the many settings reads per command don't each parse config.json.
    fn refresh(&self, cached: &mut CachedValues) -> Result<()> {
        let stamp = self.stamp()?;
        let settled = stamp.is_none_or(|(modified, _)| {
            modified.elapsed().is_ok_and(|age| age >= STAMP_SETTLE_TIME)
        });
        if settled && cached.stamp == Some(stamp) {
            return Ok(());
        }
        self.reload(cached)
    }
}

impl SettingsStore for ConfigStore {
    fn get_value(&self, key: &str) -> Result<Option<Value>> {
        let mut cached = self.lock_cached()?;
        self.refresh(&mut cached)?;
        Ok(cached.values.get(key).cloned())
    }

    fn entries(&self) -> Result<Values> {
        let mut cached = self.lock_cached()?;
        self.refresh(&mut cached)?;
        Ok(cached.values.clone())
    }

    fn edit(&self, change: impl FnOnce(&mut Values)) -> Result<()> {
        let mut cached = self.lock_cached()?;
        let _lock = self.lock_file()?;
        self.reload(&mut cached)?;
        let mut values = cached.values.clone();
        change(&mut values);
        if values == cached.values {
            return Ok(());
        }
        write_file_atomically(&self.path, serde_json::to_vec_pretty(&values)?)?;
        cached.values = values;
        cached.stamp = Some(self.stamp()?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn updates_persist() {
        let temp_dir = tempdir().unwrap();
        let store = ConfigStore::open(temp_dir.path().join("config.json")).unwrap();
        store.set(&settings::MODRINTH, false).unwrap();
        let reloaded = ConfigStore::open(temp_dir.path().join("config.json")).unwrap();
        assert!(!reloaded.get(&settings::MODRINTH).unwrap());
    }

    #[test]
    fn an_unreadable_document_is_set_aside_and_the_store_starts_empty() {
        for document in ["[]", "null", "true", "42", "\"settings\"", "{\"mcFolder\":"] {
            let temp_dir = tempdir().unwrap();
            let path = temp_dir.path().join("config.json");
            fs::write(&path, document).unwrap();

            let store = ConfigStore::open(path.clone()).unwrap();

            assert!(store.entries().unwrap().is_empty(), "kept {document}");
            assert!(!path.exists());
            let backups: Vec<_> = fs::read_dir(temp_dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| {
                    path.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("config.json.corrupt-")
                })
                .collect();
            assert_eq!(backups.len(), 1);
            assert_eq!(fs::read_to_string(&backups[0]).unwrap(), document);

            store.set(&settings::MODRINTH, false).unwrap();
            let reloaded = ConfigStore::open(path).unwrap();
            assert!(!reloaded.get(&settings::MODRINTH).unwrap());
        }
    }

    #[test]
    fn stores_sharing_a_file_keep_each_others_writes() {
        let temp_dir = tempdir().unwrap();
        let path = temp_dir.path().join("config.json");
        // Separate stores have separate in-process locks, like two processes.
        let stores = [
            ConfigStore::open(path.clone()).unwrap(),
            ConfigStore::open(path.clone()).unwrap(),
        ];
        std::thread::scope(|scope| {
            for (index, store) in stores.iter().enumerate() {
                scope.spawn(move || {
                    for key in 0..40 {
                        store
                            .edit(|values| {
                                values.insert(format!("key-{index}-{key}"), json!(key));
                            })
                            .unwrap();
                    }
                });
            }
        });
        assert_eq!(
            ConfigStore::open(path).unwrap().entries().unwrap().len(),
            80
        );
    }

    #[test]
    fn the_file_is_read_again_only_when_it_changed() {
        let temp_dir = tempdir().unwrap();
        let path = temp_dir.path().join("config.json");
        let an_hour_ago = SystemTime::now() - Duration::from_secs(3600);
        let write_aged = |contents: &str, modified: SystemTime| {
            fs::write(&path, contents).unwrap();
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(modified)
                .unwrap();
        };
        write_aged(r#"{"mcFolder":"/a"}"#, an_hour_ago);
        let store = ConfigStore::open(path.clone()).unwrap();
        assert_eq!(store.get(&settings::MC_FOLDER).unwrap(), "/a");

        // Same size and time: the cached copy answers without a parse.
        write_aged(r#"{"mcFolder":"/b"}"#, an_hour_ago);
        assert_eq!(store.get(&settings::MC_FOLDER).unwrap(), "/a");

        // Another process's write moves the stamp.
        write_aged(
            r#"{"mcFolder":"/b"}"#,
            an_hour_ago + Duration::from_secs(60),
        );
        assert_eq!(store.get(&settings::MC_FOLDER).unwrap(), "/b");

        let other = ConfigStore::open(path.clone()).unwrap();
        other.set(&settings::MC_FOLDER, "/c".to_string()).unwrap();
        assert_eq!(store.get(&settings::MC_FOLDER).unwrap(), "/c");
        fs::remove_file(&path).unwrap();
        assert_eq!(store.get_value("mcFolder").unwrap(), None);
    }

    #[test]
    fn a_change_keeps_invalid_disk_contents() {
        let temp_dir = tempdir().unwrap();
        let path = temp_dir.path().join("config.json");
        let store = ConfigStore::open(path.clone()).unwrap();
        store.set(&settings::MODRINTH, true).unwrap();

        for document in ["{\"mcFolder\":", "[]"] {
            fs::write(&path, document).unwrap();
            assert!(store.set(&settings::CURSEFORGE, false).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), document);
        }

        fs::write(&path, r#"{"mcFolder":"/repaired/minecraft"}"#).unwrap();
        store.set(&settings::CURSEFORGE, false).unwrap();
        let repaired = ConfigStore::open(path).unwrap();
        assert_eq!(
            Value::Object(repaired.entries().unwrap()),
            json!({ "mcFolder": "/repaired/minecraft", "curseforge": false })
        );
    }

    #[test]
    fn entries_and_deletes_round_trip_across_instances() {
        let temp_dir = tempdir().unwrap();
        let path = temp_dir.path().join("config.json");

        let store = ConfigStore::open(path.clone()).unwrap();
        store
            .edit(|values| {
                settings::MC_FOLDER.write(values, "/tmp/mc".to_string());
                settings::LAST_PAGE.write(values, 3);
                settings::PRISM_LAUNCHER_FOLDER.write(values, Some("/tmp/prism".to_string()));
            })
            .unwrap();

        let reloaded = ConfigStore::open(path.clone()).unwrap();
        assert_eq!(
            Value::Object(reloaded.entries().unwrap()),
            json!({ "mcFolder": "/tmp/mc", "lastPage": 3, "prismLauncherFolder": "/tmp/prism" })
        );

        reloaded
            .set(&settings::PRISM_LAUNCHER_FOLDER, None)
            .unwrap();

        let after_delete = ConfigStore::open(path).unwrap();
        assert_eq!(
            Value::Object(after_delete.entries().unwrap()),
            json!({ "mcFolder": "/tmp/mc", "lastPage": 3 })
        );
    }

    #[test]
    fn a_change_that_could_not_be_written_is_forgotten() {
        let temp_dir = tempdir().unwrap();
        let path = temp_dir.path().join("config.json");
        let store = ConfigStore::open(path.clone()).unwrap();
        store.set(&settings::UI_SCALE, 110.into()).unwrap();
        // Old enough for the store to answer from memory afterwards.
        fs::File::options()
            .append(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();

        let aside = temp_dir.path().join("aside");
        let failed = store.edit(|values| {
            settings::UI_SCALE.write(values, 150.into());
            // Stands in for a disk that fails: no file can replace a folder.
            fs::rename(&path, &aside).unwrap();
            fs::create_dir(&path).unwrap();
        });
        assert!(failed.is_err());
        fs::remove_dir(&path).unwrap();
        fs::rename(&aside, &path).unwrap();

        assert_eq!(store.get(&settings::UI_SCALE).unwrap(), 110.into());
    }

    fn store_in(dir: &Path) -> ConfigStore {
        ConfigStore::open(dir.join("config.json")).unwrap()
    }

    fn set_value(key: &str, value: Value) -> impl FnOnce(&mut Values) {
        move |values| {
            values.insert(key.to_string(), value);
        }
    }

    /// The settings clock after `edit`, or `None` when the edit left it alone.
    fn clock_after(store: &ConfigStore, edit: impl FnOnce(&ConfigStore)) -> Option<String> {
        const UNTOUCHED: &str = "2001-02-03T04:05:06.789Z";
        store
            .edit(set_value("lastSettingsUpdated", json!(UNTOUCHED)))
            .unwrap();
        edit(store);
        let clock = store.get_value("lastSettingsUpdated").unwrap();
        let clock = clock.unwrap().as_str().unwrap().to_string();
        (clock != UNTOUCHED).then_some(clock)
    }

    #[test]
    fn changing_a_synced_setting_moves_the_settings_clock() {
        let temp_dir = tempdir().unwrap();
        let store = store_in(temp_dir.path());

        let set = clock_after(&store, |store| {
            store.change(set_value("silentNews", json!(true))).unwrap();
        });
        let removed = clock_after(&store, |store| {
            store
                .change(|values| {
                    values.remove("silentNews");
                })
                .unwrap();
        });

        for clock in [set, removed] {
            let clock = clock.expect("the change moves the clock");
            assert!(clock.starts_with("20") && clock.ends_with('Z'), "{clock}");
            assert_eq!(clock.len(), "2001-02-03T04:05:06.789Z".len(), "{clock}");
        }
        assert_eq!(store.get_value("silentNews").unwrap(), None);
    }

    #[test]
    fn several_settings_change_together() {
        let temp_dir = tempdir().unwrap();
        let store = store_in(temp_dir.path());

        let clock = clock_after(&store, |store| {
            store
                .change(|values| {
                    settings::LAST_PAGE.write(values, 2);
                    settings::UI_SCALE.write(values, 120.into());
                })
                .unwrap();
        });
        assert!(clock.is_some());
        assert_eq!(store.get(&settings::LAST_PAGE).unwrap(), 2);
        assert_eq!(store.get(&settings::UI_SCALE).unwrap(), 120.into());
    }

    #[test]
    fn changing_what_isnt_synced_leaves_the_settings_clock() {
        let temp_dir = tempdir().unwrap();
        let store = store_in(temp_dir.path());

        for key in [
            "lastPage",
            "lastPageName",
            "oauthState",
            "oauthVerifier",
            "mcFolder",
            "prismLauncherFolder",
            "lastUsedModpack",
            "channel",
        ] {
            let set = clock_after(&store, |store| {
                store.change(set_value(key, json!("value"))).unwrap();
            });
            let removed = clock_after(&store, |store| {
                store
                    .change(|values| {
                        values.remove(key);
                    })
                    .unwrap();
            });
            assert_eq!((set, removed), (None, None), "{key}");
        }
    }

    #[test]
    fn what_quadrant_stores_by_itself_leaves_the_settings_clock() {
        let temp_dir = tempdir().unwrap();
        let store = store_in(temp_dir.path());

        let clock = clock_after(&store, |store| store.initialize().unwrap());

        assert_eq!(clock, None);
        assert_eq!(store.get_value("silentNews").unwrap(), Some(json!(false)));
    }
}
