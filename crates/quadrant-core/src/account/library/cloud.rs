//! The library as the Quadrant API keeps it for an account. Nobody but the
//! account sees it, so neither a key nor a value is in an error or a log.

use std::collections::BTreeMap;

use anyhow::anyhow;
use chrono::{DateTime, Utc};
use reqwest::{Method, RequestBuilder, Response, StatusCode, header};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::item::Key;
use crate::{
    Result,
    account::client::{AccountClient, ERROR_CODE_HEADER, refusal},
    error::ErrorCode,
    ports::SecretStore,
};

const PATH: &str = "quadrant/library";

/// Everything that the account keeps.
#[derive(Clone, Deserialize)]
pub struct CloudLibrary {
    pub account_id: String,
    /// Rises with every change to any of it.
    pub revision: i64,
    /// The same for every account, until the server is brought back from a
    /// backup.
    #[serde(default)]
    pub epoch: Option<String>,
    /// When the user last deleted all of it.
    #[serde(default)]
    pub cleared: Option<i64>,
    /// When the account lost what it had of a modpack because it left that.
    #[serde(default)]
    pub left: BTreeMap<String, i64>,
    pub items: Vec<CloudItem>,
    /// Names all of this, to ask whether it is still so.
    #[serde(skip)]
    pub etag: Option<String>,
    /// What time it was for the API when it last said that this is so.
    #[serde(skip)]
    pub now: Option<DateTime<Utc>>,
}

#[derive(Clone, Deserialize)]
pub struct CloudItem {
    #[serde(flatten)]
    pub key: Key,
    pub value: Value,
    pub revision: i64,
}

#[derive(Clone, Serialize)]
pub struct Change {
    #[serde(flatten)]
    pub key: Key,
    /// `null` deletes it.
    pub value: Option<Value>,
    /// The revision of the item that this changes, or `null` of a new one.
    pub base: Option<i64>,
}

/// What became of changes. Each is in one of the lists.
#[derive(Deserialize)]
pub struct Changed {
    pub revision: i64,
    pub applied: Vec<Applied>,
    /// Somebody else changed these since.
    pub conflicts: Vec<Key>,
    /// They are about a modpack that the account isn't a member of.
    #[serde(default)]
    pub refused: Vec<Key>,
}

#[derive(Deserialize)]
pub struct Applied {
    #[serde(flatten)]
    pub key: Key,
    pub revision: i64,
}

/// Why none of some changes was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The account would have too much.
    Full,
    /// One of them is nothing that it takes.
    Invalid,
}

/// Each of these fails with [`ErrorCode::LibraryUnavailable`] at an API from
/// before the library.
impl<S: SecretStore> AccountClient<S> {
    /// The one that is `known`, as long as it is still the same.
    pub async fn library(&self, known: Option<CloudLibrary>) -> Result<CloudLibrary> {
        let etag = known.as_ref().and_then(|known| known.etag.as_deref());
        let build = |request: RequestBuilder| match etag {
            Some(etag) => request.header(header::IF_NONE_MATCH, etag),
            None => request,
        };
        let response = self.send(Method::GET, PATH, build).await?;
        let now = date_of(&response);
        if etag.is_some() && response.status() == StatusCode::NOT_MODIFIED {
            let known = known.ok_or(ErrorCode::BadResponse)?;
            return Ok(CloudLibrary { now, ..known });
        }
        let response = accepted(response).await?.map_err(unexpected)?;
        let etag = response.headers().get(header::ETAG);
        let etag = etag.and_then(|etag| etag.to_str().ok().map(str::to_string));
        let library = private_json(response).await?;
        Ok(CloudLibrary {
            etag,
            now,
            ..library
        })
    }

    /// Makes the changes, or none of them when it refuses them.
    pub async fn change_library(&self, changes: &[Change]) -> Result<Result<Changed, Refused>> {
        #[derive(Serialize)]
        struct Body<'a> {
            changes: &'a [Change],
        }
        let build = |request: RequestBuilder| request.json(&Body { changes });
        let response = self.send(Method::POST, PATH, build).await?;
        let changed: Changed = match accepted(response).await? {
            Ok(response) => private_json(response).await?,
            Err(refused) => return Ok(Err(refused)),
        };
        let told = changed.applied.iter().map(|applied| &applied.key);
        let mut told: Vec<_> = told
            .chain(&changed.conflicts)
            .chain(&changed.refused)
            .collect();
        let mut asked: Vec<_> = changes.iter().map(|change| &change.key).collect();
        told.sort();
        asked.sort();
        if told != asked {
            let error = anyhow!("{PATH} didn't say what became of every change");
            return Err(error.context(ErrorCode::BadResponse));
        }
        Ok(Ok(changed))
    }

    /// Deletes everything that the account keeps. Computers keep what they have.
    pub async fn clear_library(&self) -> Result<()> {
        let response = self.send(Method::DELETE, PATH, |request| request).await?;
        accepted(response).await?.map_err(unexpected)?;
        Ok(())
    }
}

/// What `json` reads, without the answer in the error.
async fn private_json<T: DeserializeOwned>(response: Response) -> Result<T> {
    let body = response.bytes().await?;
    serde_json::from_slice(&body).map_err(|error| {
        let place = format!("{}:{}", error.line(), error.column());
        anyhow!("{PATH} answered with something else, at {place}").context(ErrorCode::BadResponse)
    })
}

fn date_of(response: &Response) -> Option<DateTime<Utc>> {
    let date = response.headers().get(header::DATE)?.to_str().ok()?;
    Some(DateTime::parse_from_rfc2822(date).ok()?.to_utc())
}

fn unexpected(refused: Refused) -> anyhow::Error {
    anyhow!("{PATH} refused to answer: {refused:?}").context(ErrorCode::BadResponse)
}

async fn accepted(response: Response) -> Result<Result<Response, Refused>> {
    let status = response.status();
    if status.is_success() {
        return Ok(Ok(response));
    }
    let named = response.headers().get(ERROR_CODE_HEADER);
    let named = named.and_then(|code| code.to_str().ok().map(str::to_string));
    match (status, named.as_deref()) {
        (_, Some("library_full")) => Ok(Err(Refused::Full)),
        (_, Some("invalid_library_item")) => Ok(Err(Refused::Invalid)),
        (StatusCode::NOT_FOUND, None) => {
            Err(anyhow!("{PATH} isn't there").context(ErrorCode::LibraryUnavailable))
        }
        _ => Err(refusal(PATH, status, &response.text().await?)),
    }
}
