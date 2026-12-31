//! A project's versions, each of which is one file to install.

use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{
    super::{
        DependencyKind, FileDependency, FilePage, FileQuery, ProjectFile, Release, ReleaseType,
        changelog::Markup,
        files::{FILES_PER_PAGE, known_loaders},
    },
    API, check_provider_id, project,
};
use crate::{
    Result,
    error::{ErrorCode, is_not_found},
    http::List,
    models::UniversalModFile,
};

#[derive(Deserialize)]
pub(super) struct Version {
    id: String,
    pub project_id: String,
    pub date_published: DateTime<Utc>,
    pub files: List<File>,
    name: Option<String>,
    version_number: Option<String>,
    version_type: Option<String>,
    downloads: Option<i64>,
    game_versions: Option<List<String>>,
    loaders: Option<List<String>>,
    dependencies: Option<List<Dependency>>,
}

#[derive(Deserialize)]
struct Dependency {
    project_id: Option<String>,
    version_id: Option<String>,
    dependency_type: String,
}

#[derive(Deserialize, Clone)]
pub(super) struct Hashes {
    sha512: String,
    pub sha1: String,
}

#[derive(Deserialize, Clone)]
pub(super) struct File {
    pub hashes: Hashes,
    pub url: String,
    filename: String,
    primary: bool,
    size: u64,
}

impl From<File> for UniversalModFile {
    fn from(value: File) -> Self {
        Self {
            id: None,
            file_name: value.filename,
            download_url: value.url,
            sha1: value.hashes.sha1,
            sha512: Some(value.hashes.sha512).filter(|hash| !hash.is_empty()),
            size: value.size,
        }
    }
}

impl Dependency {
    /// One that comes inside the file needs nothing done. One without a
    /// project is a file from somewhere else, which nobody can look up.
    fn into_named(self) -> Option<FileDependency> {
        let kind = match self.dependency_type.as_str() {
            "required" => DependencyKind::Required,
            "optional" => DependencyKind::Optional,
            "incompatible" => DependencyKind::Incompatible,
            _ => return None,
        };
        Some(FileDependency {
            project_id: self.project_id?,
            file_id: self.version_id,
            kind,
        })
    }
}

impl Version {
    /// What installing the version gets, unless it has no file.
    fn into_release(self) -> Option<Release> {
        let files = self.files.0;
        let primary = files.iter().find(|file| file.primary);
        let file = UniversalModFile::from(primary.or(files.first())?.clone());
        let name = self.name.unwrap_or_else(|| file.file_name.clone());
        Some(Release {
            listed: ProjectFile {
                id: self.id,
                version: self.version_number.unwrap_or_else(|| name.clone()),
                name,
                file_name: file.file_name.clone(),
                minecraft_versions: self.game_versions.map(|list| list.0).unwrap_or_default(),
                loaders: known_loaders(self.loaders.iter().flat_map(|list| &list.0)),
                release_type: match self.version_type.as_deref() {
                    Some("beta") => ReleaseType::Beta,
                    Some("alpha") => ReleaseType::Alpha,
                    _ => ReleaseType::Release,
                },
                published: self.date_published,
                download_count: self.downloads.unwrap_or_default(),
                size: file.size,
                distributable: !file.is_barred(),
            },
            file,
            dependencies: self
                .dependencies
                .into_iter()
                .flatten()
                .filter_map(Dependency::into_named)
                .collect(),
        })
    }

    /// What its author numbers it.
    pub fn number(&self) -> Option<&str> {
        self.version_number.as_deref().or(self.name.as_deref())
    }

    pub fn file_with(&self, sha1: &str) -> Option<&File> {
        self.files.0.iter().find(|file| file.hashes.sha1 == sha1)
    }

    /// Whether it is one of the project with this id or slug.
    async fn is_of(&self, id: &str) -> Result<bool> {
        Ok(self.project_id == id || self.project_id == project(id).await?.id)
    }
}

pub(in super::super) async fn releases(id: &str, query: FileQuery) -> Result<FilePage<Release>> {
    let loader = query.loader.and_then(|loader| loader.modrinth_slug());
    list(id, query.minecraft, loader, query.offset).await
}

/// The versions of a project that are data packs. A mod can have some too.
pub(in super::super) async fn data_packs(id: &str, query: FileQuery) -> Result<FilePage<Release>> {
    list(id, query.minecraft, Some("datapack"), query.offset).await
}

