//! The client behind every account request: who is signed in, which app asks,
//! and what a refusal means. An endpoint adds only its method, path and body.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, anyhow};
use once_cell::sync::Lazy;
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{Result, error::ErrorCode, http::backend_base_url, ports::SecretStore};

/// Names the reason of a refusal for an app, beside the sentence for people.
pub(super) const ERROR_CODE_HEADER: &str = "x-quadrant-error-code";
const ACCESS_TOKEN: &str = "accountToken";
const REFRESH_TOKEN: &str = "refreshToken";
/// Holds the unix time in seconds at which the access token should be
/// refreshed ahead of its expiry.
const TOKEN_REFRESH_AT: &str = "accountTokenRefreshAt";
/// The part of an access token's lifetime kept as a safety margin: it is
/// refreshed once `lifetime - lifetime / N` seconds have passed.
const TOKEN_REFRESH_MARGIN_DIVISOR: i64 = 4;
/// The least margin, so a very short-lived token is still refreshed ahead of
/// its expiry instead of exactly at it.
const TOKEN_REFRESH_MIN_MARGIN_SECS: i64 = 60;
/// Signing out waits this long for the server to end the session.
const REVOKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Sends no `User-Agent` of its own: [`AccountClient::request`] adds the host's.
pub(super) static HTTP_CLIENT: Lazy<Client> = Lazy::new(|| {
    crate::http::shared_client_builder()
        .build()
        .expect("failed to build shared account HTTP client")
});

/// One refresh at a time in this process. The background worker and every
/// request retried after a 401 can ask at once, and a refresh token the server
/// rotates is spent by the first of them, so the rest would present a dead one.
static REFRESH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What tells the API which app is asking.
#[derive(Clone)]
pub struct AppCredentials {
    pub user_agent: String,
    pub client_id: String,
    pub client_secret: String,
    /// Stands in for an account where none is needed.
    pub api_key: String,
}

/// Talks to the Quadrant API as the account whose tokens `S` holds. The modules
/// beside this one add its requests.
///
/// A request answered with 401 is tried once more with a fresh token. One that
/// is refused fails with the server's own sentence, or with an [`ErrorCode`]
/// when the server sent none, is failing, or asks to slow down.
pub struct AccountClient<S> {
    secrets: S,
    pub(super) app: AppCredentials,
}

/// What the token endpoint answers a login or a refresh with.
#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    expires_in: i64,
    refresh_token: Option<String>,
    scope: String,
}

impl<S: SecretStore> AccountClient<S> {
    pub fn new(secrets: S, app: AppCredentials) -> Self {
        Self { secrets, app }
    }

    pub fn is_signed_in(&self) -> Result<bool> {
        Ok(self.secrets.get_secret(ACCESS_TOKEN)?.is_some())
    }

    /// This client for whoever is signed in now, and for nobody else once
    /// another account is. It can't renew the token, so its requests fail with
    /// [`ErrorCode::SignedOut`] when that is over.
    pub fn pinned(&self) -> Result<AccountClient<Pinned>> {
        let token = Pinned(self.access_token()?);
        Ok(AccountClient::new(token, self.app.clone()))
    }

    /// For the notification socket, which this client doesn't open. Fails with
    /// [`ErrorCode::SignedOut`] when nobody is signed in.
    pub fn access_token(&self) -> Result<String> {
        self.secret(ACCESS_TOKEN)
    }

    fn secret(&self, key: &str) -> Result<String> {
        Ok(self.secrets.get_secret(key)?.ok_or(ErrorCode::SignedOut)?)
    }

    /// Sends a request as the signed-in account, once more with a new token if
    /// the server answers 401. Returns whatever comes back then: [`checked`]
    /// and [`json`] read it, unless a refusal means something to the caller.
    pub(super) async fn send(
        &self,
        method: Method,
        path: &str,
        build: impl Fn(RequestBuilder) -> RequestBuilder,
    ) -> Result<Response> {
        self.send_with(&HTTP_CLIENT, method, path, build).await
    }

