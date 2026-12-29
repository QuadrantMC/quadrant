//! The Minecraft account connected to a Quadrant ID: what the Quadrant API
//! keeps of it, and the way from there to a Minecraft session.
//!
//! The API stores the Microsoft sign-in (a refresh token). By default it keeps
//! it to itself and only answers with short-lived access tokens. With a
//! Minecraft password the app locks the refresh token in an [`envelope`] first.
//! The API then sees it only while it renews it, which takes a secret of the
//! API's own. So this is not end-to-end encryption, and no text may call it so.
//!
//! [`xbox::log_in`] goes from the access token to a session. No token,
//! password or key ends up in an error, a log or `Debug` output.

pub mod envelope;
pub mod secret;
pub mod xbox;

use std::fmt;

use anyhow::anyhow;
use chrono::{DateTime, Utc};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use url::Url;
use uuid::Uuid;

use super::client::{AccountClient, refusal};
use crate::{error::ErrorCode, ports::SecretStore};
use envelope::{Envelope, EnvelopeError};
use secret::Secret;
use xbox::Profile;

const PATH: &str = "account/minecraft";
const ERROR_CODE_HEADER: &str = "x-quadrant-error-code";
/// The API's words where the operator didn't set the feature up.
const NOT_AVAILABLE: &str = "Minecraft accounts are not available";

/// Why something about the Minecraft account didn't work. Each program has its
/// own words for these; `Display` has the ones of `quadrantmc`.
#[derive(Debug)]
pub enum MinecraftError {
    /// The API doesn't offer Minecraft accounts.
    Unavailable,
    /// This sign-in to Quadrant ID is from before Minecraft accounts, and only
    /// signing in again gets one that may use them.
    SignInAgain,
    /// No Minecraft account is connected.
    NotConnected,
    /// The saved sign-in is locked with a password this computer has to ask
    /// for.
    PasswordRequired,
    WrongPassword,
    /// Microsoft no longer accepts the saved sign-in.
    ReconnectNeeded,
    /// Another computer changed the connection meanwhile. Trying again works
    /// on what it stored.
    Changed,
    /// The saved sign-in was locked by a newer Quadrant.
    UpdateNeeded,
    /// The saved sign-in can't be read. Connecting again replaces it.
    Damaged,
    /// The Microsoft account never made an Xbox profile.
    NoXboxAccount,
    /// Xbox Live isn't available in the account's country.
    CountryUnavailable,
    /// Xbox wants proof that the user is an adult.
    AdultVerification,
    /// A child's account that isn't in a family group.
    ChildAccount,
    /// Mojang hasn't let this app in yet.
    NotApproved,
    /// The Microsoft account doesn't own Minecraft: Java Edition, or never
    /// picked a name in it.
    NoMinecraft,
    Failed(anyhow::Error),
}

impl fmt::Display for MinecraftError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "Minecraft accounts are not available on this server",
            Self::SignInAgain => "sign in to Quadrant ID again to use a Minecraft account",
            Self::NotConnected => "no Minecraft account is connected",
            Self::PasswordRequired => "the Minecraft password is needed on this computer",
            Self::WrongPassword => "wrong Minecraft password",
            Self::ReconnectNeeded => {
                "Microsoft no longer accepts the saved sign-in; connect Minecraft again"
            }
            Self::Changed => "another computer changed the Minecraft account; try again",
            Self::UpdateNeeded => "the saved sign-in was made by a newer Quadrant; update this one",
            Self::Damaged => "the saved sign-in can't be read; connect Minecraft again",
            Self::NoXboxAccount => "this Microsoft account has no Xbox profile yet",
            Self::CountryUnavailable => "Xbox Live isn't available in this account's country",
            Self::AdultVerification => "Xbox needs this account's owner to verify their age",
            Self::ChildAccount => {
                "this is a child's account; an adult has to add it to a Microsoft family group"
            }
            Self::NotApproved => "Mojang hasn't approved Quadrant for Minecraft sign-ins yet",
            Self::NoMinecraft => "this Microsoft account has no Minecraft: Java Edition profile",
            Self::Failed(error) => return write!(f, "{error:#}"),
        })
    }
}

