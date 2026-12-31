use std::collections::HashSet;

use chrono::prelude::*;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;

use crate::{
    Result,
    error::{ErrorCode, is_not_found},
    http::{Api, List},
    models::{ModLoader, ModSource, ModType, UniversalModFile},
};

use super::{
    FilePage, FileQuery, Project, ProjectFile, ReleaseType, SearchCategory, SearchQuery, SortBy,
    check_provider_id,
    files::{FILES_PER_PAGE, known_loaders},
};

mod named;

pub(super) use named::named_files;

pub(super) const API: Api = Api {
    base: "https://api.curseforge.com",
    test_base: "QUADRANT_TEST_CURSEFORGE_API_BASE",
    #[cfg(feature = "curseforge")]
    key: Some(env!("ETERNAL_API_TOKEN")),
    #[cfg(not(feature = "curseforge"))]
    key: None,
};

pub(super) const MINECRAFT_ID: u32 = 432;

/// Every CurseForge answer is wrapped in one of these.
#[derive(Deserialize)]
pub(super) struct Answer<T> {
    pub data: T,
}

/// A project, the same in a search and by its id.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    id: u64,
    name: String,
    slug: String,
    summary: Option<String>,
    class_id: Option<i64>,
    download_count: Option<i64>,
    date_modified: Option<String>,
    /// Whether the author lets third-party apps download this project. When
    /// they do not, every file's `downloadUrl` is null.
    allow_mod_distribution: Option<bool>,
    links: Option<Links>,
    logo: Option<Image>,
    screenshots: Option<List<Image>>,
    authors: Option<List<Author>>,
    latest_files: Option<List<LatestFile>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Links {
    website_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Image {
    url: Option<String>,
    thumbnail_url: Option<String>,
}

#[derive(Deserialize)]
struct Author {
    name: String,
}

#[derive(Deserialize)]
struct LatestFile {
    dependencies: Option<List<Dependency>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dependency {
    mod_id: u64,
    relation_type: u8,
}

impl Dependency {
    const REQUIRED: u8 = 3;
}

impl From<Record> for Project {
    fn from(record: Record) -> Self {
        let mod_type = ModType::from_curseforge_class(record.class_id.unwrap_or_default());
        let date_modified = record.date_modified.unwrap_or_default();
        let page = record.links.and_then(|links| links.website_url);
        Self {
            id: record.id.to_string(),
            name: record.name,
            description: record.summary.unwrap_or_default(),
            download_count: record.download_count.unwrap_or_default(),
            version: date_modified.clone(),
            date_modified,
            mod_type,
            source: ModSource::CurseForge,
            url: page.unwrap_or_else(|| mod_url(&record.slug, mod_type)),
            slug: record.slug,
            thumbnail_urls: record
                .screenshots
                .into_iter()
                .flatten()
                .filter_map(|screenshot| screenshot.thumbnail_url)
                .collect(),
            license: "Unknown".to_string(),
            mod_icon_url: record.logo.and_then(|logo| logo.url).unwrap_or_default(),
            authors: author_names(record.authors),
            distributable: record.allow_mod_distribution.unwrap_or(true),
        }
    }
}

#[derive(Clone, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(super) struct ModFile {
    pub id: u64,
    pub mod_id: u64,
    pub is_available: bool,
    file_name: String,
    hashes: Vec<Hash>,
    file_date: DateTime<Utc>,
    file_length: u64,
    download_url: Option<String>,
}

impl ModFile {
    /// CurseForge returns a null `downloadUrl` when the author opted out of
    /// third-party distribution.
    pub fn url(&self) -> Option<&str> {
        self.download_url
            .as_deref()
            .filter(|url| !url.trim().is_empty())
    }

    pub fn sha1(&self) -> Option<&str> {
        let sha1 = self.hashes.iter().find(|hash| hash.algo == 1)?;
        Some(&sha1.value)
    }
}

impl From<ModFile> for UniversalModFile {
    fn from(file: ModFile) -> Self {
        Self {
            id: Some(file.id.to_string()),
            download_url: file.url().unwrap_or_default().to_string(),
            sha1: file.sha1().unwrap_or_default().to_string(),
            sha512: None,
            size: file.file_length,
            file_name: file.file_name,
        }
    }
}

#[derive(Clone, Deserialize, Debug)]
struct Hash {
    value: String,
    algo: u8,
}

/// The page of the project called `slug`.
pub(super) fn mod_url(slug: &str, mod_type: ModType) -> String {
    let section = match mod_type {
        ModType::Mod => "mc-mods",
        ModType::ResourcePack => "texture-packs",
        ModType::ShaderPack => "shaders",
        ModType::Modpack => "modpacks",
        ModType::DataPack => "data-packs",
        ModType::Unknown => "",
    };
    format!("https://curseforge.com/minecraft/{section}/{slug}")
}

async fn lookup(id: &str) -> Result<Record> {
    let id = check_provider_id(id, true)?;
    let answer: Answer<Record> = API.get(&format!("/v1/mods/{id}"), &[]).await?;
    Ok(answer.data)
}

pub(super) async fn project(id: &str) -> Result<Project> {
    Ok(lookup(id).await?.into())
}

pub(super) async fn project_by_slug(slug: &str, mod_type: ModType) -> Result<Option<Project>> {
    let query = [
        ("gameId", MINECRAFT_ID.to_string()),
        ("classId", mod_type.curseforge_id().to_string()),
        ("slug", slug.to_string()),
    ];
    let found: Answer<List<Record>> = API.get("/v1/mods/search", &query).await?;
    Ok(found.data.into_iter().next().map(Project::from))
}

pub(super) async fn owners(id: &str) -> Result<Vec<String>> {
    Ok(author_names(lookup(id).await?.authors))
}

fn author_names(authors: Option<List<Author>>) -> Vec<String> {
    let authors = authors.into_iter().flatten();
    authors.map(|author| author.name).collect()
}

pub(super) async fn dependencies(id: &str) -> Result<Vec<Project>> {
    // Every file names its own dependencies, so most come up once per file.
    let mut seen = HashSet::new();
    let ids: Vec<u64> = lookup(id)
        .await?
        .latest_files
        .into_iter()
        .flatten()
        .flat_map(|file| file.dependencies.into_iter().flatten())
        .filter(|dependency| dependency.relation_type == Dependency::REQUIRED)
        .map(|dependency| dependency.mod_id)
        .filter(|id| seen.insert(*id))
        .collect();

    let mut records: Vec<Record> = projects(&ids).await?;
    // CurseForge answers in an order of its own.
    records.sort_by_key(|record| ids.iter().position(|id| *id == record.id));
    Ok(records.into_iter().map(Project::from).collect())
}

pub(super) async fn search(query: SearchQuery) -> Result<Vec<Project>> {
    let mod_type = query.mod_type;
    let (sort_field, sort_order) = match query.sort {
        SortBy::Downloads => ("6", "desc"), // TotalDownloads
        SortBy::Updated => ("3", "desc"),   // LastUpdated
        SortBy::Name => ("4", "asc"),       // Name
        SortBy::Relevance => ("2", "desc"), // Popularity
    };

    let mut params = vec![
        ("gameId", MINECRAFT_ID.to_string()),
        ("searchFilter", query.text),
        ("sortField", sort_field.to_string()),
        ("sortOrder", sort_order.to_string()),
        ("classId", mod_type.curseforge_id().to_string()),
        // Zero-based pagination offset. CurseForge caps `index + pageSize` at
        // 10000, and `pageSize` itself at 50.
        ("index", query.offset.to_string()),
        ("pageSize", "50".to_string()),
    ];
    if let Some(version) = query.minecraft_version {
        if matches!(mod_type, ModType::Mod | ModType::Modpack) {
            params.push(("gameVersion", version));
            let loader = query.mod_loader.filter(|it| *it != ModLoader::Unknown);
            if let Some(loader) = loader {
                let Some(id) = loader.curseforge_id() else {
                    return Ok(Vec::new());
                };
                params.push(("modLoaderType", id.to_string()));
            }
        } else {
            // Resource packs, shaders and data packs are indexed on CurseForge
            // by the major.minor version only.
            let version: Vec<&str> = version.split('.').take(2).collect();
            params.push(("gameVersion", version.join(".")));
        }
    }
    if !query.categories.is_empty() {
        params.push(("categoryIds", format!("[{}]", query.categories.join(","))));
    }

    let found: Answer<List<Record>> = API.get("/v1/mods/search", &params).await?;
    Ok(found.data.into_iter().map(Project::from).collect())
}

/// Fetches the CurseForge category list for a content type and maps it into
/// selectable search facets. CurseForge exposes numeric category ids (passed
/// back verbatim as `categoryIds`); the class rows and non-leaf groupings are
/// skipped so only user-facing categories remain.
pub(super) async fn categories(mod_type: ModType) -> Result<Vec<SearchCategory>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Category {
        id: u32,
        name: String,
        is_class: Option<bool>,
    }

    let query = [
        ("gameId", MINECRAFT_ID.to_string()),
        ("classId", mod_type.curseforge_id().to_string()),
    ];
    let categories: Answer<List<Category>> = API.get("/v1/categories", &query).await?;
    Ok(categories
        .data
        .into_iter()
        .filter(|category| {
            category.is_class != Some(true) && category.id != 0 && !category.name.is_empty()
        })
        .map(|category| SearchCategory {
            id: category.id.to_string(),
            name: category.name,
            header: "categories".to_string(),
            source: ModSource::CurseForge,
        })
        .collect())
}