async fn list(
    id: &str,
    minecraft: Option<String>,
    loader: Option<&str>,
    offset: u32,
) -> Result<FilePage<Release>> {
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
    let versions: List<Version> = API
        .get(&format!("/v2/project/{id}/version"), &params)
        .await?;
    let listed = versions.0.len();
    let mut files: Vec<Release> = versions
        .into_iter()
        .filter_map(Version::into_release)
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.listed.published));
    Ok(FilePage::new(files, offset, listed))
}

pub(in super::super) async fn release(id: &str, version_id: &str) -> Result<Release> {
    let version_id = check_provider_id(version_id, false)?;
    let version: Version = API.get(&format!("/v2/version/{version_id}"), &[]).await?;
    if !version.is_of(id).await? {
        return Err(
            anyhow::anyhow!("Modrinth's version {version_id} isn't one of {id}")
                .context(ErrorCode::NotFound),
        );
    }
    Ok(version.into_release().ok_or(ErrorCode::NoVersion)?)
}

/// What the author wrote about the version, which its lists leave out.
pub(in super::super) async fn changelog(version_id: &str) -> Result<Markup> {
    #[derive(Deserialize)]
    struct Written {
        changelog: Option<String>,
    }

    let version_id = check_provider_id(version_id, false)?;
    let version: Written = API.get(&format!("/v2/version/{version_id}"), &[]).await?;
    Ok(Markup::Markdown(version.changelog.unwrap_or_default()))
}

/// When the version of `id` with a file of this hash was published.
pub(in super::super) async fn published_with_hash(
    id: &str,
    sha512: &str,
) -> Result<Option<DateTime<Utc>>> {
    let path = format!("/v2/version_file/{}", urlencoding::encode(sha512));
    let query = [("algorithm", "sha512".to_string())];
    let version: Version = match API.get(&path, &query).await {
        Ok(version) => version,
        Err(error) if is_not_found(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(version.is_of(id).await?.then_some(version.date_published))
}

/// The version in `…/data/<project>/versions/<version>/<file>`.
pub(in super::super) fn file_id_in(url: &url::Url) -> Option<String> {
    let mut parts = url.path_segments()?.skip_while(|part| *part != "versions");
    parts.next()?;
    let id = parts.next()?;
    parts.next()?;
    check_provider_id(id, false).ok().map(ToString::to_string)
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
                "loaders": ["fabric", "iris", "quilt"], "files": files,
                "dependencies": [
                    { "project_id": "P7dR8mSH", "version_id": "exact", "dependency_type": "required" },
                    { "project_id": "modmenu", "version_id": null, "dependency_type": "optional" },
                    { "project_id": "optifabric", "dependency_type": "incompatible" },
                    { "project_id": "inside", "dependency_type": "embedded" },
                    { "file_name": "elsewhere.jar", "dependency_type": "required" },
                ]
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
        let page = releases("sodium", query).await.unwrap();
        asked.assert();
        assert_eq!(page.next, None);
        let ids: Vec<_> = page
            .files
            .iter()
            .map(|file| file.listed.id.as_str())
            .collect();
        assert_eq!(ids, ["new", "old"]);
        let new = &page.files[0].listed;
        assert_eq!(new.minecraft_versions, ["1.21", "1.21.1"]);
        assert_eq!(new.loaders, [ModLoader::Fabric, ModLoader::Quilt]);
        assert_eq!(new.release_type, ReleaseType::Beta);
        assert!(new.distributable);
        let named: Vec<_> = page.files[0]
            .dependencies
            .iter()
            .map(|it| (it.project_id.as_str(), it.file_id.as_deref(), it.kind))
            .collect();
        assert_eq!(
            named,
            [
                ("P7dR8mSH", Some("exact"), DependencyKind::Required),
                ("modmenu", None, DependencyKind::Optional),
                ("optifabric", None, DependencyKind::Incompatible),
            ]
        );
    }

    #[test]
    fn the_address_of_a_file_names_its_version() {
        let id = |url: &str| file_id_in(&url.parse().unwrap());
        assert_eq!(
            id("https://cdn.modrinth.com/data/AANobbMI/versions/b4hTi3mo/sodium.jar").as_deref(),
            Some("b4hTi3mo")
        );
        assert_eq!(id("https://cdn.modrinth.com/data/a.jar"), None);
        assert_eq!(
            id("https://cdn.modrinth.com/data/x/versions/a%2Fb/a.jar"),
            None
        );
    }
}