    /// [`Self::send`] for a request the shared client's timeouts don't suit.
    pub(super) async fn send_with(
        &self,
        http: &Client,
        method: Method,
        path: &str,
        build: impl Fn(RequestBuilder) -> RequestBuilder,
    ) -> Result<Response> {
        let attempt = |token: String| {
            build(self.request(http, method.clone(), path))
                .bearer_auth(token)
                .send()
        };
        let response = attempt(self.access_token()?).await?;
        if response.status() != StatusCode::UNAUTHORIZED {
            return Ok(response);
        }
        log::info!("{path} answered 401, trying again with a new access token");
        self.refresh().await?;
        Ok(attempt(self.access_token()?).await?)
    }

    /// Sends a request whose answer says nothing but that it worked.
    pub(super) async fn send_json(
        &self,
        method: Method,
        path: &str,
        body: &impl Serialize,
    ) -> Result<()> {
        checked(
            self.send(method, path, |request| request.json(body))
                .await?,
        )
        .await?;
        Ok(())
    }

    /// A request from this app that names no account.
    pub(super) fn request(&self, http: &Client, method: Method, path: &str) -> RequestBuilder {
        http.request(method, format!("{}/{path}", backend_base_url()))
            .header("User-Agent", &self.app.user_agent)
    }

    async fn oauth(&self, path: &str, fields: &[(&str, &str)]) -> Result<Response> {
        let mut form = vec![
            ("client_id", self.app.client_id.as_str()),
            ("client_secret", self.app.client_secret.as_str()),
        ];
        form.extend(fields);
        Ok(self
            .request(&HTTP_CLIENT, Method::POST, path)
            .form(&form)
            .send()
            .await?)
    }

    /// Whether the access token is due for a refresh ahead of its expiry. One
    /// without a recorded deadline, from before those were kept, is due too,
    /// so that a single refresh records one.
    pub fn needs_refresh(&self) -> Result<bool> {
        if self.secrets.get_secret(REFRESH_TOKEN)?.is_none() {
            return Ok(false);
        }
        let refresh_at = self
            .secrets
            .get_secret(TOKEN_REFRESH_AT)?
            .and_then(|value| value.parse::<i64>().ok());
        Ok(refresh_at.is_none_or(|refresh_at| now_unix_secs() >= refresh_at))
    }

    /// Uses the refresh token to get and store a new access token.
    ///
    /// A refresh token the server refuses (`invalid_grant`) can never work
    /// again, so the session is cleared and the error is
    /// [`ErrorCode::SignedOut`]. Tokens that were replaced or cleared while the
    /// request was in flight are left alone.
    pub async fn refresh(&self) -> Result<()> {
        log::info!("Attempting token refresh");
        let stale_access_token = self.secrets.get_secret(ACCESS_TOKEN)?;
        let _refreshing = REFRESH_LOCK.lock().await;
        if self.secrets.get_secret(ACCESS_TOKEN)? != stale_access_token {
            log::info!("The access token was refreshed while this refresh waited");
            return Ok(());
        }
        let refresh_token = self.secret(REFRESH_TOKEN)?;
        let response = self
            .oauth(
                "oauth2/token",
                &[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", &refresh_token),
                ],
            )
            .await?;
        let status = response.status();
        let body = response.text().await?;
        // Whatever replaced the tokens while the request was in flight stands.
        // Another process sharing the keyring (the app and `quadrantmc`) may have
        // rotated this refresh token, and the server refuses the replay without
        // ending the session. Or someone signed out, which storing the answer
        // would undo, or signed in to another account.
        if self.secrets.get_secret(REFRESH_TOKEN)?.as_deref() != Some(refresh_token.as_str())
            || self.secrets.get_secret(ACCESS_TOKEN)? != stale_access_token
        {
            log::info!("The tokens changed while this refresh was in flight");
            return Ok(());
        }
        if is_refused_grant(status, &body) {
            log::warn!("The refresh token was refused ({status}); clearing the session");
            self.clear_session()?;
            return Err(
                anyhow!("Token refresh failed with {status}: the session has ended")
                    .context(ErrorCode::SignedOut),
            );
        }
        if !status.is_success() {
            return Err(refusal("oauth2/token", status, &body));
        }
        self.store(read_tokens(&body)?)?;
        log::info!("Token refresh successful");
        Ok(())
    }

