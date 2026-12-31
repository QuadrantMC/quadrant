//! From a Microsoft access token to a Minecraft session: Xbox Live, its
//! security tokens (XSTS), then Minecraft's own services. All of it is asked
//! from the user's computer and never by the Quadrant API.

use std::time::Duration;

use anyhow::anyhow;
use chrono::{DateTime, Utc};
use reqwest::{RequestBuilder, Response, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use uuid::Uuid;

use super::{MinecraftError, secret::Secret};
use crate::{account::client::HTTP_CLIENT, error::ErrorCode};

/// The variable a test names one stand-in for all of these hosts in.
const TEST_BASE: &str = "QUADRANT_TEST_MINECRAFT_API_BASE";
const XBOX_LIVE: &str = "https://user.auth.xboxlive.com";
const XSTS: &str = "https://xsts.auth.xboxlive.com";
const MINECRAFT: &str = "https://api.minecraftservices.com";
/// A session is given up this long before it expires, so that whoever gets it
/// has time to use it.
const EXPIRY_MARGIN: Duration = Duration::from_secs(5 * 60);

/// The Minecraft: Java Edition profile of an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub uuid: Uuid,
    pub name: String,
}

/// Being signed in to Minecraft. It is only ever kept in memory.
#[derive(Debug, Clone)]
pub struct MinecraftSession {
    pub access_token: Secret,
    pub profile: Profile,
    pub expires_at: DateTime<Utc>,
}

impl MinecraftSession {
    pub fn is_fresh(&self) -> bool {
        Utc::now() + EXPIRY_MARGIN < self.expires_at
    }
}

/// Trades a Microsoft access token for a Minecraft session.
pub async fn log_in(
    microsoft_token: &Secret,
    user_agent: &str,
) -> Result<MinecraftSession, MinecraftError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct XboxToken {
        token: Secret,
    }
    let ticket = Secret::new(format!("d={}", microsoft_token.expose()));
    let xbox: XboxToken = xbox_answer(
        post(XBOX_LIVE, "/user/authenticate", user_agent)
            .json(&json!({
                "Properties": {
                    "AuthMethod": "RPS",
                    "SiteName": "user.auth.xboxlive.com",
                    "RpsTicket": ticket,
                },
                "RelyingParty": "http://auth.xboxlive.com",
                "TokenType": "JWT",
            }))
            .send()
            .await?,
    )
    .await?;

    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct XstsToken {
        token: Secret,
        display_claims: DisplayClaims,
    }
    #[derive(Deserialize)]
    struct DisplayClaims {
        xui: Vec<UserClaim>,
    }
    #[derive(Deserialize)]
    struct UserClaim {
        uhs: String,
    }
    let xsts: XstsToken = xbox_answer(
        post(XSTS, "/xsts/authorize", user_agent)
            .json(&json!({
                "Properties": { "SandboxId": "RETAIL", "UserTokens": [xbox.token] },
                "RelyingParty": "rp://api.minecraftservices.com/",
                "TokenType": "JWT",
            }))
            .send()
            .await?,
    )
    .await?;
    let Some(UserClaim { uhs }) = xsts.display_claims.xui.first() else {
        return Err(unreadable("/xsts/authorize"));
    };

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Identity {
        identity_token: Secret,
    }
    #[derive(Deserialize)]
    struct Login {
        access_token: Secret,
        expires_in: u32,
    }
    let identity = Identity {
        identity_token: Secret::new(format!("XBL3.0 x={uhs};{}", xsts.token.expose())),
    };
    let response = post(MINECRAFT, "/authentication/login_with_xbox", user_agent)
        .json(&identity)
        .send()
        .await?;
    if response.status() == StatusCode::FORBIDDEN {
        return Err(MinecraftError::NotApproved);
    }
    let login: Login = answer(response).await?;
    let expires_at = Utc::now() + Duration::from_secs(login.expires_in.into());
    Ok(MinecraftSession {
        profile: profile(&login.access_token, user_agent).await?,
        access_token: login.access_token,
        expires_at,
    })
}

async fn profile(access_token: &Secret, user_agent: &str) -> Result<Profile, MinecraftError> {
    #[derive(Deserialize)]
    struct Answer {
        id: String,
        name: String,
    }
    let path = "/minecraft/profile";
    let response = HTTP_CLIENT
        .get(minecraft_url(path))
        .header("User-Agent", user_agent)
        .bearer_auth(access_token.expose())
        .send()
        .await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err(MinecraftError::NoMinecraft);
    }
    let Answer { id, name } = answer(response).await?;
    let uuid = Uuid::parse_str(&id).map_err(|_| unreadable(path))?;
    Ok(Profile { uuid, name })
}

fn post(base: &str, path: &str, user_agent: &str) -> RequestBuilder {
    HTTP_CLIENT
        .post(url(base, path))
        .header("User-Agent", user_agent)
        .header("Accept", "application/json")
}

