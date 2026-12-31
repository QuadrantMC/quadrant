//! What a sync ends with.

use std::fmt;

use anyhow::anyhow;

use crate::error::ErrorCode;

/// What is synced after a sync.
#[derive(Debug)]
pub struct SyncedSkins {
    /// The files of the library whose skins the account keeps.
    pub files: Vec<String>,
    /// How many skins the account keeps. It can be more than are here when some
    /// couldn't be downloaded, and more than `limit`.
    pub count: usize,
    /// How many it may keep.
    pub limit: usize,
    /// Why part of it wasn't done. The next sync tries that again.
    pub failed: Option<anyhow::Error>,
}

impl SyncedSkins {
    /// Whether the account can't keep another one.
    pub fn is_full(&self) -> bool {
        self.count >= self.limit
    }
}

/// Why nothing was synced. Each program has its own words for these; `Display`
/// has the ones of `quadrantmc`.
#[derive(Debug)]
pub enum SkinSyncError {
    /// The API is from before synced skins, so nothing about them should show.
    Unavailable,
    /// The account keeps this many skins, and may have no more.
    LimitReached(usize),
    Failed(anyhow::Error),
}

impl fmt::Display for SkinSyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => f.write_str("this server can't sync skins yet"),
            Self::LimitReached(1) => {
                f.write_str("you can sync only 1 skin; stop syncing that one first")
            }
            Self::LimitReached(limit) => write!(
                f,
                "you can sync up to {limit} skins; stop syncing one of them first"
            ),
            Self::Failed(error) => write!(f, "{error:#}"),
        }
    }
}

impl From<anyhow::Error> for SkinSyncError {
    fn from(error: anyhow::Error) -> Self {
        match error.downcast_ref() {
            Some(ErrorCode::SkinSyncUnavailable) => Self::Unavailable,
            _ => Self::Failed(error),
        }
    }
}

/// `SkinSyncError` is no `std::error::Error`, so that this can keep the
/// [`ErrorCode`] of a failure that has one.
impl From<SkinSyncError> for anyhow::Error {
    fn from(error: SkinSyncError) -> Self {
        let said = anyhow!("{error}");
        match error {
            SkinSyncError::Unavailable => said.context(ErrorCode::SkinSyncUnavailable),
            SkinSyncError::LimitReached(_) => said.context(ErrorCode::SkinLimitReached),
            SkinSyncError::Failed(error) => error,
        }
    }
}
