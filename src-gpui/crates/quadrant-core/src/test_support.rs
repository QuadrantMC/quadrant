//! What the tests of several modules share.

use std::sync::{
    Mutex, MutexGuard,
    atomic::{AtomicUsize, Ordering},
};

use httpmock::MockServer;
use once_cell::sync::Lazy;
use serde_json::Value;

use crate::{
    Result,
    events::HostEvent,
    http,
    mc_mod::curseforge,
    ports::{EventSink, SettingsStore},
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
#[derive(Default)]
pub(crate) struct CollectingEvents(Mutex<Vec<HostEvent>>);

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

/// A mock server that every request through an [`http::Api`] goes to instead of the
/// real one, for one test at a time and with nothing cached.
pub(crate) struct ProviderServer {
    server: MockServer,
    _turn: tokio::sync::MutexGuard<'static, ()>,
}

impl ProviderServer {
    pub(crate) async fn start() -> Self {
        let turn = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        http::clear_provider_http_cache().await;
        curseforge::clear_curseforge_fingerprint_cache().await;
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
