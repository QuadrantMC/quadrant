//! The Minecraft accounts connected to a Quadrant ID: what the Quadrant API
//! keeps of them, and the way from there to a Minecraft session.
//!
//! The API stores the Microsoft sign-in (a refresh token) of each. By default it keeps
//! it to itself and only answers with short-lived access tokens. With a
//! Minecraft password the app locks the refresh token in an [`envelope`] first.
//! The API then sees it only while it renews it, which takes a secret of the
//! API's own. So this is not end-to-end encryption, and no text may call it so.
//!
//! [`xbox::log_in`] goes from the access token to a session, with which
//! [`looks`] changes the player's skin and cape. No token,
//! password or key ends up in an error, a log or `Debug` output.
//!
//! The skins themselves are [`skins`], a library on this computer. Those that
//! the user picks are kept with the Quadrant ID too ([`cloud_skins`]), which
//! needs no Minecraft account.

pub mod cloud_skins;
pub mod envelope;
mod failure;
pub mod looks;
pub mod offline_name;
pub mod secret;
pub mod skin_image;
pub mod skins;
pub mod xbox;

use std::fmt;

use anyhow::anyhow;
use chrono::{DateTime, Utc};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use url::Url;
use uuid::Uuid;

use super::client::{AccountClient, refusal};
use crate::{error::ErrorCode, ports::SecretStore};
use envelope::Envelope;
pub use failure::MinecraftError;
use secret::Secret;
use xbox::Profile;

const PATH: &str = "account/minecraft";
const ERROR_CODE_HEADER: &str = "x-quadrant-error-code";
/// The API's words where the operator didn't set the feature up.
const NOT_AVAILABLE: &str = "Minecraft accounts are not available";

type Result<T, E = MinecraftError> = std::result::Result<T, E>;

/// Who can read the saved sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protection {
    /// The API, which encrypts it with a key of its own.
    Server,
    /// Whoever has the Minecraft password too.
    Password,
}

/// Names a connection at the API. It is another one than the Minecraft
/// account's own id, which outlives connecting the account anew.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConnectionId(pub Uuid);

impl fmt::Display for ConnectionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl From<ConnectionId> for Value {
    fn from(id: ConnectionId) -> Self {
        id.to_string().into()
    }
}

/// A connected Minecraft account. Whose it is stays unknown until a computer
/// got a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    pub id: ConnectionId,
    /// Whether it plays where no other one is chosen.
    pub is_default: bool,
    pub protection: Protection,
    /// Goes up with each change to what is stored.
    pub revision: i64,
    /// Whether Microsoft refused the saved sign-in.
    pub needs_reconnect: bool,
    pub uuid: Option<Uuid>,
    pub name: Option<String>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub connected_at: DateTime<Utc>,
}

impl Connection {
    pub fn is_of(&self, profile: &Profile) -> bool {
        self.uuid == Some(profile.uuid) && self.name.as_deref() == Some(&profile.name)
    }
}

/// What the API has for the Quadrant ID.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ConnectionStatus {
    /// Whether the API offers Minecraft accounts at the moment.
    pub enabled: bool,
    /// The default one first.
    pub connections: Vec<Connection>,
}

/// A sign-in at Microsoft that the browser is to be sent to.
#[derive(Debug, Deserialize)]
pub struct ConnectStart {
    /// What the connection is called once it is stored.
    pub id: ConnectionId,
    pub authorize_url: Url,
    pub state: String,
}

/// What Microsoft's answer to a code or a refresh token was.
#[derive(Debug, Deserialize)]
pub struct MicrosoftTokens {
    pub access_token: Secret,
    /// Only for a connection with a password, which the app stores itself.
    pub refresh_token: Option<Secret>,
}

/// A locked sign-in and the revision it was read at.
#[derive(Debug)]
pub struct SealedSignIn {
    pub envelope: Envelope,
    pub revision: i64,
}

impl<S: SecretStore> AccountClient<S> {
    /// Fails with [`MinecraftError::Unavailable`] at an API from before
    /// Minecraft accounts. One where they are only turned off answers.
    pub async fn minecraft_connections(&self) -> Result<ConnectionStatus> {
        self.minecraft(Method::GET, "", |request| request).await
    }

