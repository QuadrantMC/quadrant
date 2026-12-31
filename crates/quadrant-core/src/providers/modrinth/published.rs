//! The files that a Modrinth modpack is made of, looked up together.

use std::collections::HashMap;

use super::{API, PROJECTS_PER_REQUEST, Record, public_versions};
use crate::{
    Result,
    http::List,
    providers::{Project, Published},
};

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

/// Those of the projects that Modrinth knows and Quadrant can install.
pub(in crate::providers) async fn projects(ids: &[&str]) -> Result<Vec<Project>> {
    let mut projects = Vec::new();
    for ids in ids.chunks(PROJECTS_PER_REQUEST) {
        let query = [("ids", serde_json::to_string(ids)?)];
        let found: List<Record> = API.get("/v2/projects", &query).await?;
        let found = found.into_iter();
        projects.extend(found.filter_map(|record| record.into_installable().ok()));
    }
    Ok(projects)
}
