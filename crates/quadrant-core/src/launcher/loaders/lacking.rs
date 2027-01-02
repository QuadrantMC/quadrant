//! A version of a loader that is there without everything that it needs.

use crate::error::{ErrorCode, is_not_found};

/// Says of an `error` that a server doesn't have a file that the loader needs,
/// which is not the same as not having the loader.
pub(super) fn file_not_found(error: anyhow::Error) -> anyhow::Error {
    if is_not_found(&error) {
        error.context(ErrorCode::LoaderFileNotFound)
    } else {
        error
    }
}

/// Whether [`file_not_found`] said so of `error`.
pub(super) fn lacks_file(error: &anyhow::Error) -> bool {
    ErrorCode::classify(error) == Some(ErrorCode::LoaderFileNotFound)
}