    /// Starts a sign-in at Microsoft that comes back to `localhost:<port>`, for
    /// another connection or for the one `again`.
    pub async fn start_minecraft_connection(
        &self,
        port: u16,
        again: Option<ConnectionId>,
    ) -> Result<ConnectStart> {
        #[derive(Serialize)]
        struct Body {
            port: u16,
            #[serde(skip_serializing_if = "Option::is_none")]
            id: Option<ConnectionId>,
        }
        let body = Body { port, id: again };
        let start: ConnectStart = self.post_minecraft("/connect/start", &body).await?;
        if start.authorize_url.scheme() != "https" || again.is_some_and(|id| id != start.id) {
            return Err(unreadable("/connect/start"));
        }
        Ok(start)
    }

    /// Trades the code the browser brought for tokens and has the API store
    /// the sign-in, in place of an older one of the connection.
    pub async fn finish_minecraft_connection(
        &self,
        code: &Secret,
        state: &str,
    ) -> Result<(MicrosoftTokens, Connection)> {
        #[derive(Deserialize)]
        struct Finished {
            access_token: Secret,
            connection: Connection,
        }
        let finished: Finished = self
            .finish_connection(code, state, Protection::Server)
            .await?;
        let tokens = MicrosoftTokens {
            access_token: finished.access_token,
            refresh_token: None,
        };
        Ok((tokens, finished.connection))
    }

    /// Trades the code for tokens, the refresh token too, and stores nothing.
    pub async fn redeem_minecraft_code(
        &self,
        code: &Secret,
        state: &str,
    ) -> Result<MicrosoftTokens> {
        self.finish_connection(code, state, Protection::Password)
            .await
    }

    async fn finish_connection<T: DeserializeOwned>(
        &self,
        code: &Secret,
        state: &str,
        protection: Protection,
    ) -> Result<T> {
        let body = json!({ "code": code, "state": state, "protection": protection });
        self.post_minecraft("/connect/finish", &body).await
    }

    /// The locked sign-in, or [`MinecraftError::NotConnected`] when there is
    /// none, though one without a password may be there.
    pub async fn sealed_minecraft_sign_in(&self, id: ConnectionId) -> Result<SealedSignIn> {
        #[derive(Deserialize)]
        struct Answer {
            envelope: String,
            revision: i64,
        }
        let answer: Answer = self
            .minecraft(Method::GET, &format!("/{id}/sealed"), |request| request)
            .await?;
        Ok(SealedSignIn {
            envelope: Envelope::parse(&answer.envelope)?,
            revision: answer.revision,
        })
    }

    /// Stores a locked sign-in in place of the one at `expected_revision`, or
    /// of whatever is there. Fails with [`MinecraftError::Changed`] when
    /// that revision is no longer the current one.
    pub async fn store_sealed_minecraft_sign_in(
        &self,
        id: ConnectionId,
        envelope: &Envelope,
        expected_revision: Option<i64>,
    ) -> Result<Connection> {
        let body = json!({
            "envelope": envelope.to_json(),
            "expected_revision": expected_revision,
        });
        self.minecraft(Method::PUT, &format!("/{id}/sealed"), |request| {
            request.json(&body)
        })
        .await
    }

