//! The files that a Modrinth modpack is made of, looked up together.

use std::collections::HashMap;

use super::public_versions;
use crate::{Result, providers::Published};

/// The files with these SHA-1s that anyone can download from Modrinth.
pub(in crate::providers) async fn published(sha1s: &[&str]) -> Result<HashMap<String, Published>> {
    let versions = public_versions(sha1s).await?;
    let files = versions.into_iter().filter_map(|(sha1, version)| {
        let file = version.file_with(&sha1)?.clone();
        let published = Published {
            project: version.project_id,
            file: file.into(),
        };
        Some((sha1, published))
    });
    Ok(files.collect())
}
