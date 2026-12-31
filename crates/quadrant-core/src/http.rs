//! The clients that requests go out through, how a response is read, and where
//! the Quadrant API is.
//!
//! [`client_builder`] is how every client starts, in the hosts too, because it
//! takes the way through the user's [`proxy`](crate::proxy).

use crate::{Result, error::ErrorCode, proxy};
use http_cache_reqwest::{Cache, CacheMode, HttpCache, HttpCacheOptions, MokaManager};
use moka::future::Cache as MokaCache;
use once_cell::sync::Lazy;
use reqwest::header::CONTENT_TYPE;
use reqwest_middleware::{ClientBuilder, ClientWithMiddleware, RequestBuilder};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::Value;
use std::{env, net::IpAddr, sync::RwLock, time::Duration};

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
    client_builder().read_timeout(READ_TIMEOUT)
}

/// A client that goes through the user's proxy. It has no read timeout, for a
/// request whose response may take longer than that to start: reqwest arms the
/// read timeout when the request is sent, so it also bounds sending a large
/// body, and a per-request `timeout` does not lift it.
pub fn client_builder() -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .proxy(reqwest::Proxy::custom(proxy::route));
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
pub(crate) async fn clear_provider_http_cache() {
    PROVIDER_HTTP_CACHE_MANAGER
        .clear()
        .await
        .expect("failed to clear provider HTTP cache");
}

/// Returns the default Quadrant user agent used for upstream requests.
pub fn get_user_agent() -> String {
    format!(
        "QuadrantMC/quadrant/v{} (usequadrant.dev) (QUADRANT NEXT/TAURI)",
        env!("CARGO_PKG_VERSION")
    )
}

/// Returns the default backend base URL.
/// The compile-time default can be overridden by setting the `QUADRANT_API_BASE_URL`
/// environment variable at build time. Runtime overrides (via env var or CLI) take
/// precedence over this default.
const DEFAULT_BACKEND_BASE_URL: &str = "https://api.usequadrant.dev/api/v3";

fn qnt_base_url() -> &'static str {
    match option_env!("QUADRANT_API_BASE_URL").map(str::trim) {
        Some(value) if !value.is_empty() => value,
        _ => DEFAULT_BACKEND_BASE_URL,
    }
}

/// Set by the host from `--api-url`. A lock instead of the process
/// environment, which isn't safe to write while other threads read it.
static BACKEND_BASE_URL_OVERRIDE: RwLock<Option<String>> = RwLock::new(None);

/// Whether tokens may be sent to `value`: HTTPS anywhere, plain HTTP only to
/// this machine, so a development API still works.
pub fn is_allowed_backend_url(value: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(value) else {
        return false;
    };
    match url.scheme() {
        "https" => url.host_str().is_some(),
        "http" => url.host_str().is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .trim_matches(['[', ']'])
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        }),
        _ => false,
    }
}

/// Sets, or with `None` clears, the backend base URL the host was started
/// with. Fails for a URL that isn't allowed by [`is_allowed_backend_url`].
pub fn set_backend_base_url_override(value: Option<&str>) -> Result<()> {
    let value = value.map(str::trim).filter(|value| !value.is_empty());
    if let Some(value) = value
        && !is_allowed_backend_url(value)
    {
        return Err(anyhow::anyhow!(
            "the API URL {value:?} must use https (http is only allowed for localhost)"
        ));
    }
    *BACKEND_BASE_URL_OVERRIDE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = value.map(str::to_string);
    Ok(())
}

/// Resolves the backend base URL.
/// Precedence: the host's `--api-url` > `QUADRANT_API_BASE_URL` env var at
/// runtime > `QUADRANT_API_BASE_URL` env var at compile time > hardcoded
/// default. A value that isn't allowed by [`is_allowed_backend_url`] is
/// skipped, so tokens never go out over plain HTTP to another machine.
pub fn backend_base_url() -> String {
    let overridden = BACKEND_BASE_URL_OVERRIDE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let from_env = env::var("QUADRANT_API_BASE_URL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    [overridden, from_env, Some(qnt_base_url().to_string())]
        .into_iter()
        .flatten()
        .find(|value| {
            let allowed = is_allowed_backend_url(value);
            if !allowed {
                log::error!("Ignoring the API URL {value:?}: it must use https");
            }
            allowed
        })
        .unwrap_or_else(|| DEFAULT_BACKEND_BASE_URL.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ACCOUNT_ENV_TEST_MUTEX;

    #[test]
    fn get_user_agent_embeds_crate_version() {
        let agent = get_user_agent();
        assert!(agent.starts_with("QuadrantMC/quadrant/v"));
        assert!(agent.contains(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn tokens_only_go_over_https_or_to_this_machine() {
        for allowed in [
            "https://api.usequadrant.dev/api/v3",
            "http://localhost:8080",
            "http://127.0.0.1:3000/api",
            "http://[::1]:3000",
        ] {
            assert!(is_allowed_backend_url(allowed), "{allowed}");
        }
        for refused in [
            "http://api.usequadrant.dev",
            "http://192.168.1.5:3000",
            "http://localhost.evil.test",
            "ftp://localhost",
            "https://",
            "not a url",
            "",
        ] {
            assert!(!is_allowed_backend_url(refused), "{refused}");
        }
    }

    #[test]
    fn a_refused_override_is_an_error_and_changes_nothing() {
        let _guard = ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        assert!(set_backend_base_url_override(Some("http://example.test")).is_err());
        set_backend_base_url_override(Some("https://example.test/api")).unwrap();
        assert_eq!(backend_base_url(), "https://example.test/api");
        set_backend_base_url_override(None).unwrap();
        assert_ne!(backend_base_url(), "https://example.test/api");
    }
}