    /// Completes the OAuth authorization code flow and stores the tokens.
    pub async fn log_in(
        &self,
        code: &str,
        redirect_uri: &str,
        code_verifier: Option<&str>,
    ) -> Result<()> {
        log::info!("Starting OAuth2 login flow");
        let mut fields = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
        ];
        fields.extend(code_verifier.map(|verifier| ("code_verifier", verifier)));
        let response = checked(self.oauth("oauth2/token", &fields).await?).await?;
        let tokens = read_tokens(&response.text().await?)?;
        if ["profile:read", "sync:read", "notifications:read"]
            .iter()
            .any(|scope| !tokens.scope.contains(scope))
        {
            return Err(anyhow!("Invalid scope"));
        }
        // A new login can switch accounts. Remove the previous session's refresh
        // token before replacing the access token, even when no replacement was
        // issued, so a keyring failure cannot pair tokens from different accounts.
        self.secrets.delete_secret(REFRESH_TOKEN)?;
        self.store(tokens)?;
        log::info!("OAuth2 login successful");
        Ok(())
    }

    /// Asks the server to end the session, then deletes the tokens here. A
    /// server that can't be reached or refuses keeps nobody signed in.
    pub async fn sign_out(&self) -> Result<()> {
        match tokio::time::timeout(REVOKE_TIMEOUT, self.revoke_session()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log::warn!("Couldn't revoke the session on sign-out: {error:#}"),
            Err(_) => log::warn!("Revoking the session on sign-out timed out"),
        }
        self.clear_session()
    }

    /// Ends this install's session on the server (RFC 7009). Revoking the
    /// refresh token also kills the access token issued with it, so the access
    /// token is only sent when there is no refresh token.
    async fn revoke_session(&self) -> Result<()> {
        let (token, hint) = match self.secrets.get_secret(REFRESH_TOKEN)? {
            Some(token) => (token, "refresh_token"),
            None => match self.secrets.get_secret(ACCESS_TOKEN)? {
                Some(token) => (token, "access_token"),
                None => return Ok(()),
            },
        };
        let fields = [("token", token.as_str()), ("token_type_hint", hint)];
        checked(self.oauth("oauth2/revoke", &fields).await?).await?;
        Ok(())
    }

    fn store(&self, tokens: Tokens) -> Result<()> {
        self.secrets
            .set_secret(ACCESS_TOKEN, &tokens.access_token)?;
        if let Some(refresh_token) = tokens.refresh_token {
            self.secrets.set_secret(REFRESH_TOKEN, &refresh_token)?;
        }
        let refresh_at = now_unix_secs() + secs_until_refresh(tokens.expires_in);
        self.secrets
            .set_secret(TOKEN_REFRESH_AT, &refresh_at.to_string())
    }

    fn clear_session(&self) -> Result<()> {
        log::info!("Clearing the account's tokens");
        // The rest still goes when deleting one fails.
        let deleted = [ACCESS_TOKEN, REFRESH_TOKEN, TOKEN_REFRESH_AT]
            .map(|key| self.secrets.delete_secret(key));
        deleted.into_iter().collect()
    }
}

/// The one access token of [`AccountClient::pinned`].
pub struct Pinned(String);

impl SecretStore for Pinned {
    fn get_secret(&self, key: &str) -> Result<Option<String>> {
        Ok((key == ACCESS_TOKEN).then(|| self.0.clone()))
    }

    fn set_secret(&self, _key: &str, _value: &str) -> Result<()> {
        Ok(())
    }

    fn delete_secret(&self, _key: &str) -> Result<()> {
        Ok(())
    }
}

/// Current unix time in seconds, or 0 if the clock is before the unix epoch.
fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

/// How long to use an access token that lasts `expires_in` seconds, so that its
/// refresh ends before any request would fail.
fn secs_until_refresh(expires_in: i64) -> i64 {
    let lifetime = expires_in.max(0);
    let margin = (lifetime / TOKEN_REFRESH_MARGIN_DIVISOR).max(TOKEN_REFRESH_MIN_MARGIN_SECS);
    (lifetime - margin).max(0)
}