    /// A new Microsoft access token. For a connection with a password it takes
    /// the unlocked refresh token, and the new one that comes back is the
    /// caller's to store.
    pub async fn renew_minecraft_sign_in(
        &self,
        id: ConnectionId,
        refresh_token: Option<&Secret>,
    ) -> Result<MicrosoftTokens> {
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            refresh_token: Option<&'a Secret>,
        }
        self.post_minecraft(&format!("/{id}/token"), &Body { refresh_token })
            .await
    }

    /// Turns the password off by giving the API the unlocked refresh token.
    pub async fn unseal_minecraft_sign_in(
        &self,
        id: ConnectionId,
        refresh_token: &Secret,
        expected_revision: i64,
    ) -> Result<Connection> {
        let body = json!({
            "refresh_token": refresh_token,
            "expected_revision": expected_revision,
        });
        self.post_minecraft(&format!("/{id}/unseal"), &body).await
    }

    /// Tells the API whose Minecraft account the connection at
    /// `expected_revision` is. An older connection of the same Minecraft
    /// account is gone afterwards, and this one has its place. Fails with
    /// [`MinecraftError::Changed`] when that revision is no longer the current
    /// one, since another account may be connected by then.
    pub async fn store_minecraft_profile(
        &self,
        id: ConnectionId,
        profile: &Profile,
        expected_revision: i64,
    ) -> Result<Connection> {
        let body = json!({
            "uuid": profile.uuid,
            "name": profile.name,
            "expected_revision": expected_revision,
        });
        self.minecraft(Method::PUT, &format!("/{id}/profile"), |request| {
            request.json(&body)
        })
        .await
    }

    /// Makes the connection the default one, on every computer.
    pub async fn make_minecraft_default(&self, id: ConnectionId) -> Result<ConnectionStatus> {
        self.minecraft(Method::PUT, &format!("/{id}/default"), |request| request)
            .await
    }

    /// Deletes the saved sign-in from the API, and returns what is left.
    pub async fn disconnect_minecraft(&self, id: ConnectionId) -> Result<ConnectionStatus> {
        self.minecraft(Method::DELETE, &format!("/{id}"), |request| request)
            .await
    }

    async fn post_minecraft<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T> {
        self.minecraft(Method::POST, path, |request| request.json(body))
            .await
    }

    async fn minecraft<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        build: impl Fn(RequestBuilder) -> RequestBuilder,
    ) -> Result<T> {
        let response = self.send(method, &format!("{PATH}{path}"), build).await?;
        let body = Secret::new(accepted(response).await?.text().await?);
        serde_json::from_str(body.expose()).map_err(|_| unreadable(path))
    }
}

/// `response`, or what its refusal means here.
async fn accepted(response: Response) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let path = response.url().path().to_string();
    let header = response.headers().get(ERROR_CODE_HEADER);
    let code = header.and_then(|code| code.to_str().ok().map(str::to_string));
    let body = response.text().await?;
    Err(match (status, code.as_deref()) {
        (_, Some("minecraft_not_connected")) => MinecraftError::NotConnected,
        (_, Some("minecraft_too_many_accounts")) => MinecraftError::TooManyAccounts,
        (_, Some("minecraft_password_required")) => MinecraftError::PasswordRequired,
        (_, Some("minecraft_reconnect_needed")) => MinecraftError::ReconnectNeeded,
        (_, Some("minecraft_revision_conflict")) => MinecraftError::Changed,
        // A server from before this feature answers with a bare 404.
        (StatusCode::NOT_FOUND, _) if matches!(body.trim(), "" | NOT_AVAILABLE) => {
            MinecraftError::Unavailable
        }
        (StatusCode::NOT_FOUND, _) => MinecraftError::NotConnected,
        // These routes refuse a token for no reason but its missing scope.
        (StatusCode::FORBIDDEN, _) => MinecraftError::SignInAgain,
        _ => refusal(&path, status, &body).into(),
    })
}

/// Doesn't say what was unexpected, because that may hold a token.
fn unreadable(path: &str) -> MinecraftError {
    let error = anyhow!("{PATH}{path} answered with something unexpected");
    MinecraftError::Failed(error.context(ErrorCode::BadResponse))
}

#[cfg(test)]
mod tests {
    use envelope::Owner;
    use httpmock::Method::{DELETE, GET, POST, PUT};

    use super::*;
    use crate::{
        account::client::testing::{Api, MemorySecrets, client},
        error::is_signed_out,
    };

    fn secret(text: &str) -> Secret {
        Secret::new(text.to_string())
    }

    const ID: ConnectionId = ConnectionId(Uuid::from_u128(7));

    fn at(path: &str) -> String {
        format!("/account/minecraft/{ID}{path}")
    }

    fn connection() -> serde_json::Value {
        json!({
            "id": ID,
            "is_default": true,
            "protection": "server",
            "revision": 3,
            "needs_reconnect": false,
            "uuid": "069a79f4-44e9-4726-a5be-fca90e38aaf5",
            "name": "Notch",
            "connected_at": 1_796_083_200,
        })
    }

