//! The list of a project's versions, each of which is one file to install.

use serde::Deserialize;

use super::{
    super::{
        FilePage, FileQuery, ProjectFile, ReleaseType,
        files::{FILES_PER_PAGE, known_loaders},
    },
    API, Version, check_provider_id,
};
use crate::{Result, http::List};

/// A version as the list of them has it, with what someone picks one by.
#[derive(Deserialize)]
struct ListedVersion {
    #[serde(flatten)]
    version: Version,
    id: String,
    name: Option<String>,
    version_type: Option<String>,
    downloads: Option<i64>,
    game_versions: Option<List<String>>,
    loaders: Option<List<String>>,
}

impl ListedVersion {
    /// What installing the version gets, unless it has no file.
    fn into_file(self) -> Option<ProjectFile> {
        let published = self.version.date_published;
        let file = self.version.main_file()?;
        Some(ProjectFile {
            id: self.id,
            name: self.name.unwrap_or_else(|| file.file_name.clone()),
            minecraft_versions: self.game_versions.map(|list| list.0).unwrap_or_default(),
            loaders: known_loaders(self.loaders.iter().flat_map(|list| &list.0)),
            release_type: match self.version_type.as_deref() {
                Some("beta") => ReleaseType::Beta,
                Some("alpha") => ReleaseType::Alpha,
                _ => ReleaseType::Release,
            },
            published,
            download_count: self.downloads.unwrap_or_default(),
            size: file.size,
            distributable: !file.is_barred(),
            file_name: file.file_name,
        })
    }
}

pub(in super::super) async fn files(id: &str, query: FileQuery) -> Result<FilePage> {
    let loader = query.loader.and_then(|loader| loader.modrinth_slug());
    list(id, query.minecraft, loader, query.offset).await
}

/// The versions of a project that are data packs. A mod can have some too.
pub(in super::super) async fn data_pack_files(
    id: &str,
    minecraft: Option<String>,
) -> Result<FilePage> {
    list(id, minecraft, Some("datapack"), 0).await
}

async fn list(
    id: &str,
    minecraft: Option<String>,
    loader: Option<&str>,
    offset: u32,
) -> Result<FilePage> {
    let id = check_provider_id(id, false)?;
    let mut params = vec![
        ("include_changelog", "false".to_string()),
        ("limit", FILES_PER_PAGE.to_string()),
        ("offset", offset.to_string()),
    ];
    if let Some(version) = minecraft {
        params.push(("game_versions", serde_json::to_string(&[version])?));
    }
    if let Some(loader) = loader {
        params.push(("loaders", serde_json::to_string(&[loader])?));
    }
    let versions: List<ListedVersion> = API
        .get(&format!("/v2/project/{id}/version"), &params)
        .await?;
    let listed = versions.0.len();
    let mut files: Vec<ProjectFile> = versions
        .into_iter()
        .filter_map(ListedVersion::into_file)
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.published));
    Ok(FilePage::new(files, offset, listed))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{models::ModLoader, test_support::ProviderServer};

    #[tokio::test]
    async fn files_are_listed_with_what_they_are_for() {
        let server = ProviderServer::start().await;
        let file = json!({
            "hashes": { "sha1": "1", "sha512": "2" },
            "url": "https://cdn.modrinth.com/data/a.jar",
            "filename": "a.jar", "primary": true, "size": 7
        });
        let version = |id: &str, date: &str, files| {
            json!({
                "id": id, "project_id": "AANobbMI", "name": "Sodium 0.6", "version_type": "beta",
                "date_published": date, "downloads": 3, "game_versions": ["1.21", "1.21.1"],
                "loaders": ["fabric", "iris", "quilt"], "files": files
            })
        };
        let asked = server.mock(|when, then| {
            when.path("/v2/project/sodium/version")
                .query_param("game_versions", r#"["1.21.1"]"#)
                .query_param("loaders", r#"["fabric"]"#)
                .query_param("offset", "0");
            then.status(200).json_body(json!([
                version("old", "2026-01-01T00:00:00Z", json!([file])),
                version("new", "2026-02-01T00:00:00Z", json!([file])),
                version("empty", "2026-03-01T00:00:00Z", json!([])),
            ]));
        });
        let query = FileQuery {
            minecraft: Some("1.21.1".into()),
            loader: Some(ModLoader::Fabric),
            offset: 0,
        };
        let page = files("sodium", query).await.unwrap();
        asked.assert();
        assert_eq!(page.next, None);
        let ids: Vec<_> = page.files.iter().map(|file| file.id.as_str()).collect();
        assert_eq!(ids, ["new", "old"]);
        let new = &page.files[0];
        assert_eq!(new.minecraft_versions, ["1.21", "1.21.1"]);
        assert_eq!(new.loaders, [ModLoader::Fabric, ModLoader::Quilt]);
        assert_eq!(new.release_type, ReleaseType::Beta);
        assert!(new.distributable);
    }
}