/// Whether the token endpoint refused the grant itself (RFC 6749 section
/// 5.2), as opposed to failing for a reason a later retry can get past.
fn is_refused_grant(status: StatusCode, body: &str) -> bool {
    status == StatusCode::BAD_REQUEST
        && serde_json::from_str::<serde_json::Value>(body)
            .is_ok_and(|body| body["error"] == "invalid_grant")
}

/// Leaves the body out of the error, since it may hold a token.
fn read_tokens(body: &str) -> Result<Tokens> {
    serde_json::from_str(body).context(ErrorCode::BadResponse)
}

/// The answer to a request, or the error a refusal is shown as.
pub(super) async fn checked(response: Response) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let path = response.url().path().to_string();
    let body = response.text().await;
    Err(refusal(
        &path,
        status,
        &body.map_err(reqwest::Error::without_url)?,
    ))
}

/// The JSON a request was answered with.
pub(super) async fn json<T: DeserializeOwned>(response: Response) -> Result<T> {
    let response = checked(response).await?;
    let path = response.url().path().to_string();
    // What is asked for in an address can be a secret, as a share code is.
    let body = response.text().await;
    let body = body.map_err(reqwest::Error::without_url)?;
    serde_json::from_str(&body)
        .with_context(|| format!("{path} answered with {}", preview(&body)))
        .context(ErrorCode::BadResponse)
}

/// The API's name for why it refused, where it sent one.
pub(super) fn error_code(response: &Response) -> Option<String> {
    let header = response.headers().get(ERROR_CODE_HEADER)?;
    header.to_str().ok().map(str::to_string)
}

/// `text` as the API takes it: without what it refuses, and not too long. It is
/// `other` when nothing is left.
#[cfg(feature = "launcher")]
pub(super) fn said(text: &str, max: usize, other: &str) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    let text: String = text.trim().chars().take(max).collect();
    match text.trim_end() {
        "" => other.to_string(),
        text => text.to_string(),
    }
}

/// What a refused request is shown as. Being told to slow down and a failing
/// server always get their code, whoever wrote the body. For any other status
/// the server's own sentence says more than a code could, such as that the
/// invited user doesn't exist.
pub(super) fn refusal(path: &str, status: StatusCode, body: &str) -> anyhow::Error {
    let always_coded = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
    let text = body.trim();
    // The API writes plain text. A proxy's page or an OAuth error object is
    // nothing to show.
    if !always_coded && !text.is_empty() && !text.starts_with(['<', '{']) {
        return anyhow!(preview(text));
    }
    let error = anyhow!("{path} answered {status}: {}", preview(text));
    match ErrorCode::from_status(status) {
        Some(code) => error.context(code),
        None => error,
    }
}

/// The start of a body, for an error or a log.
pub(super) fn preview(body: &str) -> String {
    match body.trim() {
        "" => "<empty body>".to_string(),
        text => text.chars().take(300).collect(),
    }
}

/// What the account tests share: tokens in memory and a server in the API's
/// place.
#[cfg(test)]
pub(super) mod testing {
    use std::{
        collections::HashMap,
        ops::Deref,
        sync::{Arc, Mutex, MutexGuard, PoisonError},
    };

    use httpmock::MockServer;

    use super::*;
    use crate::test_support::ACCOUNT_ENV_TEST_MUTEX;

    /// Clones share their secrets, so a test can keep one and give the client
    /// the other.
    #[derive(Clone, Default)]
    pub struct MemorySecrets(Arc<Mutex<HashMap<String, String>>>);

    impl MemorySecrets {
        /// With the access token `access` and the refresh token `refresh`.
        pub fn signed_in() -> Self {
            let secrets = Self::default();
            secrets.sign_in("access", "refresh");
            secrets
        }

        pub fn sign_in(&self, access_token: &str, refresh_token: &str) {
            self.set_secret(ACCESS_TOKEN, access_token).unwrap();
            self.set_secret(REFRESH_TOKEN, refresh_token).unwrap();
        }

        pub fn get(&self, key: &str) -> Option<String> {
            self.0.lock().unwrap().get(key).cloned()
        }

        pub fn is_empty(&self) -> bool {
            self.0.lock().unwrap().is_empty()
        }
    }

    impl SecretStore for MemorySecrets {
        fn get_secret(&self, key: &str) -> Result<Option<String>> {
            Ok(self.get(key))
        }

