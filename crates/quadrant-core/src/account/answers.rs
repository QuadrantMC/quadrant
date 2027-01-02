//! How the API answers about friends and playing together: with bounded JSON,
//! and with a code for every refusal.

use anyhow::Context as _;
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;

use super::client::{AccountClient, ERROR_CODE_HEADER, refusal};
use crate::{Result, error::ErrorCode, ports::SecretStore};

/// More than any answer needs: 200 friends with what they play, or a session
/// with its guests.
const MAX_ANSWER: usize = 1 << 20;

fn code(name: &str) -> Option<ErrorCode> {
    Some(match name {
        "social_not_available" => ErrorCode::SocialUnavailable,
        "account_not_found" => ErrorCode::PersonMissing,
        "cannot_befriend_yourself" | "cannot_block_yourself" | "cannot_join_yourself" => {
            ErrorCode::PersonIsYou
        }
        "friend_limit_reached" => ErrorCode::FriendLimitReached,
        "too_many_requests_open" => ErrorCode::TooManyFriendRequests,
        "friend_not_available" => ErrorCode::FriendUnavailable,
        "person_blocked_by_you" => ErrorCode::PersonBlocked,
        "friend_not_found" | "block_not_found" => ErrorCode::FriendMissing,
        "p2p_not_available" | "play_not_configured" => ErrorCode::PlayUnavailable,
        "play_session_not_found" => ErrorCode::PlayOver,
        "play_guest_not_found" => ErrorCode::PlayGuestMissing,
        "play_session_full" => ErrorCode::PlayFull,
        "play_code_unknown" => ErrorCode::PlayCodeUnknown,
        "play_direct_only" => ErrorCode::PlayDirectOnly,
        _ => return None,
    })
}

impl<S: SecretStore> AccountClient<S> {
    /// Sends a request and reads the JSON that answers it. An API from before
    /// the route refuses it as `unknown`.
    pub(super) async fn ask<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        unknown: ErrorCode,
        build: impl Fn(RequestBuilder) -> RequestBuilder,
    ) -> Result<T> {
        let response = self.tell(method, path, unknown, build).await?;
        let body = bounded(response).await?;
        serde_json::from_slice(&body)
            .with_context(|| format!("{path} answered with something else"))
            .context(ErrorCode::BadResponse)
    }

    /// [`Self::ask`] for an answer that says nothing but that it worked.
    pub(super) async fn tell(
        &self,
        method: Method,
        path: &str,
        unknown: ErrorCode,
        build: impl Fn(RequestBuilder) -> RequestBuilder,
    ) -> Result<Response> {
        accepted(path, unknown, self.send(method, path, build).await?).await
    }
}

/// `response`, or why the API refused. Without a name for the reason, a missing
/// route is refused as `unknown`.
pub(super) async fn accepted(
    path: &str,
    unknown: ErrorCode,
    response: Response,
) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let header = response.headers().get(ERROR_CODE_HEADER);
    let named = header.and_then(|name| name.to_str().ok().map(str::to_string));
    let body = bounded(response).await?;
    let refused = refusal(path, status, &String::from_utf8_lossy(&body));
    let code = match named.as_deref() {
        Some(name) => code(name),
        None => (status == StatusCode::NOT_FOUND).then_some(unknown),
    };
    Err(match code {
        Some(code) => refused.context(code),
        None => refused,
    })
}

pub(super) async fn bounded(mut response: Response) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await? {
        if body.len() + part.len() > MAX_ANSWER {
            return Err(ErrorCode::BadResponse.into());
        }
        body.extend_from_slice(&part);
    }
    Ok(body)
}
