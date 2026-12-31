//! The loader of an instance for another launcher, which has to be told the
//! version.

use serde_json::Value;

use super::{
    AT_START, ListedLoader, OFFERED, choose, fabric_like, installed_for, is_made, record::Record,
    version_id, versions,
};
use crate::{
    Result,
    error::ErrorCode,
    launcher::{
        files,
        instance::{InstanceLoader, LoaderVersion},
        shared::Shared,
    },
    models::ModLoader,
};

/// One version of a loader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedLoader {
    pub kind: ModLoader,
    pub version: String,
}

/// The version of `wanted` that the instance has started with, or else would.
/// Only for the second is a network needed.
pub async fn pin(
    shared: &Shared,
    minecraft: &str,
    wanted: &InstanceLoader,
) -> Result<PinnedLoader> {
    let kind = wanted.kind;
    if !OFFERED.contains(&kind) {
        return Err(ErrorCode::LoaderUnavailable.into());
    }
    if let LoaderVersion::Exact { version } = &wanted.version {
        let version = version.clone();
        return Ok(PinnedLoader { kind, version });
    }
    let installed = Record::all(shared);
    let version = match installed_for(&installed, minecraft, wanted).first() {
        Some(record) => record.version.clone(),
        None => {
            let listed = versions(shared, kind, minecraft, AT_START).await?;
            let chosen = choose(&listed, &wanted.version);
            chosen.ok_or(ErrorCode::LoaderUnavailable)?.version.clone()
        }
    };
    Ok(PinnedLoader { kind, version })
}

/// The version file of a loader that is made like Fabric.
pub async fn version_file(
    shared: &Shared,
    minecraft: &str,
    loader: &PinnedLoader,
) -> Result<Value> {
    if !OFFERED.contains(&loader.kind) || is_made(loader.kind) {
        return Err(ErrorCode::LoaderUnavailable.into());
    }
    let id = version_id(loader.kind, &loader.version, minecraft);
    if let Ok(file) = files::read_json(&shared.version_file(&id)?) {
        return Ok(file);
    }
    let listed = ListedLoader {
        version: loader.version.clone(),
        stable: true,
        recommended: false,
        published_as: loader.version.clone(),
    };
    fabric_like::version_file(shared, loader.kind, minecraft, &listed).await
}