    #[tokio::test]
    async fn the_connections_are_read_with_the_accounts_token() {
        let api = Api::start();
        api.mock(|when, then| {
            when.method(GET)
                .path("/account/minecraft")
                .header("authorization", "Bearer access");
            then.status(200)
                .json_body(json!({ "enabled": true, "connections": [connection()] }));
        });

        let client = client(&MemorySecrets::signed_in());
        let status = client.minecraft_connections().await.unwrap();

        assert!(status.enabled);
        let connection = &status.connections[0];
        assert!(connection.id == ID && connection.is_default);
        assert_eq!(connection.protection, Protection::Server);
        assert_eq!(connection.revision, 3);
        assert_eq!(connection.connected_at.timestamp(), 1_796_083_200);
        // Minecraft writes the same id without dashes.
        let uuid = Uuid::parse_str("069a79f444e94726a5befca90e38aaf5").unwrap();
        let name = "Notch".to_string();
        assert!(connection.is_of(&Profile { uuid, name }));
        let name = "jeb_".to_string();
        assert!(!connection.is_of(&Profile { uuid, name }));
    }

    #[tokio::test]
    async fn connecting_with_and_without_a_password_differs_in_what_comes_back() {
        let api = Api::start();
        api.mock(|when, then| {
            when.method(POST)
                .path("/account/minecraft/connect/finish")
                .json_body(json!({ "code": "code", "state": "state", "protection": "server" }));
            then.status(200).json_body(json!({
                "access_token": "microsoft", "expires_in": 3600, "connection": connection(),
            }));
        });
        api.mock(|when, then| {
            when.method(POST)
                .path("/account/minecraft/connect/finish")
                .json_body(json!({ "code": "code", "state": "state", "protection": "password" }));
            then.status(200).json_body(json!({
                "access_token": "microsoft", "expires_in": 3600, "refresh_token": "refresh-1",
            }));
        });

        let client = client(&MemorySecrets::signed_in());
        let code = secret("code");
        let (tokens, connection) = client
            .finish_minecraft_connection(&code, "state")
            .await
            .unwrap();
        assert_eq!(tokens.access_token.expose(), "microsoft");
        assert_eq!(connection.revision, 3);

        let tokens = client.redeem_minecraft_code(&code, "state").await.unwrap();
        assert_eq!(tokens.refresh_token, Some(secret("refresh-1")));
    }

    #[tokio::test]
    async fn a_renewal_sends_a_refresh_token_only_when_given_one() {
        let api = Api::start();
        let mocks = [json!({}), json!({ "refresh_token": "unlocked" })].map(|body| {
            api.mock(|when, then| {
                when.method(POST).path(at("/token")).json_body(body);
                then.status(200)
                    .json_body(json!({ "access_token": "microsoft", "expires_in": 3600 }));
            })
        });
        let client = client(&MemorySecrets::signed_in());
        client.renew_minecraft_sign_in(ID, None).await.unwrap();
        mocks[0].assert();
        let unlocked = secret("unlocked");
        client
            .renew_minecraft_sign_in(ID, Some(&unlocked))
            .await
            .unwrap();
        mocks[1].assert();
    }

    #[tokio::test]
    async fn refusals_have_their_own_errors() {
        let api = Api::start();
        let client = client(&MemorySecrets::signed_in());
        for (status, code, body, expected) in [
            (
                404,
                Some("minecraft_not_connected"),
                "No account",
                "NotConnected",
            ),
            (
                409,
                Some("minecraft_password_required"),
                "",
                "PasswordRequired",
            ),
            (
                409,
                Some("minecraft_reconnect_needed"),
                "",
                "ReconnectNeeded",
            ),
            (409, Some("minecraft_revision_conflict"), "", "Changed"),
            (
                409,
                Some("minecraft_too_many_accounts"),
                "",
                "TooManyAccounts",
            ),
            (
                404,
                None,
                "Minecraft accounts are not available",
                "Unavailable",
            ),
            (404, None, "", "Unavailable"),
            (403, Some("insufficient_scope"), "", "SignInAgain"),
        ] {
            let mut mock = api.mock(|when, then| {
                when.method(POST).path(at("/token"));
                let then = then.status(status).body(body);
                if let Some(code) = code {
                    then.header("X-Quadrant-Error-Code", code);
                }
            });
            let error = client.renew_minecraft_sign_in(ID, None).await.unwrap_err();
            assert_eq!(format!("{error:?}"), expected);
            mock.delete();
        }
    }

