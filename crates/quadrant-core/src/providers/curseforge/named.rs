//! The files that a CurseForge modpack names, which are only numbers there.

use std::collections::HashMap;

use serde_json::json;

use super::{API, Answer, ModFile, Record, projects};
use crate::{
    Result,
    error::is_not_found,
    http::List,
    providers::{FileRef, NamedFile, Project},
};

/// Asked about at a time. The largest modpacks name some 500.
const FILES_PER_REQUEST: usize = 1000;

/// What CurseForge knows of each of `wanted`, in their order.
pub(in crate::providers) async fn named_files(wanted: &[FileRef]) -> Result<Vec<NamedFile>> {
    let mut files = HashMap::new();
    let mut found_projects = HashMap::new();
    for wanted in wanted.chunks(FILES_PER_REQUEST) {
        let ids: Vec<u64> = wanted.iter().map(|wanted| wanted.file).collect();
        files.extend(
            files_with(&ids)
                .await?
                .into_iter()
                .map(|file| (file.id, file)),
        );
        let mut ids: Vec<u64> = wanted.iter().map(|wanted| wanted.project).collect();
        ids.sort_unstable();
        ids.dedup();
        let records: Vec<Record> = projects(&ids).await?;
        found_projects.extend(
            records
                .into_iter()
                .map(|record| (record.id, Project::from(record))),
        );
    }
    let named = wanted.iter().map(|wanted| NamedFile {
        project: found_projects.get(&wanted.project).cloned(),
        // A file of another project is not the one that is meant.
        file: files
            .get(&wanted.file)
            .filter(|file| file.mod_id == wanted.project)
            .cloned()
            .map(Into::into),
    });
    Ok(named.collect())
}

async fn files_with(ids: &[u64]) -> Result<Vec<ModFile>> {
    let answer: Result<Answer<List<ModFile>>> =
        API.post("/v1/mods/files", &json!({ "fileIds": ids })).await;
    match answer {
        Ok(found) => Ok(found.data.0),
        Err(error) if is_not_found(&error) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}