impl From<anyhow::Error> for MinecraftError {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

impl From<reqwest::Error> for MinecraftError {
    fn from(error: reqwest::Error) -> Self {
        Self::Failed(error.into())
    }
}

/// `MinecraftError` is no `std::error::Error`, so that this can keep the
/// [`ErrorCode`] of a failure that has one.
impl From<MinecraftError> for anyhow::Error {
    fn from(error: MinecraftError) -> Self {
        match error {
            MinecraftError::Failed(error) => error,
            error => anyhow!("{error}"),
        }
    }
}

/// For an envelope read with a data key. One read with a password has the
/// wrong one instead of being [`MinecraftError::Damaged`].
impl From<EnvelopeError> for MinecraftError {
    fn from(error: EnvelopeError) -> Self {
        match error {
            EnvelopeError::Unsupported => Self::UpdateNeeded,
            EnvelopeError::Damaged | EnvelopeError::WrongKey => Self::Damaged,
            EnvelopeError::Failed => {
                Self::Failed(anyhow!("this computer couldn't lock or unlock the sign-in"))
            }
        }
    }
}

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

/// The connected Minecraft account. Its name is for display, and unknown until
/// a computer got a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    pub protection: Protection,
    /// Goes up with each change to what is stored.
    pub revision: i64,
    /// Whether Microsoft refused the saved sign-in.
    pub needs_reconnect: bool,
    pub uuid: Option<String>,
    pub name: Option<String>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub connected_at: DateTime<Utc>,
}

impl Connection {
    pub fn is_of(&self, profile: &Profile) -> bool {
        let uuid = self.uuid.as_deref().and_then(|id| Uuid::parse_str(id).ok());
        uuid == Some(profile.uuid) && self.name.as_deref() == Some(&profile.name)
    }
}

/// What the API has for the account.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ConnectionStatus {
    /// Whether the API offers Minecraft accounts at the moment.
    pub enabled: bool,
    pub connection: Option<Connection>,
}

/// A sign-in at Microsoft that the browser is to be sent to.
#[derive(Debug, Deserialize)]
pub struct ConnectStart {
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
    pub async fn minecraft_connection(&self) -> Result<ConnectionStatus> {
        self.minecraft(Method::GET, "", |request| request).await
    }

    /// Starts a sign-in at Microsoft that comes back to `localhost:<port>`.
    pub async fn start_minecraft_connection(&self, port: u16) -> Result<ConnectStart> {
        let start: ConnectStart = self
            .post_minecraft("/connect/start", &json!({ "port": port }))
            .await?;
        if start.authorize_url.scheme() != "https" {
            return Err(unreadable("/connect/start"));
        }
        Ok(start)
    }

    /// Trades the code the browser brought for tokens and has the API store
    /// the sign-in, in place of any older one.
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
    pub async fn sealed_minecraft_sign_in(&self) -> Result<SealedSignIn> {
        #[derive(Deserialize)]
        struct Answer {
            envelope: String,
            revision: i64,
        }
        let answer: Answer = self
            .minecraft(Method::GET, "/sealed", |request| request)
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
        envelope: &Envelope,
        expected_revision: Option<i64>,
    ) -> Result<Connection> {
        let body = json!({
            "envelope": envelope.to_json(),
            "expected_revision": expected_revision,
        });
        self.minecraft(Method::PUT, "/sealed", |request| request.json(&body))
            .await
    }