    #[tokio::test]
    async fn an_envelope_is_stored_at_the_revision_it_was_read_at() {
        let api = Api::start();
        let password = secret::Password::new("password".into()).unwrap();
        let (envelope, _) =
            Envelope::seal(&secret("refresh"), &password, &Owner::new("user", ID)).unwrap();
        let text = envelope.to_json();
        api.mock(|when, then| {
            when.method(GET).path(at("/sealed"));
            then.status(200)
                .json_body(json!({ "envelope": text, "revision": 4 }));
        });
        let stored = [json!(4), json!(null)].map(|revision| {
            api.mock(|when, then| {
                when.method(PUT)
                    .path(at("/sealed"))
                    .json_body(json!({ "envelope": text, "expected_revision": revision }));
                then.status(200).json_body(connection());
            })
        });

        let client = client(&MemorySecrets::signed_in());
        let sealed = client.sealed_minecraft_sign_in(ID).await.unwrap();
        assert_eq!(sealed.revision, 4);
        for revision in [Some(sealed.revision), None] {
            client
                .store_sealed_minecraft_sign_in(ID, &sealed.envelope, revision)
                .await
                .unwrap();
        }
        stored.iter().for_each(httpmock::Mock::assert);
    }

    #[tokio::test]
    async fn a_profile_names_the_connection_it_belongs_to() {
        let api = Api::start();
        let stored = api.mock(|when, then| {
            when.method(PUT).path(at("/profile")).json_body(json!({
                "uuid": "069a79f4-44e9-4726-a5be-fca90e38aaf5",
                "name": "Notch",
                "expected_revision": 3,
            }));
            then.status(200).json_body(connection());
        });
        let profile = Profile {
            uuid: Uuid::parse_str("069a79f444e94726a5befca90e38aaf5").unwrap(),
            name: "Notch".to_string(),
        };
        let client = client(&MemorySecrets::signed_in());
        client
            .store_minecraft_profile(ID, &profile, 3)
            .await
            .unwrap();
        stored.assert();
    }

    #[tokio::test]
    async fn connecting_again_names_the_connection_and_gets_no_other() {
        let api = Api::start();
        let other = Uuid::from_u128(8);
        let started = |body: serde_json::Value, id: Uuid| {
            api.mock(|when, then| {
                when.method(POST)
                    .path("/account/minecraft/connect/start")
                    .json_body(body);
                then.status(200).json_body(json!({
                    "id": id, "state": "state", "authorize_url": "https://login.example.com/",
                }));
            })
        };
        let new = started(json!({ "port": 4000 }), other);
        let mut again = started(json!({ "port": 4000, "id": ID }), ID.0);
        let client = client(&MemorySecrets::signed_in());
        let start = client.start_minecraft_connection(4000, None).await.unwrap();
        assert_eq!(start.id.0, other);
        new.assert();
        client
            .start_minecraft_connection(4000, Some(ID))
            .await
            .unwrap();
        again.assert();
        again.delete();
        started(json!({ "port": 4000, "id": ID }), other);
        assert!(
            client
                .start_minecraft_connection(4000, Some(ID))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_new_default_and_a_disconnect_answer_with_what_is_there() {
        let api = Api::start();
        api.mock(|when, then| {
            when.method(PUT).path(at("/default"));
            then.status(200)
                .json_body(json!({ "enabled": true, "connections": [connection()] }));
        });
        api.mock(|when, then| {
            when.method(DELETE).path(at(""));
            then.status(200)
                .json_body(json!({ "enabled": false, "connections": [] }));
        });
        let client = client(&MemorySecrets::signed_in());
        let status = client.make_minecraft_default(ID).await.unwrap();
        assert_eq!(status.connections.len(), 1);
        let status = client.disconnect_minecraft(ID).await.unwrap();
        assert!(!status.enabled && status.connections.is_empty());
    }

    #[tokio::test]
    async fn an_answer_that_cant_be_read_doesnt_show_its_tokens() {
        let api = Api::start();
        api.mock(|when, then| {
            when.method(POST).path(at("/token"));
            then.status(200).body(r#"{"access_token":["hunter2"]}"#);
        });
        let client = client(&MemorySecrets::signed_in());
        let error = client.renew_minecraft_sign_in(ID, None).await.unwrap_err();
        assert!(!format!("{error:?} {error}").contains("hunter2"));
    }

    #[tokio::test]
    async fn nobody_signed_in_is_no_minecraft_failure() {
        let _api = Api::start();
        let client = client(&MemorySecrets::default());
        let error = client.minecraft_connections().await.unwrap_err();
        assert!(is_signed_out(&error.into()));
    }
}