        fn set_secret(&self, key: &str, value: &str) -> Result<()> {
            self.0
                .lock()
                .unwrap()
                .insert(key.to_string(), value.to_string());
            Ok(())
        }

        fn delete_secret(&self, key: &str) -> Result<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    pub fn client(secrets: &MemorySecrets) -> AccountClient<MemorySecrets> {
        AccountClient::new(secrets.clone(), credentials())
    }

    pub fn credentials() -> AppCredentials {
        AppCredentials {
            user_agent: "test-agent".to_string(),
            client_id: "client-id".to_string(),
            client_secret: "client-secret".to_string(),
            api_key: "test-api-key".to_string(),
        }
    }

    /// The server every client in this process talks to while it lives. Another
    /// test's waits for it to go.
    pub struct Api {
        server: MockServer,
        _only: MutexGuard<'static, ()>,
    }

    impl Api {
        pub fn start() -> Self {
            let only = ACCOUNT_ENV_TEST_MUTEX
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let server = MockServer::start();
            unsafe { std::env::set_var("QUADRANT_API_BASE_URL", server.base_url()) };
            Self {
                server,
                _only: only,
            }
        }
    }

    impl Deref for Api {
        type Target = MockServer;

        fn deref(&self) -> &MockServer {
            &self.server
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use httpmock::{
        Method::{GET, POST},
        Mock,
    };
    use serde_json::json;

    use super::testing::{Api, MemorySecrets, client, credentials};
    use super::*;
    use crate::error::{is_signed_out, user_facing};

    fn tokens(access_token: &str, refresh_token: Option<&str>) -> serde_json::Value {
        json!({
            "access_token": access_token,
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": refresh_token,
            "scope": "profile:read sync:read notifications:read"
        })
    }

    /// Answers a refresh with `refresh` after a while.
    fn mock_slow_refresh(server: &Api, status: u16, body: serde_json::Value) -> Mock<'_> {
        server.mock(|when, then| {
            when.method(POST)
                .path("/oauth2/token")
                .body_includes("grant_type=refresh_token")
                .body_includes("refresh_token=refresh");
            then.status(status)
                .delay(Duration::from_millis(300))
                .json_body(body);
        })
    }

    async fn shown(client: &AccountClient<MemorySecrets>, path: &str) -> anyhow::Error {
        let response = client.send(Method::GET, path, |request| request).await;
        user_facing(checked(response.unwrap()).await.unwrap_err())
    }

    #[tokio::test]
    async fn a_request_names_the_account_and_the_app() {
        let server = Api::start();
        let request = server.mock(|when, then| {
            when.method(GET)
                .path("/some/path")
                .header("authorization", "Bearer access")
                .header("user-agent", "test-agent");
            then.status(200).json_body(json!([1, 2]));
        });
        let client = client(&MemorySecrets::signed_in());

        let response = client
            .send(Method::GET, "some/path", |request| request)
            .await
            .unwrap();

        request.assert();
        assert_eq!(json::<Vec<i32>>(response).await.unwrap(), [1, 2]);
    }

    #[tokio::test]
    async fn a_request_without_a_session_is_not_sent() {
        let server = Api::start();
        let any_request = server.mock(|_, then| {
            then.status(200);
        });

        let error = client(&MemorySecrets::default())
            .send(Method::GET, "some/path", |request| request)
            .await
            .unwrap_err();

        assert!(is_signed_out(&error));
        any_request.assert_calls(0);
    }

    #[tokio::test]
    async fn a_pinned_client_stays_with_its_account() {
        let server = Api::start();
        let first = server.mock(|when, then| {
            when.method(GET)
                .path("/some/path")
                .header("authorization", "Bearer access");
            then.status(200).json_body(json!([1]));
        });
        let refused = server.mock(|when, then| {
            when.method(GET).path("/other/path");
            then.status(401);
        });
        let refresh = server.mock(|when, then| {
            when.method(POST).path("/oauth2/token");
            then.status(200).json_body(tokens("new-access", None));
        });
        let secrets = MemorySecrets::signed_in();
        let pinned = client(&secrets).pinned().unwrap();
        secrets.sign_in("second-access", "second-refresh");

        let ask = async |path| pinned.send(Method::GET, path, |request| request).await;
        ask("some/path").await.unwrap();
        first.assert();
        assert!(is_signed_out(&ask("other/path").await.unwrap_err()));
        refused.assert();
        refresh.assert_calls(0);
        assert_eq!(secrets.get("accountToken").unwrap(), "second-access");
    }