    /// A new Microsoft access token. For a connection with a password it takes
    /// the unlocked refresh token, and the new one that comes back is the
    /// caller's to store.
    pub async fn renew_minecraft_sign_in(
        &self,
        refresh_token: Option<&Secret>,
    ) -> Result<MicrosoftTokens> {
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            refresh_token: Option<&'a Secret>,
        }
        self.post_minecraft("/token", &Body { refresh_token }).await
    }

    /// Turns the password off by giving the API the unlocked refresh token.
    pub async fn unseal_minecraft_sign_in(
        &self,
        refresh_token: &Secret,
        expected_revision: i64,
    ) -> Result<Connection> {
        let body = json!({
            "refresh_token": refresh_token,
            "expected_revision": expected_revision,
        });
        self.post_minecraft("/unseal", &body).await
    }

    /// Tells the API whose Minecraft account the connection at
    /// `expected_revision` is, for display. Fails with
    /// [`MinecraftError::Changed`] when that revision is no longer the current
    /// one, since another account may be connected by then.
    pub async fn store_minecraft_profile(
        &self,
        profile: &Profile,
        expected_revision: i64,
    ) -> Result<Connection> {
        let body = json!({
            "uuid": profile.uuid.to_string(),
            "name": profile.name,
            "expected_revision": expected_revision,
        });
        self.minecraft(Method::PUT, "/profile", |request| request.json(&body))
            .await
    }

    /// Deletes the saved sign-in from the API.
    pub async fn disconnect_minecraft(&self) -> Result<()> {
        accepted(self.send(Method::DELETE, PATH, |request| request).await?).await?;
        Ok(())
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
    use httpmock::Method::{GET, POST, PUT};

    use super::*;
    use crate::{
        account::client::testing::{Api, MemorySecrets, client},
        error::is_signed_out,
    };

    fn secret(text: &str) -> Secret {
        Secret::new(text.to_string())
    }

    fn connection() -> serde_json::Value {
        json!({
            "protection": "server",
            "revision": 3,
            "needs_reconnect": false,
            "uuid": "069a79f4-44e9-4726-a5be-fca90e38aaf5",
            "name": "Notch",
            "connected_at": 1_796_083_200,
        })
    }

    #[tokio::test]
    async fn the_connection_is_read_with_the_accounts_token() {
        let api = Api::start();
        api.mock(|when, then| {
            when.method(GET)
                .path("/account/minecraft")
                .header("authorization", "Bearer access");
            then.status(200)
                .json_body(json!({ "enabled": true, "connection": connection() }));
        });

        let client = client(&MemorySecrets::signed_in());
        let status = client.minecraft_connection().await.unwrap();

        assert!(status.enabled);
        let connection = status.connection.unwrap();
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
                when.method(POST)
                    .path("/account/minecraft/token")
                    .json_body(body);
                then.status(200)
                    .json_body(json!({ "access_token": "microsoft", "expires_in": 3600 }));
            })
        });
        let client = client(&MemorySecrets::signed_in());
        client.renew_minecraft_sign_in(None).await.unwrap();
        mocks[0].assert();
        let unlocked = secret("unlocked");
        client
            .renew_minecraft_sign_in(Some(&unlocked))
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
                404,
                None,
                "Minecraft accounts are not available",
                "Unavailable",
            ),
            (404, None, "", "Unavailable"),
            (403, Some("insufficient_scope"), "", "SignInAgain"),
        ] {
            let mut mock = api.mock(|when, then| {
                when.method(POST).path("/account/minecraft/token");
                let then = then.status(status).body(body);
                if let Some(code) = code {
                    then.header("X-Quadrant-Error-Code", code);
                }
            });
            let error = client.renew_minecraft_sign_in(None).await.unwrap_err();
            assert_eq!(format!("{error:?}"), expected);
            mock.delete();
        }
    }

    #[tokio::test]
    async fn an_envelope_is_stored_at_the_revision_it_was_read_at() {
        let api = Api::start();
        let password = secret::Password::new("password".into()).unwrap();
        let (envelope, _) = Envelope::seal(&secret("refresh"), &password, "user").unwrap();
        let text = envelope.to_json();
        api.mock(|when, then| {
            when.method(GET).path("/account/minecraft/sealed");
            then.status(200)
                .json_body(json!({ "envelope": text, "revision": 4 }));
        });
        let stored = [json!(4), json!(null)].map(|revision| {
            api.mock(|when, then| {
                when.method(PUT)
                    .path("/account/minecraft/sealed")
                    .json_body(json!({ "envelope": text, "expected_revision": revision }));
                then.status(200).json_body(connection());
            })
        });

        let client = client(&MemorySecrets::signed_in());
        let sealed = client.sealed_minecraft_sign_in().await.unwrap();
        assert_eq!(sealed.revision, 4);
        for revision in [Some(sealed.revision), None] {
            client
                .store_sealed_minecraft_sign_in(&sealed.envelope, revision)
                .await
                .unwrap();
        }
        stored.iter().for_each(httpmock::Mock::assert);
    }

    #[tokio::test]
    async fn a_profile_names_the_connection_it_belongs_to() {
        let api = Api::start();
        let stored = api.mock(|when, then| {
            when.method(PUT)
                .path("/account/minecraft/profile")
                .json_body(json!({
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
        client.store_minecraft_profile(&profile, 3).await.unwrap();
        stored.assert();
    }

    #[tokio::test]
    async fn an_answer_that_cant_be_read_doesnt_show_its_tokens() {
        let api = Api::start();
        api.mock(|when, then| {
            when.method(POST).path("/account/minecraft/token");
            then.status(200).body(r#"{"access_token":["hunter2"]}"#);
        });
        let client = client(&MemorySecrets::signed_in());
        let error = client.renew_minecraft_sign_in(None).await.unwrap_err();
        assert!(!format!("{error:?} {error}").contains("hunter2"));
    }

    #[tokio::test]
    async fn nobody_signed_in_is_no_minecraft_failure() {
        let _api = Api::start();
        let client = client(&MemorySecrets::default());
        let error = client.minecraft_connection().await.unwrap_err();
        assert!(is_signed_out(&error.into()));
    }
}
