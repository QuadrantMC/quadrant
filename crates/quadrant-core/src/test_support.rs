//! What the tests of several modules share.

use std::{
    io::{Cursor, Write as _},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicUsize, Ordering},
    },
};
use tempfile::tempdir;

use httpmock::MockServer;
use once_cell::sync::Lazy;
use serde_json::Value;

use crate::{
    Result,
    events::HostEvent,
    fs::sha512_hex,
    game_dir::GameDir,
    http,
    models::{InstalledMod, InstalledModpack, ModLoader, ModSource, ModType, modpack_path},
    pack_dir::{PackDir, lock_packs},
    ports::{EventSink, SettingsStore},
    providers::curseforge_fingerprint,
    settings::Values,
};

/// Settings in memory.
#[derive(Default)]
pub(crate) struct MemorySettings {
    values: Mutex<Values>,
    writes: AtomicUsize,
}

impl MemorySettings {
    pub(crate) fn with(values: Value) -> Self {
        let Value::Object(values) = values else {
            panic!("settings are an object");
        };
        Self {
            values: values.into(),
            writes: Default::default(),
        }
    }

    pub(crate) fn writes(&self) -> usize {
        self.writes.load(Ordering::Relaxed)
    }
}

impl SettingsStore for MemorySettings {
    fn get_value(&self, key: &str) -> Result<Option<Value>> {
        Ok(self.values.lock().unwrap().get(key).cloned())
    }

    fn entries(&self) -> Result<Values> {
        Ok(self.values.lock().unwrap().clone())
    }