pub(super) async fn latest_file(
    id: &str,
    minecraft_version: String,
    mod_loader: ModLoader,
    mod_type: ModType,
) -> Result<Option<UniversalModFile>> {
    let mut query = vec![("gameVersion", minecraft_version)];
    if mod_type == ModType::Mod && mod_loader != ModLoader::Unknown {
        let Some(curseforge_id) = mod_loader.curseforge_id() else {
            return Ok(None);
        };
        query.push(("modLoaderType", curseforge_id.to_string()));
    }
    let path = format!("/v1/mods/{}/files", check_provider_id(id, true)?);
    let files: Answer<List<ModFile>> = API.get(&path, &query).await?;
    let mut files = files.data.0;
    files.sort_by_key(|file| std::cmp::Reverse(file.file_date));
    // An author can bar third-party downloads per file, so take the
    // newest file that has a URL. With none, keep the newest so the
    // caller reports why it cannot be installed.
    let newest = files
        .iter()
        .find(|file| file.url().is_some())
        .or(files.first());
    Ok(Some(newest.ok_or(ErrorCode::NoVersion)?.clone().into()))
}

pub(super) async fn file(id: &str, file_id: &str) -> Result<UniversalModFile> {
    let (id, file_id) = (
        check_provider_id(id, true)?,
        check_provider_id(file_id, true)?,
    );
    let file: Answer<ModFile> = API
        .get(&format!("/v1/mods/{id}/files/{file_id}"), &[])
        .await?;
    Ok(file.data.into())
}

