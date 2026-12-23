use std::time::Duration;

use http_cache_reqwest::{Cache, CacheMode, HttpCache, HttpCacheOptions, MokaManager};
use moka::future::Cache as MokaCache;
use once_cell::sync::Lazy;
use reqwest_middleware::{ClientBuilder, ClientWithMiddleware, RequestBuilder};
use serde::de::DeserializeOwned;

use super::get_user_agent;
use crate::{Result, error::ErrorCode};

/// How long a connection may take to open, and how long an open one may go
/// without sending a byte. A stalled server fails the request instead of
/// hanging the command (and any per-pack update guard) forever, while a slow
/// but moving download still finishes.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Builder for the process-wide `reqwest` clients.
///
/// In tests the clients keep no idle connections. Each
/// `#[tokio::test]` runs on its own runtime, and a pooled connection's driver
/// task lives on the runtime that opened it. httpmock recycles its servers, so
/// the next test asks for the same `127.0.0.1:port` and can check out that
/// connection while the previous test's runtime is shutting down, failing with
/// "runtime dropped the dispatch task". Production runs one runtime per
/// process, so it keeps the pool.
pub(crate) fn shared_client_builder() -> reqwest::ClientBuilder {
    client_builder_without_read_timeout().read_timeout(READ_TIMEOUT)
}

/// [`shared_client_builder`] without its read timeout, for a request whose
/// response may take longer than that to start: reqwest arms the read timeout
/// when the request is sent, so it also bounds sending a large body, and a
/// per-request `timeout` does not lift it.
pub(crate) fn client_builder_without_read_timeout() -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder().connect_timeout(CONNECT_TIMEOUT);
    if cfg!(any(test, feature = "test-support")) {
        builder.pool_max_idle_per_host(0)
    } else {
        builder
    }
}

static PROVIDER_HTTP_CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    shared_client_builder()
        .user_agent(get_user_agent())
        .build()
        .expect("failed to build shared provider HTTP client")
});

static PROVIDER_HTTP_CACHE_MANAGER: Lazy<MokaManager> =
    Lazy::new(|| MokaManager::new(MokaCache::new(512)));

static PROVIDER_CACHED_CLIENT: Lazy<ClientWithMiddleware> = Lazy::new(|| {
    ClientBuilder::new(provider_http_client().clone())
        .with(Cache(HttpCache {
            mode: CacheMode::Default,
            manager: PROVIDER_HTTP_CACHE_MANAGER.clone(),
            options: HttpCacheOptions::default(),
        }))
        .build()
});

pub(crate) fn provider_http_client() -> &'static reqwest::Client {
    &PROVIDER_HTTP_CLIENT
}

pub(crate) fn provider_cached_client() -> &'static ClientWithMiddleware {
    &PROVIDER_CACHED_CLIENT
}

/// Sends `request` and decodes the answer. An error status is an error,
/// whatever its body says.
pub(crate) async fn json<T: DeserializeOwned>(request: RequestBuilder) -> Result<T> {
    let response = request.send().await.map_err(|error| match error {
        reqwest_middleware::Error::Reqwest(error) => error.into(),
        // The cache passes on only the text of a request that failed.
        reqwest_middleware::Error::Middleware(error) => error.context(ErrorCode::Network),
    })?;
    Ok(response.error_for_status()?.json().await?)
}

#[cfg(test)]
pub(crate) static PROVIDER_HTTP_TEST_MUTEX: Lazy<tokio::sync::Mutex<()>> =
    Lazy::new(|| tokio::sync::Mutex::new(()));

#[cfg(test)]
pub(crate) async fn clear_provider_http_cache() {
    PROVIDER_HTTP_CACHE_MANAGER
        .clear()
        .await
        .expect("failed to clear provider HTTP cache");
}

/// A mock server both providers' requests go to instead of the real ones, for
/// one test at a time and with nothing cached.
#[cfg(test)]
pub(crate) struct ProviderServer {
    server: httpmock::MockServer,
    _turn: tokio::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl ProviderServer {
    pub(crate) async fn start() -> Self {
        let turn = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        clear_provider_http_cache().await;
        #[cfg(feature = "curseforge")]
        super::curseforge::clear_curseforge_fingerprint_cache().await;
        let server = httpmock::MockServer::start();
        Self::answer_from(&server.base_url());
        Self {
            server,
            _turn: turn,
        }
    }

    /// Sends the requests that follow to `address`.
    pub(crate) fn answer_from(address: &str) {
        unsafe {
            std::env::set_var("QUADRANT_TEST_MODRINTH_API_BASE", address);
            std::env::set_var("QUADRANT_TEST_CURSEFORGE_API_BASE", address);
        }
    }
}

#[cfg(test)]
impl std::ops::Deref for ProviderServer {
    type Target = httpmock::MockServer;

    fn deref(&self) -> &Self::Target {
        &self.server
    }
}

#[cfg(test)]
impl Drop for ProviderServer {
    fn drop(&mut self) {
        unsafe {
            std::env::remove_var("QUADRANT_TEST_MODRINTH_API_BASE");
            std::env::remove_var("QUADRANT_TEST_CURSEFORGE_API_BASE");
        }
    }
}