    fn edit(&self, change: impl FnOnce(&mut Values)) -> Result<()> {
        change(&mut self.values.lock().unwrap());
        self.writes.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

/// The events of whatever was handed it, in their order.
#[derive(Clone, Default)]
pub(crate) struct CollectingEvents(std::sync::Arc<Mutex<Vec<HostEvent>>>);

impl CollectingEvents {
    pub(crate) fn all(&self) -> Vec<HostEvent> {
        self.0.lock().unwrap().clone()
    }
}

impl EventSink for CollectingEvents {
    fn publish(&self, event: HostEvent) {
        self.0.lock().unwrap().push(event);
    }
}

static PROVIDER_HTTP_TEST_MUTEX: Lazy<tokio::sync::Mutex<()>> =
    Lazy::new(|| tokio::sync::Mutex::new(()));

const TEST_BASES: [&str; 3] = [
    "QUADRANT_TEST_MODRINTH_API_BASE",
    "QUADRANT_TEST_CURSEFORGE_API_BASE",
    "QUADRANT_TEST_PRISM_META_BASE",
];

/// A mock server that every request through an [`http::Api`] goes to instead of
/// the real one, for one test at a time and with nothing cached.
pub(crate) struct ProviderServer {
    server: MockServer,
    _turn: tokio::sync::MutexGuard<'static, ()>,
}

impl ProviderServer {
    pub(crate) async fn start() -> Self {
        let turn = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        http::clear_provider_http_cache().await;
        curseforge_fingerprint::clear_curseforge_fingerprint_cache().await;
        let server = MockServer::start();
        Self::answer_from(&server.base_url());
        Self {
            server,
            _turn: turn,
        }
    }

    /// Sends the requests that follow to `address`.
    pub(crate) fn answer_from(address: &str) {
        unsafe {
            for base in TEST_BASES {
                std::env::set_var(base, address);
            }
        }
    }
}

impl std::ops::Deref for ProviderServer {
    type Target = MockServer;

    fn deref(&self) -> &Self::Target {
        &self.server
    }
}

impl Drop for ProviderServer {
    fn drop(&mut self) {
        unsafe {
            for base in TEST_BASES {
                std::env::remove_var(base);
            }
        }
    }
}

static CACHE_ENV_TEST_MUTEX: Mutex<()> = Mutex::new(());

pub(crate) struct CacheDirGuard {
    _lock: MutexGuard<'static, ()>,
    _dir: tempfile::TempDir,
}

impl Drop for CacheDirGuard {
    fn drop(&mut self) {
        unsafe {
            std::env::remove_var("QUADRANT_TEST_CACHE_DIR");
        }
    }
}

/// An empty mod cache for one test at a time.
pub(crate) fn set_cache_dir() -> CacheDirGuard {
    let lock = CACHE_ENV_TEST_MUTEX
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = tempfile::tempdir().unwrap();
    unsafe {
        std::env::set_var("QUADRANT_TEST_CACHE_DIR", dir.path());
    }
    CacheDirGuard {
        _lock: lock,
        _dir: dir,
    }
}

/// Held by every test that says where the Quadrant API is.
pub(crate) static ACCOUNT_ENV_TEST_MUTEX: Mutex<()> = Mutex::new(());

/// Points the client at `base` until dropped, holding the lock every test
/// that reads the API base takes.
pub(crate) struct ApiBase(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

impl ApiBase {
    pub(crate) fn set(base: &str) -> Self {
        let guard = ACCOUNT_ENV_TEST_MUTEX
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::http::set_backend_base_url_override(Some(base)).unwrap();
        Self(guard)
    }
}

impl Drop for ApiBase {
    fn drop(&mut self) {
        crate::http::set_backend_base_url_override(None).unwrap();
    }
}

pub(crate) fn setup_mc_folder() -> (tempfile::TempDir, PathBuf) {
    let dir = tempdir().unwrap();
    let mc_folder = dir.path().join(".minecraft");
    std::fs::create_dir_all(mc_folder.join("modpacks")).unwrap();
    (dir, mc_folder)
}

pub(crate) fn online_mod(id: &str, download_url: String) -> InstalledMod {
    InstalledMod {
        id: id.to_string(),
        source: ModSource::Online,
        download_url,
        name: id.to_string(),
        download_count: 0,
        version: String::new(),
        mod_type: ModType::Unknown.into(),
        slug: String::new(),
        thumbnail_urls: Vec::new(),
        description: String::new(),
        license: String::new(),
        mod_icon_url: String::new(),
        sha512: None,
    }
}

/// A resource pack or shader from a link that ends in `file`, which is its id.
pub(crate) fn content(mod_type: ModType, file: &str) -> InstalledMod {
    InstalledMod {
        mod_type: mod_type.into(),
        ..online_mod(file, format!("https://example.invalid/{file}"))
    }
}

pub(crate) fn incoming(mods: Vec<InstalledMod>) -> InstalledModpack {
    InstalledModpack {
        mod_config_version: "2".to_string(),
        quadrant_version: String::new(),
        name: "alpha".to_string(),
        version: "1.20.1".to_string(),
        mod_loader: ModLoader::Fabric,
        mods,
        server: None,
    }
}

pub(crate) fn hashed(mod_: InstalledMod, contents: &[u8]) -> InstalledMod {
    InstalledMod {
        sha512: Some(sha512_hex(contents)),
        ..mod_
    }
}

pub(crate) fn seed_pack(
    mc_folder: &Path,
    mods: Vec<InstalledMod>,
    files: &[(&str, &str)],
) -> String {
    seed_pack_named(mc_folder, "alpha", mods, files)
}

pub(crate) fn seed_pack_named(
    mc_folder: &Path,
    name: &str,
    mods: Vec<InstalledMod>,
    files: &[(&str, &str)],
) -> String {
    let folder = modpack_path(mc_folder, name);
    std::fs::create_dir_all(&folder).unwrap();
    let manifest = serde_json::to_string_pretty(&InstalledModpack {
        mod_config_version: "2".to_string(),
        quadrant_version: String::new(),
        name: name.to_string(),
        version: "1.20.1".to_string(),
        mod_loader: ModLoader::Fabric,
        mods,
        server: None,
    })
    .unwrap();
    std::fs::write(folder.join("modConfigV2.json"), &manifest).unwrap();
    for (name, contents) in files {
        let file = folder.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, contents).unwrap();
    }
    manifest
}

/// The Minecraft folder with the resource packs `files` of the modpack applied
/// to it.
pub(crate) fn game_with_packs(mc_folder: &Path, files: &[(&str, &str)]) -> GameDir {
    let files: Vec<_> = files
        .iter()
        .map(|(name, text)| (format!("resourcepacks/{name}"), *text))
        .collect();
    let files: Vec<_> = files.iter().map(|(name, text)| (&**name, *text)).collect();
    seed_pack_named(mc_folder, "of-game", Vec::new(), &files);
    let game = GameDir::minecraft(mc_folder);
    let pack = PackDir::at(mc_folder, "of-game");
    game.link(&pack.lock().unwrap(), &pack).unwrap();
    game
}

/// The resource packs that stay in the Minecraft folder without its modpack.
pub(crate) fn without_its_modpack(mc_folder: &Path) -> Vec<String> {
    let game = GameDir::minecraft(mc_folder);
    game.unlink(&lock_packs(mc_folder).unwrap()).unwrap();
    let entries = std::fs::read_dir(mc_folder.join("resourcepacks")).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

pub(crate) fn read_manifest(mc_folder: &Path, name: &str) -> InstalledModpack {
    serde_json::from_slice(
        &std::fs::read(modpack_path(mc_folder, name).join("modConfigV2.json")).unwrap(),
    )
    .unwrap()
}

/// Writes a manifest as another app sharing the game folder would.
pub(crate) fn write_manifest(mc_folder: &Path, manifest: &InstalledModpack) {
    std::fs::write(
        modpack_path(mc_folder, &manifest.name).join("modConfigV2.json"),
        serde_json::to_string_pretty(manifest).unwrap(),
    )
    .unwrap();
}

/// A zip archive with one stored entry per name.
pub(crate) fn zip_with(names: &[&str]) -> Vec<u8> {
    let files: Vec<_> = names
        .iter()
        .map(|name| (*name, &[b'q'; 2048][..]))
        .collect();
    zip_of(&files)
}

/// A zip archive of these files, stored.
pub(crate) fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .last_modified_time(zip::DateTime::default());
    for (name, contents) in files {
        zip.start_file(*name, options).unwrap();
        zip.write_all(contents).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// A jar of a Fabric mod.
pub(crate) fn jar_bytes() -> Vec<u8> {
    zip_with(&["fabric.mod.json", "com/example/Mod.class"])
}