fn url(base: &str, path: &str) -> String {
    let base = test_base().unwrap_or_else(|| base.to_string());
    format!("{base}{path}")
}

pub(super) fn minecraft_url(path: &str) -> String {
    url(MINECRAFT, path)
}

pub(super) fn test_base() -> Option<String> {
    cfg!(any(test, feature = "test-support"))
        .then(|| std::env::var(TEST_BASE).ok())
        .flatten()
}

/// [`answer`] of Xbox Live, whose refusals say in `XErr` what is wrong with the
/// account.
async fn xbox_answer<T: DeserializeOwned>(response: Response) -> Result<T, MinecraftError> {
    #[derive(Deserialize)]
    struct Refusal {
        #[serde(rename = "XErr")]
        code: u64,
    }
    if response.status().is_success() {
        return answer(response).await;
    }
    let (path, status) = (response.url().path().to_string(), response.status());
    let refusal: Option<Refusal> = serde_json::from_str(&response.text().await?).ok();
    Err(match refusal.map(|refusal| refusal.code) {
        Some(2_148_916_233) => MinecraftError::NoXboxAccount,
        Some(2_148_916_235) => MinecraftError::CountryUnavailable,
        Some(2_148_916_236 | 2_148_916_237) => MinecraftError::AdultVerification,
        Some(2_148_916_238) => MinecraftError::ChildAccount,
        code => refused(&path, status, code),
    })
}

/// The JSON of an answer. Neither its text nor what is wrong with it goes into
/// an error, because that may hold a token.
pub(super) async fn answer<T: DeserializeOwned>(response: Response) -> Result<T, MinecraftError> {
    let (path, status) = (response.url().path().to_string(), response.status());
    if !status.is_success() {
        return Err(refused(&path, status, None));
    }
    let body = Secret::new(response.text().await?);
    serde_json::from_str(body.expose()).map_err(|_| unreadable(&path))
}

/// What an answer that is no success means. Only a host with trouble of its own
/// is [`ErrorCode::Server`], since that counts as one that can't be reached. And
/// as these hosts don't know the Quadrant account, theirs is never
/// [`ErrorCode::Forbidden`], whose text asks to sign in to it again.
pub(super) fn refused(path: &str, status: StatusCode, code: Option<u64>) -> MinecraftError {
    let said = match code {
        Some(code) => format!("{path} answered {status} with the code {code}"),
        None => format!("{path} answered {status}"),
    };
    let code = match (status, code) {
        (StatusCode::TOO_MANY_REQUESTS, _) => ErrorCode::RateLimited,
        (_, None) if status.is_server_error() => ErrorCode::Server,
        _ => {
            log::warn!("Refused: {said}");
            return MinecraftError::Refused(said);
        }
    };
    MinecraftError::Failed(anyhow!(said).context(code))
}

pub(super) fn unreadable(path: &str) -> MinecraftError {
    let error = anyhow!("{path} answered with something unexpected");
    MinecraftError::Failed(error.context(ErrorCode::BadResponse))
}

#[cfg(test)]
mod tests {
    use httpmock::{
        Method::{GET, POST},
        Mock,
    };
    use serde_json::Value;

    use super::*;
    use crate::{
        account::client::testing::Api,
        error::{is_unreachable, user_facing},
    };

    /// Xbox Live and Minecraft in one server, until a test stands another
    /// answer in front.
    struct Hosts {
        api: Api,
    }

    impl Hosts {
        fn start() -> Self {
            let api = Api::start();
            unsafe { std::env::set_var(TEST_BASE, api.base_url()) };
            Self { api }
        }

        fn answer(&self, path: &str, status: u16, body: Value) -> Mock<'_> {
            self.api.mock(|when, then| {
                when.path(path);
                then.status(status).json_body(body);
            })
        }

        fn accept_xbox(&self) {
            self.answer("/user/authenticate", 200, json!({ "Token": "xbox-token" }));
        }

        fn accept_xsts(&self) {
            let claims = json!({ "xui": [{ "uhs": "hash" }] });
            let body = json!({ "Token": "xsts-token", "DisplayClaims": claims });
            self.answer("/xsts/authorize", 200, body);
        }

        fn accept_login(&self) {
            let body = json!({ "access_token": "minecraft-token", "expires_in": 86_400 });
            self.answer("/authentication/login_with_xbox", 200, body);
        }