    #[tokio::test]
    async fn a_token_refused_twice_is_refreshed_once() {
        let server = Api::start();
        let refused = server.mock(|when, then| {
            when.method(GET).path("/some/path");
            then.status(401);
        });
        let refresh = server.mock(|when, then| {
            when.method(POST).path("/oauth2/token");
            then.status(200).json_body(tokens("new-access", None));
        });

        let error = shown(&client(&MemorySecrets::signed_in()), "some/path").await;

        assert_eq!(error.to_string(), "errorForbidden");
        refused.assert_calls(2);
        refresh.assert_calls(1);
    }

    #[tokio::test]
    async fn a_refusal_shows_the_servers_own_words_unless_a_code_says_more() {
        let server = Api::start();
        let client = client(&MemorySecrets::signed_in());
        for (status, body, expected) in [
            (
                429,
                "Too many requests. Try again later.",
                "errorRateLimited",
            ),
            (429, "<html>nginx</html>", "errorRateLimited"),
            (500, "settings store unavailable", "errorServer"),
            (502, "<html>Bad Gateway</html>", "errorServer"),
            (404, "User not found", "User not found"),
            (
                403,
                " You don't own this modpack\n",
                "You don't own this modpack",
            ),
            (400, "The name is too long", "The name is too long"),
            (404, "", "errorNotFound"),
            (403, "<html>Blocked</html>", "errorForbidden"),
            (403, r#"{"error":"access_denied"}"#, "errorForbidden"),
        ] {
            let mut refused = server.mock(|when, then| {
                when.method(GET).path("/some/path");
                then.status(status).body(body);
            });

            let error = shown(&client, "some/path").await;

            assert_eq!(error.to_string(), expected, "{status} {body}");
            refused.delete();
        }
    }

    #[tokio::test]
    async fn an_answer_that_is_not_the_expected_json_is_a_bad_response() {
        let server = Api::start();
        server.mock(|when, then| {
            when.method(GET).path("/some/path");
            then.status(200).body("<html>Welcome to the hotel</html>");
        });

        let response = client(&MemorySecrets::signed_in())
            .send(Method::GET, "some/path", |request| request)
            .await
            .unwrap();
        let error = json::<Vec<i32>>(response).await.unwrap_err();

        assert_eq!(error.to_string(), "errorBadResponse");
        assert!(format!("{error:#}").contains("Welcome to the hotel"));
    }

    #[tokio::test]
    async fn a_login_without_a_refresh_token_removes_the_previous_accounts() {
        let server = Api::start();
        let request = server.mock(|when, then| {
            when.method(POST)
                .path("/oauth2/token")
                .body_includes("client_id=client-id")
                .body_includes("client_secret=client-secret");
            then.status(200).json_body(tokens("new-access", None));
        });
        let secrets = MemorySecrets::signed_in();
        let client = client(&secrets);

        client
            .log_in("authorization-code", "quadrant://login", None)
            .await
            .unwrap();

        request.assert();
        assert_eq!(client.access_token().unwrap(), "new-access");
        assert_eq!(secrets.get("refreshToken"), None);
        assert!(!client.needs_refresh().unwrap());
    }

    #[tokio::test]
    async fn a_login_sends_the_pkce_verifier_with_the_code() {
        let server = Api::start();
        let request = server.mock(|when, then| {
            when.method(POST)
                .path("/oauth2/token")
                .body_includes("code_verifier=the-verifier")
                .body_includes("code=authorization-code");
            then.status(200).json_body(tokens("access", None));
        });

        client(&MemorySecrets::default())
            .log_in(
                "authorization-code",
                "http://127.0.0.1:4000",
                Some("the-verifier"),
            )
            .await
            .unwrap();

        request.assert();
    }

    #[tokio::test]
    async fn a_login_that_grants_too_little_keeps_the_session() {
        let server = Api::start();
        server.mock(|when, then| {
            when.method(POST).path("/oauth2/token");
            then.status(200).json_body(json!({
                "access_token": "new-access",
                "expires_in": 3600,
                "scope": "profile:read"
            }));
        });
        let client = client(&MemorySecrets::signed_in());

        client.log_in("code", "uri", None).await.unwrap_err();

        assert_eq!(client.access_token().unwrap(), "access");
    }

    #[tokio::test]
    async fn an_unreadable_token_answer_never_reaches_the_error() {
        let server = Api::start();
        server.mock(|when, then| {
            when.method(POST).path("/oauth2/token");
            then.status(200)
                .json_body(json!({ "access_token": "a-secret" }));
        });

        let error = client(&MemorySecrets::signed_in())
            .refresh()
            .await
            .unwrap_err();

        assert_eq!(error.to_string(), "errorBadResponse");
        assert!(!format!("{error:?}").contains("a-secret"));
    }

    #[tokio::test]
    async fn signing_out_ends_the_session_by_its_refresh_token() {
        let server = Api::start();
        let request = server.mock(|when, then| {
            when.method(POST)
                .path("/oauth2/revoke")
                .body_includes("token=refresh")
                .body_includes("token_type_hint=refresh_token")
                .body_includes("client_id=client-id");
            then.status(200);
        });
        let secrets = MemorySecrets::signed_in();

        client(&secrets).sign_out().await.unwrap();

        request.assert();
        assert!(secrets.is_empty());
    }

    #[tokio::test]
    async fn signing_out_without_a_session_makes_no_request() {
        let server = Api::start();
        let request = server.mock(|when, then| {
            when.method(POST).path("/oauth2/revoke");
            then.status(200);
        });

        client(&MemorySecrets::default()).sign_out().await.unwrap();

        request.assert_calls(0);
    }

    #[tokio::test]
    async fn a_server_that_refuses_to_revoke_keeps_nobody_signed_in() {
        let server = Api::start();
        server.mock(|when, then| {
            when.method(POST).path("/oauth2/revoke");
            then.status(503);
        });
        let secrets = MemorySecrets::signed_in();

        client(&secrets).sign_out().await.unwrap();

        assert!(secrets.is_empty());
    }

    #[tokio::test]
    async fn signing_out_reports_a_failed_deletion_and_attempts_every_one() {
        #[derive(Default)]
        struct LockedSecrets {
            deleted: Mutex<Vec<String>>,
        }

        impl SecretStore for LockedSecrets {
            fn get_secret(&self, _key: &str) -> Result<Option<String>> {
                Ok(None)
            }

            fn set_secret(&self, _key: &str, _value: &str) -> Result<()> {
                Ok(())
            }

            fn delete_secret(&self, key: &str) -> Result<()> {
                self.deleted.lock().unwrap().push(key.to_string());
                if key == "accountToken" {
                    return Err(anyhow!("keyring is locked"));
                }
                Ok(())
            }
        }

        let client = AccountClient::new(LockedSecrets::default(), credentials());

        let error = client.sign_out().await.unwrap_err();

        assert!(error.to_string().contains("keyring is locked"));
        assert_eq!(
            *client.secrets.deleted.lock().unwrap(),
            ["accountToken", "refreshToken", "accountTokenRefreshAt"]
        );
    }

    #[tokio::test]
    async fn a_refresh_without_a_replacement_keeps_the_refresh_token() {
        let server = Api::start();
        let request = server.mock(|when, then| {
            when.method(POST).path("/oauth2/token");
            then.status(200).json_body(tokens("new-access", None));
        });
        let secrets = MemorySecrets::signed_in();
        let client = client(&secrets);

        client.refresh().await.unwrap();

        request.assert();
        assert_eq!(client.access_token().unwrap(), "new-access");
        assert_eq!(secrets.get("refreshToken").as_deref(), Some("refresh"));
        assert!(!client.needs_refresh().unwrap());
    }

    #[tokio::test]
    async fn a_refused_refresh_token_clears_the_session() {
        let server = Api::start();
        server.mock(|when, then| {
            when.method(POST).path("/oauth2/token");
            then.status(400).json_body(json!({
                "error": "invalid_grant",
                "error_description": "Refresh token expired"
            }));
        });
        let secrets = MemorySecrets::signed_in();

        let error = client(&secrets).refresh().await.unwrap_err();

        assert!(is_signed_out(&error));
        assert!(secrets.is_empty());
    }

    #[tokio::test]
    async fn a_refresh_that_fails_for_another_reason_keeps_the_session() {
        let server = Api::start();
        server.mock(|when, then| {
            when.method(POST).path("/oauth2/token");
            then.status(503).body("maintenance");
        });
        let secrets = MemorySecrets::signed_in();

        let error = client(&secrets).refresh().await.unwrap_err();

        assert!(!is_signed_out(&error));
        assert_eq!(secrets.get("refreshToken").as_deref(), Some("refresh"));
    }

    #[tokio::test]
    async fn a_refresh_leaves_tokens_alone_that_were_replaced_meanwhile() {
        for (status, answer) in [
            (400, json!({ "error": "invalid_grant" })),
            (200, tokens("late-access", Some("late-refresh"))),
        ] {
            let server = Api::start();
            let refresh = mock_slow_refresh(&server, status, answer);
            let secrets = MemorySecrets::signed_in();
            let client = client(&secrets);

            let replaced = async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                secrets.sign_in("other-access", "other-refresh");
            };
            let (refreshed, ()) = tokio::join!(client.refresh(), replaced);

            refreshed.unwrap();
            refresh.assert();
            assert_eq!(client.access_token().unwrap(), "other-access");
            assert_eq!(
                secrets.get("refreshToken").as_deref(),
                Some("other-refresh")
            );
        }
    }

