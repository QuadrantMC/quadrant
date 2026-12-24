use std::time::Duration;

use http_cache_reqwest::{Cache, CacheMode, HttpCache, HttpCacheOptions, MokaManager};
use moka::future::Cache as MokaCache;
use once_cell::sync::Lazy;
use reqwest::header::CONTENT_TYPE;
use reqwest_middleware::{ClientBuilder, ClientWithMiddleware, RequestBuilder};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::Value;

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

fn provider_cached_client() -> &'static ClientWithMiddleware {
    &PROVIDER_CACHED_CLIENT
}

/// The API of a mod provider or of Prism's metadata. Every request to it goes
/// through here, so none can miss its key or take an error status for an answer.
pub(crate) struct Api {
    pub base: &'static str,
    /// The variable a test names another base in.
    pub test_base: &'static str,
    /// What the provider knows this app by, if it asks.
    pub key: Option<&'static str>,
}

impl Api {
    /// Reads `path`, from the cache while the provider allows it.
    pub async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        let mut url = self.url(path)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        self.send(provider_cached_client().get(url)).await
    }

    /// Asks `path` a question that is too long for a URL.
    pub async fn post<T: DeserializeOwned>(&self, path: &str, body: &Value) -> Result<T> {
        let request = provider_cached_client()
            .post(self.url(path)?)
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string());
        self.send(request).await
    }

    fn url(&self, path: &str) -> Result<reqwest::Url> {
        let base = match std::env::var(self.test_base) {
            Ok(base) if cfg!(any(test, feature = "test-support")) => base,
            _ => self.base.to_string(),
        };
        Ok(format!("{base}{path}").parse()?)
    }

    async fn send<T: DeserializeOwned>(&self, mut request: RequestBuilder) -> Result<T> {
        if let Some(key) = self.key {
            request = request.header("X-API-Key", key);
        }
        let response = request.send().await.map_err(|error| match error {
            reqwest_middleware::Error::Reqwest(error) => error.into(),
            // The cache passes on only the text of a request that failed.
            reqwest_middleware::Error::Middleware(error) => error.context(ErrorCode::Network),
        })?;
        Ok(check_status(response, ErrorCode::Server)?.json().await?)
    }
}

/// `response`, unless its status is an error. The providers don't know the
/// user's account, so a request they refuse is `refused` and not
/// [`ErrorCode::Forbidden`], whose text asks to sign in again.
pub(crate) fn check_status(
    response: reqwest::Response,
    refused: ErrorCode,
) -> Result<reqwest::Response> {
    response.error_for_status().map_err(|error| {
        match error.status().map(|status| status.as_u16()) {
            Some(401 | 403) => anyhow::Error::from(error).context(refused),
            _ => error.into(),
        }
    })
}

/// The elements of a provider's list that can be read, so an odd one costs
/// neither the others nor what the list is part of.
#[derive(Debug, Clone)]
pub(crate) struct List<T>(pub Vec<T>);

impl<'de, T: DeserializeOwned> Deserialize<'de> for List<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let elements = Vec::<Value>::deserialize(deserializer)?;
        let readable = elements.into_iter().filter_map(|element| {
            serde_json::from_value(element)
                .inspect_err(|error| log::warn!("Skipping part of a provider's answer: {error}"))
                .ok()
        });
        Ok(Self(readable.collect()))
    }
}

impl<T> IntoIterator for List<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

#[cfg(test)]
static PROVIDER_HTTP_TEST_MUTEX: Lazy<tokio::sync::Mutex<()>> =
    Lazy::new(|| tokio::sync::Mutex::new(()));

#[cfg(test)]
async fn clear_provider_http_cache() {
    PROVIDER_HTTP_CACHE_MANAGER
        .clear()
        .await
        .expect("failed to clear provider HTTP cache");
}

/// A mock server that every request through an [`Api`] goes to instead of the
/// real one, for one test at a time and with nothing cached.
#[cfg(test)]
pub(crate) struct ProviderServer {
    server: httpmock::MockServer,
    _turn: tokio::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
const TEST_BASES: [&str; 3] = [
    "QUADRANT_TEST_MODRINTH_API_BASE",
    "QUADRANT_TEST_CURSEFORGE_API_BASE",
    "QUADRANT_TEST_PRISM_META_BASE",
];

#[cfg(test)]
impl ProviderServer {
    pub(crate) async fn start() -> Self {
        let turn = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        clear_provider_http_cache().await;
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
            for base in TEST_BASES {
                std::env::set_var(base, address);
            }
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
            for base in TEST_BASES {
                std::env::remove_var(base);
            }
        }
    }
}