        async fn log_in(&self) -> Result<MinecraftSession, MinecraftError> {
            log_in(&Secret::new("microsoft-token".into()), "test-agent").await
        }
    }

    impl Drop for Hosts {
        fn drop(&mut self) {
            unsafe { std::env::remove_var(TEST_BASE) };
        }
    }

    #[tokio::test]
    async fn a_microsoft_token_becomes_a_session() {
        let hosts = Hosts::start();
        let steps = [
            hosts.api.mock(|when, then| {
                when.method(POST)
                    .path("/user/authenticate")
                    .json_body(json!({
                        "Properties": {
                            "AuthMethod": "RPS",
                            "SiteName": "user.auth.xboxlive.com",
                            "RpsTicket": "d=microsoft-token",
                        },
                        "RelyingParty": "http://auth.xboxlive.com",
                        "TokenType": "JWT",
                    }));
                then.status(200)
                    .json_body(json!({ "Token": "xbox-token", "NotAfter": "later" }));
            }),
            hosts.api.mock(|when, then| {
                when.method(POST).path("/xsts/authorize").json_body(json!({
                    "Properties": { "SandboxId": "RETAIL", "UserTokens": ["xbox-token"] },
                    "RelyingParty": "rp://api.minecraftservices.com/",
                    "TokenType": "JWT",
                }));
                then.status(200).json_body(json!({
                    "Token": "xsts-token",
                    "DisplayClaims": { "xui": [{ "uhs": "hash" }] },
                }));
            }),
            hosts.api.mock(|when, then| {
                when.method(POST)
                    .path("/authentication/login_with_xbox")
                    .json_body(json!({ "identityToken": "XBL3.0 x=hash;xsts-token" }));
                then.status(200)
                    .json_body(json!({ "access_token": "minecraft-token", "expires_in": 86_400 }));
            }),
            hosts.api.mock(|when, then| {
                when.method(GET)
                    .path("/minecraft/profile")
                    .header("authorization", "Bearer minecraft-token");
                then.status(200).json_body(
                    json!({ "id": "069a79f444e94726a5befca90e38aaf5", "name": "Notch" }),
                );
            }),
        ];

        let session = hosts.log_in().await.unwrap();

        steps.iter().for_each(Mock::assert);
        assert_eq!(session.access_token.expose(), "minecraft-token");
        assert_eq!(session.profile.name, "Notch");
        assert_eq!(
            session.profile.uuid.to_string(),
            "069a79f4-44e9-4726-a5be-fca90e38aaf5"
        );
        assert!(session.is_fresh());
        assert!(!format!("{session:?}").contains("minecraft-token"));
    }

    #[tokio::test]
    async fn what_xbox_says_is_wrong_with_the_account_has_its_own_error() {
        let hosts = Hosts::start();
        hosts.accept_xbox();
        for (code, expected) in [
            (2_148_916_233_u64, "NoXboxAccount"),
            (2_148_916_235, "CountryUnavailable"),
            (2_148_916_236, "AdultVerification"),
            (2_148_916_237, "AdultVerification"),
            (2_148_916_238, "ChildAccount"),
        ] {
            let body = json!({ "XErr": code, "Message": "", "Redirect": "https://xbox.com" });
            let mut refusal = hosts.answer("/xsts/authorize", 401, body);
            let error = hosts.log_in().await.unwrap_err();
            assert_eq!(format!("{error:?}"), expected);
            refusal.delete();
        }
        hosts.answer("/xsts/authorize", 401, json!({ "XErr": 1 }));
        let error = hosts.log_in().await.unwrap_err();
        assert!(matches!(error, MinecraftError::Refused(_)), "{error:?}");
        assert!(error.to_string().contains("code 1"), "{error}");
    }

    #[tokio::test]
    async fn only_a_host_in_trouble_counts_as_unreachable() {
        let hosts = Hosts::start();
        hosts.accept_xbox();
        hosts.accept_xsts();
        hosts.accept_login();
        for (status, is_away) in [(401, false), (403, false), (500, true), (503, true)] {
            let mut answer = hosts.answer("/minecraft/profile", status, json!({}));
            let error = hosts.log_in().await.unwrap_err();
            let counts = matches!(&error, MinecraftError::Failed(error) if is_unreachable(error));
            assert_eq!(counts, is_away, "{status}: {error:?}");
            answer.delete();
        }
    }

    #[tokio::test]
    async fn mojangs_refusals_tell_the_app_from_the_account() {
        let hosts = Hosts::start();
        hosts.accept_xbox();
        hosts.accept_xsts();
        let mut unapproved = hosts.answer("/authentication/login_with_xbox", 403, json!({}));
        let error = hosts.log_in().await.unwrap_err();
        assert!(matches!(error, MinecraftError::NotApproved), "{error:?}");

        unapproved.delete();
        hosts.accept_login();
        hosts.answer("/minecraft/profile", 404, json!({ "error": "NOT_FOUND" }));
        let error = hosts.log_in().await.unwrap_err();
        assert!(matches!(error, MinecraftError::NoMinecraft), "{error:?}");
    }

    #[tokio::test]
    async fn an_unreadable_answer_never_shows_the_token_in_it() {
        let hosts = Hosts::start();
        hosts.answer("/user/authenticate", 200, json!({ "token": "hunter2" }));
        let error = hosts.log_in().await.unwrap_err();
        assert!(!format!("{error:?} {error}").contains("hunter2"));
        let MinecraftError::Failed(error) = error else {
            panic!("{error:?}");
        };
        assert_eq!(user_facing(error).to_string(), "errorBadResponse");
    }
}