    #[tokio::test]
    async fn a_refresh_that_ends_after_a_sign_out_does_not_undo_it() {
        let server = Api::start();
        let refresh = mock_slow_refresh(&server, 200, tokens("late-access", Some("late-refresh")));
        let secrets = MemorySecrets::signed_in();
        let client = client(&secrets);

        let sign_out = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            client.sign_out().await.unwrap();
        };
        let (refreshed, ()) = tokio::join!(client.refresh(), sign_out);

        refreshed.unwrap();
        refresh.assert();
        assert!(secrets.is_empty());
    }

    #[tokio::test]
    async fn concurrent_refreshes_spend_the_refresh_token_once() {
        let server = Api::start();
        let rotate = mock_slow_refresh(
            &server,
            200,
            tokens("second-access", Some("second-refresh")),
        );
        let secrets = MemorySecrets::signed_in();
        let client = client(&secrets);

        let (first, second, third) =
            tokio::join!(client.refresh(), client.refresh(), client.refresh());
        first.unwrap();
        second.unwrap();
        third.unwrap();

        rotate.assert_calls(1);
        assert_eq!(
            secrets.get("refreshToken").as_deref(),
            Some("second-refresh")
        );
    }

    #[test]
    fn a_token_is_due_for_a_refresh_from_its_deadline() {
        let due = |refresh_token: Option<&str>, refresh_at: Option<i64>| {
            let secrets = MemorySecrets::default();
            if let Some(token) = refresh_token {
                secrets.set_secret("refreshToken", token).unwrap();
            }
            if let Some(at) = refresh_at {
                secrets
                    .set_secret("accountTokenRefreshAt", &at.to_string())
                    .unwrap();
            }
            client(&secrets).needs_refresh().unwrap()
        };
        let now = now_unix_secs();
        assert!(due(Some("refresh"), Some(now - 5)));
        assert!(!due(Some("refresh"), Some(now + 3600)));
        assert!(
            due(Some("refresh"), None),
            "from before deadlines were kept"
        );
        assert!(!due(None, Some(now - 5)), "nothing to refresh it with");
    }

    #[test]
    fn a_refresh_leaves_a_margin_before_the_token_expires() {
        assert_eq!(secs_until_refresh(3600), 2700);
        // A quarter of 120 seconds is less than the least margin.
        assert_eq!(secs_until_refresh(120), 60);
        assert_eq!(secs_until_refresh(30), 0);
        assert_eq!(secs_until_refresh(-1), 0);
    }
}