/// A file as the list of them has it, with what someone picks one by.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedFile {
    #[serde(flatten)]
    file: ModFile,
    display_name: Option<String>,
    release_type: Option<u8>,
    download_count: Option<i64>,
    /// Minecraft versions, loaders, sides and Java versions, all in one list.
    game_versions: Option<List<String>>,
}

impl From<ListedFile> for ProjectFile {
    fn from(listed: ListedFile) -> Self {
        let tags = listed.game_versions.map(|tags| tags.0).unwrap_or_default();
        let file = listed.file;
        Self {
            id: file.id.to_string(),
            name: listed
                .display_name
                .unwrap_or_else(|| file.file_name.clone()),
            distributable: file.url().is_some(),
            loaders: known_loaders(&tags),
            minecraft_versions: tags
                .into_iter()
                .filter(|tag| tag.starts_with(|first: char| first.is_ascii_digit()))
                .collect(),
            release_type: match listed.release_type {
                Some(2) => ReleaseType::Beta,
                Some(3) => ReleaseType::Alpha,
                _ => ReleaseType::Release,
            },
            published: file.file_date,
            download_count: listed.download_count.unwrap_or_default(),
            size: file.file_length,
            file_name: file.file_name,
        }
    }
}

pub(super) async fn files(id: &str, query: FileQuery) -> Result<FilePage> {
    let mut params = vec![
        ("index", query.offset.to_string()),
        ("pageSize", FILES_PER_PAGE.to_string()),
    ];
    if let Some(version) = query.minecraft {
        params.push(("gameVersion", version));
    }
    if let Some(loader) = query.loader.filter(|it| *it != ModLoader::Unknown) {
        let Some(loader) = loader.curseforge_id() else {
            return Ok(FilePage::new(Vec::new(), query.offset, 0));
        };
        params.push(("modLoaderType", loader.to_string()));
    }
    let path = format!("/v1/mods/{}/files", check_provider_id(id, true)?);
    let found: Answer<List<ListedFile>> = API.get(&path, &params).await?;
    let listed = found.data.0.len();
    let mut files: Vec<ProjectFile> = found
        .data
        .into_iter()
        .filter(|listed| listed.file.is_available)
        .map(ProjectFile::from)
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.published));
    Ok(FilePage::new(files, query.offset, listed))
}

