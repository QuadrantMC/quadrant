//! The files that a CurseForge modpack names, which are only numbers there.

use std::collections::HashMap;

#[cfg(feature = "launcher")]
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;

use super::{API, Answer, ModFile, Record, projects};
#[cfg(feature = "launcher")]
use crate::models::Side;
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
                .map(|file: ModFile| (file.id, file)),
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

/// Where these files do something, by their numbers, if their authors marked it.
#[cfg(feature = "launcher")]
pub(in crate::providers) async fn sides(files: &[u64]) -> Result<HashMap<u64, Side>> {
    let mut sides = HashMap::new();
    for ids in files.chunks(FILES_PER_REQUEST) {
        let found: Vec<Marked> = files_with(ids).await?;
        sides.extend(found.into_iter().filter_map(|file| {
            let marks = file.game_versions?.0;
            let has = |mark: &str| marks.iter().any(|it| it == mark);
            let side = match (has("Client"), has("Server")) {
                (true, true) => Side::Both,
                (true, false) => Side::Client,
                (false, true) => Side::Server,
                (false, false) => return None,
            };
            Some((file.id, side))
        }));
    }
    Ok(sides)
}

/// A file with its marks, which are among the versions it is for.
#[cfg(feature = "launcher")]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marked {
    id: u64,
    game_versions: Option<List<String>>,
}

async fn files_with<T: DeserializeOwned>(ids: &[u64]) -> Result<Vec<T>> {
    let answer: Result<Answer<List<T>>> =
        API.post("/v1/mods/files", &json!({ "fileIds": ids })).await;
    match answer {
        Ok(found) => Ok(found.data.0),
        Err(error) if is_not_found(&error) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}