/// Those of the projects that CurseForge knows, in one request.
pub(super) async fn projects<T: DeserializeOwned>(ids: &[u64]) -> Result<Vec<T>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let answer: Result<Answer<List<T>>> = API.post("/v1/mods", &json!({ "modIds": ids })).await;
    match answer {
        Ok(found) => Ok(found.data.0),
        // The answer when it knows none of them.
        Err(error) if is_not_found(&error) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

#[cfg(all(test, feature = "curseforge"))]
mod tests {
    use super::*;

    use crate::models::InstalledMod;
    use crate::test_support::ProviderServer;
    use httpmock::prelude::*;

    fn search_for(text: &str) -> SearchQuery {
        SearchQuery {
            text: text.to_string(),
            mod_type: ModType::Mod,
            minecraft_version: None,
            mod_loader: None,
            categories: Vec::new(),
            open_source: false,
            sort: SortBy::Relevance,
            offset: 0,
        }
    }

    fn shown<T: std::fmt::Debug>(result: Result<T>) -> String {
        crate::error::user_facing(result.unwrap_err()).to_string()
    }

    /// What each request about project 42 and a search are shown as.
    async fn every_failure() -> Vec<String> {
        let latest = latest_file("42", "1.20.1".to_string(), ModLoader::Forge, ModType::Mod);
        vec![
            shown(project("42").await),
            shown(owners("42").await),
            shown(dependencies("42").await),
            shown(search(search_for("jei")).await),
            shown(categories(ModType::Mod).await),
            shown(latest.await),
            shown(file("42", "1").await),
        ]
    }

    // CurseForge answers a missing project and a refused key with no body at
    // all, and a bad request with a JSON problem report.
    #[tokio::test]
    async fn a_request_curseforge_refuses_is_an_error_and_not_an_answer() {
        for (status, body, expected) in [
            (404, "", "errorNotFound"),
            (403, "", "errorServer"),
            (503, r#"{"title":"Down for maintenance"}"#, "errorServer"),
        ] {
            let server = ProviderServer::start().await;
            server.mock(|_, then| {
                then.status(status)
                    .header("content-type", "application/problem+json")
                    .body(body);
            });
            for shown in every_failure().await {
                assert_eq!(shown, expected, "{status}");
            }
        }
    }

    #[tokio::test]
    async fn a_project_curseforge_left_things_out_of_doesnt_cost_the_page() {
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/v1/mods/search");
            then.status(200).json_body(json!({ "data": [
                { "id": "five" },
                {
                    "id": 6,
                    "name": "Bare",
                    "slug": "bare",
                    "classId": 6,
                    "summary": null,
                    "logo": null,
                    "links": { "websiteUrl": null },
                    "allowModDistribution": null,
                    "screenshots": [{ "thumbnailUrl": null }, "odd"],
                },
                {
                    "id": 7,
                    "name": "Barred",
                    "slug": "barred",
                    "classId": 6,
                    "links": { "websiteUrl": "https://example.invalid/barred" },
                    "allowModDistribution": false,
                },
            ]}));
        });

        let mods = search(search_for("odd")).await.unwrap();
        let ids: Vec<_> = mods.iter().map(|found| found.id.as_str()).collect();
        assert_eq!(ids, ["6", "7"]);
        assert_eq!(mods[0].url, "https://curseforge.com/minecraft/mc-mods/bare");
        assert!(mods[0].thumbnail_urls.is_empty());
        assert!(mods[0].distributable);
        assert_eq!(mods[1].url, "https://example.invalid/barred");
        // Its author doesn't let other apps download it.
        assert!(!mods[1].distributable);
    }

    #[tokio::test]
    async fn get_mod_curseforge_uses_shared_http_cache() {
        let server = ProviderServer::start().await;

        let project = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/mods/42")
                .header("x-api-key", API.key.unwrap());
            then.status(200)
                .header("cache-control", "public, max-age=300")
                .json_body(json!({
                    "data": {
                        "id": 42,
                        "classId": 6,
                        "name": "Demo CurseForge Mod",
                        "summary": "cached",
                        "downloadCount": 5,
                        "dateModified": "2024-01-01T00:00:00Z",
                        "slug": "demo-curseforge-mod",
                        "screenshots": [{
                            "thumbnailUrl": "https://example.invalid/screenshot.png"
                        }],
                        "links": {
                            "websiteUrl": "https://example.invalid/mod"
                        },
                        "logo": {
                            "url": "https://example.invalid/logo.png"
                        }
                    }
                }));
        });

        super::project("42").await.unwrap();
        super::project("42").await.unwrap();

        project.assert_calls(1);
    }

    #[tokio::test]
    async fn dependencies_are_asked_for_once_and_together() {
        let server = ProviderServer::start().await;
        let file = |required: &[u32]| {
            let mut dependencies: Vec<_> = required
                .iter()
                .map(|id| json!({ "modId": id, "relationType": 3 }))
                .collect();
            dependencies.push(json!({ "modId": 5, "relationType": 2 }));
            json!({ "dependencies": dependencies })
        };
        server.mock(|when, then| {
            when.method(GET).path("/v1/mods/42");
            then.status(200).json_body(json!({ "data": {
                "id": 42,
                "name": "Root",
                "slug": "root",
                "latestFiles": [file(&[8, 7]), file(&[7, 8]), file(&[7, 9])],
            }}));
        });
        let library = |id: u32| {
            json!({
                "id": id,
                "name": format!("Library {id}"),
                "slug": format!("library-{id}"),
                "allowModDistribution": id != 8,
            })
        };
        // It leaves out a project it no longer has.
        let batch = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/mods")
                .json_body(json!({ "modIds": [8, 7, 9] }));
            then.status(200)
                .json_body(json!({ "data": [library(7), library(8)] }));
        });

        let dependencies = super::dependencies("42").await.unwrap();
        batch.assert_calls(1);
        let shown: Vec<_> = dependencies
            .iter()
            .map(|each| (each.id.as_str(), each.distributable))
            .collect();
        assert_eq!(shown, [("8", false), ("7", true)]);
    }

    #[tokio::test]
    async fn search_mods_curseforge_serializes_query_and_pagination_params() {
        let server = ProviderServer::start().await;

        let search = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/mods/search")
                .header("x-api-key", API.key.unwrap())
                .query_param("gameId", "432")
                .query_param("searchFilter", "jei")
                .query_param("sortField", "3")
                .query_param("sortOrder", "desc")
                .query_param("classId", "6")
                .query_param("index", "50")
                .query_param("pageSize", "50")
                .query_param("gameVersion", "1.20.1")
                .query_param("modLoaderType", "1")
                .query_param("categoryIds", "[423,5191]");
            then.status(200).json_body(json!({
                "data": [{
                    "id": 238222,
                    "name": "Just Enough Items",
                    "summary": "item viewer",
                    "downloadCount": 999,
                    "dateModified": "2024-01-01T00:00:00Z",
                    "classId": 6,
                    "slug": "jei",
                    "screenshots": [{
                        "thumbnailUrl": "https://example.invalid/screenshot.png"
                    }],
                    "logo": {
                        "url": "https://example.invalid/logo.png"
                    }
                }]
            }));
        });

        let mods = super::search(SearchQuery {
            minecraft_version: Some("1.20.1".to_string()),
            mod_loader: Some(ModLoader::Forge),
            categories: vec!["423".to_string(), "5191".to_string()],
            sort: SortBy::Updated,
            offset: 50,
            ..search_for("jei")
        })
        .await
        .unwrap();
        search.assert();

        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].id, "238222");
        assert_eq!(mods[0].name, "Just Enough Items");
        assert_eq!(mods[0].slug, "jei");
        assert_eq!(mods[0].source, ModSource::CurseForge);
        assert_eq!(mods[0].mod_type, ModType::Mod);
    }

    #[tokio::test]
    async fn search_mods_curseforge_errors_on_http_error_status() {
        let server = ProviderServer::start().await;

        let _mock = server.mock(|when, then| {
            when.method(GET).path("/v1/mods/search");
            then.status(500)
                .header("content-type", "text/plain")
                .body("search backend exploded");
        });

        search(search_for("broken")).await.unwrap_err();
    }

    #[tokio::test]
    async fn get_latest_mod_version_curseforge_sorts_files_by_date() {
        let server = ProviderServer::start().await;

        let files = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/mods/77/files")
                .header("x-api-key", API.key.unwrap())
                .query_param("gameVersion", "1.20.1")
                .query_param("modLoaderType", "1");
            then.status(200).json_body(json!({
                "data": [
                    {
                        "id": 1,
                        "gameId": 432,
                        "modId": 77,
                        "isAvailable": true,
                        "fileName": "old.jar",
                        "hashes": [{ "value": "old", "algo": 1 }],
                        "fileDate": "2024-01-01T00:00:00+00:00",
                        "fileLength": 1,
                        "downloadUrl": "https://example.invalid/old.jar"
                    },
                    {
                        "id": 2,
                        "gameId": 432,
                        "modId": 77,
                        "isAvailable": true,
                        "fileName": "new.jar",
                        "hashes": [{ "value": "new", "algo": 1 }],
                        "fileDate": "2024-06-01T00:00:00+00:00",
                        "fileLength": 2,
                        "downloadUrl": "https://example.invalid/new.jar"
                    }
                ]
            }));
        });

        let file = latest_file("77", "1.20.1".to_string(), ModLoader::Forge, ModType::Mod)
            .await
            .unwrap()
            .unwrap();

        files.assert();
        assert_eq!(file.id.as_deref(), Some("2"));
        assert_eq!(file.file_name, "new.jar");
    }

    #[tokio::test]
    async fn get_latest_mod_version_curseforge_prefers_a_downloadable_file() {
        let server = ProviderServer::start().await;

        let file = |id: u64, date: &str, download_url: serde_json::Value| {
            json!({
                "id": id,
                "gameId": 432,
                "modId": 78,
                "isAvailable": true,
                "fileName": format!("{id}.jar"),
                "hashes": [],
                "fileDate": date,
                "fileLength": 1,
                "downloadUrl": download_url
            })
        };
        server.mock(|when, then| {
            when.method(GET).path("/v1/mods/78/files");
            then.status(200).json_body(json!({
                "data": [
                    file(1, "2024-01-01T00:00:00+00:00", json!("https://example.invalid/1.jar")),
                    file(2, "2024-06-01T00:00:00+00:00", serde_json::Value::Null)
                ]
            }));
        });
        server.mock(|when, then| {
            when.method(GET).path("/v1/mods/79/files");
            then.status(200).json_body(json!({
                "data": [file(3, "2024-06-01T00:00:00+00:00", serde_json::Value::Null)]
            }));
        });

        let latest = |id| latest_file(id, "1.20.1".to_string(), ModLoader::Forge, ModType::Mod);
        let file = latest("78").await.unwrap().unwrap();
        assert_eq!(file.id.as_deref(), Some("1"));
        assert!(!file.is_barred());
        // Nothing downloadable: keep the file so the caller can say why.
        let file = latest("79").await.unwrap().unwrap();
        assert_eq!(file.id.as_deref(), Some("3"));
        assert!(file.is_barred());
    }

    #[tokio::test]
    async fn an_update_other_apps_may_not_download_is_not_offered() {
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.method(GET).path("/v1/mods/79/files");
            then.status(200).json_body(json!({ "data": [{
                "id": 3,
                "modId": 79,
                "isAvailable": true,
                "fileName": "3.jar",
                "hashes": [],
                "fileDate": "2024-06-01T00:00:00Z",
                "fileLength": 1,
                "downloadUrl": null
            }]}));
        });
        let installed = InstalledMod::minimal(
            "79".to_string(),
            ModSource::CurseForge,
            "https://edge.forgecdn.net/files/1/2/2.jar".to_string(),
        );

        let found =
            crate::providers::check_update(&installed, "1.20.1".to_string(), ModLoader::Forge)
                .await;

        assert!(matches!(found, Ok(crate::providers::UpdateCheck::Barred)));
    }

    #[tokio::test]
    async fn a_file_is_found_by_its_id() {
        let server = ProviderServer::start().await;

        let file_lookup = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/mods/77/files/999")
                .header("x-api-key", API.key.unwrap());
            then.status(200).json_body(json!({
                "data": {
                    "id": 999,
                    "gameId": 432,
                    "modId": 77,
                    "isAvailable": true,
                    "fileName": "pinned.jar",
                    "hashes": [{ "value": "pinned", "algo": 1 }],
                    "fileDate": "2024-03-01T00:00:00+00:00",
                    "fileLength": 3,
                    "downloadUrl": "https://example.invalid/pinned.jar"
                }
            }));
        });

        let file = file("77", "999").await.unwrap();

        file_lookup.assert();
        assert_eq!(file.id.as_deref(), Some("999"));
        assert_eq!(file.file_name, "pinned.jar");
    }

    #[tokio::test]
    async fn get_categories_curseforge_skips_class_rows_and_invalid_entries() {
        let server = ProviderServer::start().await;

        let _mock = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/categories")
                .header("x-api-key", API.key.unwrap())
                .query_param("gameId", "432")
                .query_param("classId", "6");
            then.status(200).json_body(json!({
                "data": [
                    { "id": 6, "name": "Mods", "isClass": true },
                    { "id": 423, "name": "Map and Information" },
                    { "id": 0, "name": "Broken" },
                    { "id": 5, "name": "" }
                ]
            }));
        });

        let categories = categories(ModType::Mod).await.unwrap();

        assert_eq!(categories.len(), 1);
        assert_eq!(categories[0].id, "423");
        assert_eq!(categories[0].name, "Map and Information");
        assert_eq!(categories[0].header, "categories");
        assert_eq!(categories[0].source, ModSource::CurseForge);
    }

    #[tokio::test]
    async fn a_full_page_of_files_says_where_the_next_one_starts() {
        let server = ProviderServer::start().await;
        let file = |id: u32| {
            json!({
                "id": id, "modId": 42, "isAvailable": id != 3, "displayName": "JEI",
                "fileName": "jei.jar", "releaseType": 3, "hashes": [], "fileLength": 7,
                "fileDate": "2026-01-01T00:00:00Z", "downloadCount": 5, "downloadUrl": null,
                "gameVersions": ["Client", "NeoForge", "1.21.1", "Java 21"],
            })
        };
        let answer = |count: u32| json!({ "data": (0..count).map(file).collect::<Vec<_>>() });
        for (offset, count) in [(0, 50), (50, 2)] {
            server.mock(|when, then| {
                when.path("/v1/mods/42/files")
                    .query_param("index", offset.to_string())
                    .query_param("modLoaderType", "6");
                then.status(200).json_body(answer(count));
            });
        }
        let list = |offset| {
            let query = FileQuery {
                loader: Some(ModLoader::NeoForge),
                offset,
                ..FileQuery::default()
            };
            files("42", query)
        };
        let first = list(0).await.unwrap();
        // One of them was withdrawn.
        assert_eq!((first.files.len(), first.next), (49, Some(50)));
        let file = &first.files[0];
        assert_eq!(file.minecraft_versions, ["1.21.1"]);
        assert_eq!(file.loaders, [ModLoader::NeoForge]);
        assert_eq!(file.release_type, ReleaseType::Alpha);
        assert!(!file.distributable, "its author bars other apps from it");
        assert_eq!(list(50).await.unwrap().next, None);

        let babric = FileQuery {
            loader: Some(ModLoader::Babric),
            ..FileQuery::default()
        };
        assert!(files("42", babric).await.unwrap().files.is_empty());
    }
}
