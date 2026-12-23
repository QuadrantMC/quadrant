use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use chrono::prelude::*;
use moka::future::Cache as MokaCache;
use once_cell::sync::Lazy;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;

use crate::{
    Result,
    error::{ErrorCode, is_not_found},
    models::{InstalledMod, ModLoader, ModSource},
    ports::{EventSink, SettingsStore},
};

use super::{
    GetModArgs, IdentifiedMod, Mod, ModType, SearchCategory, SearchModsArgs, UniversalModFile,
    UnknownJar, check_provider_id, get_file, get_mod_url,
};
use crate::mc_mod::http::{Api, List};

const API: Api = Api {
    base: "https://api.curseforge.com",
    test_base: "QUADRANT_TEST_CURSEFORGE_API_BASE",
    key: Some(env!("ETERNAL_API_TOKEN")),
};
const MINECRAFT_ID: u32 = 432;

/// The files [`public_files`] found for a set of fingerprints.
static CURSEFORGE_FINGERPRINT_CACHE: Lazy<MokaCache<String, Vec<ModFile>>> = Lazy::new(|| {
    MokaCache::builder()
        .max_capacity(128)
        .time_to_live(Duration::from_secs(600))
        .build()
});

/// Every CurseForge answer is wrapped in one of these.
#[derive(Deserialize)]
struct Answer<T> {
    data: T,
}

/// A project, the same in a search and by its id.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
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

impl From<Project> for Mod {
    fn from(project: Project) -> Self {
        let mod_type = ModType::from_curseforge_class(project.class_id.unwrap_or_default());
        let date_modified = project.date_modified.unwrap_or_default();
        let page = project.links.and_then(|links| links.website_url);
        Self {
            id: project.id.to_string(),
            name: project.name,
            description: project.summary.unwrap_or_default(),
            download_count: project.download_count.unwrap_or_default(),
            version: date_modified.clone(),
            date_modified,
            mod_type,
            source: ModSource::CurseForge,
            url: page.unwrap_or_else(|| {
                get_mod_url(project.slug.clone(), mod_type, ModSource::CurseForge)
            }),
            slug: project.slug,
            thumbnail_urls: project
                .screenshots
                .into_iter()
                .flatten()
                .filter_map(|screenshot| screenshot.thumbnail_url)
                .collect(),
            license: "Unknown".to_string(),
            mod_icon_url: project.logo.and_then(|logo| logo.url).unwrap_or_default(),
            downloadable: project.allow_mod_distribution.unwrap_or(true),
            show_previous_version: false,
            new_version: None,
            deleteable: false,
            autoinstallable: false,
            selectable: false,
            select_url: None,
            modpack: None,
        }
    }
}

#[derive(Clone, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ModFile {
    pub id: u64,
    pub mod_id: u64,
    pub is_available: bool,
    pub file_name: String,
    pub hashes: Vec<Hash>,
    pub file_date: DateTime<Utc>,
    pub file_length: u64,
    pub download_url: Option<String>,
}

impl TryFrom<ModFile> for UniversalModFile {
    type Error = anyhow::Error;

    /// CurseForge returns a null `downloadUrl` when the author opted out of
    /// third-party distribution, so such a file has nothing to install.
    fn try_from(value: ModFile) -> Result<Self> {
        let download_url = value
            .download_url
            .filter(|url| !url.trim().is_empty())
            .ok_or(ErrorCode::ThirdPartyDownloadDisabled)?;
        Ok(Self {
            id: Some(value.id.to_string()),
            file_name: value.file_name,
            download_url,
            sha1: value
                .hashes
                .iter()
                .find(|hash| hash.algo == 1)
                .map(|hash| hash.value.clone())
                .unwrap_or_default(),
            sha512: None,
            size: value.file_length,
        })
    }
}

#[derive(Clone, Deserialize, Debug)]
pub struct Hash {
    pub value: String,
    pub algo: u8,
}

fn fingerprint_cache_key(fingerprints: &[u32]) -> String {
    let mut fingerprints = fingerprints.to_vec();
    fingerprints.sort_unstable();
    let fingerprints = fingerprints
        .into_iter()
        .map(|fingerprint| fingerprint.to_string())
        .collect::<Vec<_>>()
        .join(",");
    format!("{MINECRAFT_ID}:{fingerprints}")
}

async fn project(id: &str) -> Result<Project> {
    let id = check_provider_id(id, true)?;
    let answer: Answer<Project> = API.get(&format!("/v1/mods/{id}"), &[]).await?;
    Ok(answer.data)
}

pub async fn get_mod_curseforge(args: GetModArgs) -> Result<Mod> {
    let project = project(&args.id).await?;
    Ok(args.apply_to(project.into()))
}

pub async fn get_mod_owners_curseforge(id: String) -> Result<Vec<String>> {
    let authors = project(&id).await?.authors;
    Ok(authors
        .into_iter()
        .flatten()
        .map(|author| author.name)
        .collect())
}

pub async fn get_mod_deps_curseforge(id: String) -> Result<Vec<Mod>> {
    // Every file names its own dependencies, so most come up once per file.
    let mut seen = HashSet::new();
    let ids: Vec<u64> = project(&id)
        .await?
        .latest_files
        .into_iter()
        .flatten()
        .flat_map(|file| file.dependencies.into_iter().flatten())
        .filter(|dependency| dependency.relation_type == Dependency::REQUIRED)
        .map(|dependency| dependency.mod_id)
        .filter(|id| seen.insert(*id))
        .collect();

    let mut mods: Vec<Project> = projects(&ids).await?;
    // CurseForge answers in an order of its own.
    mods.sort_by_key(|found| ids.iter().position(|id| *id == found.id));
    Ok(mods
        .into_iter()
        .map(|project| Mod {
            modpack: Some(String::new()),
            ..project.into()
        })
        .collect())
}

pub async fn search_mods_curseforge(args: SearchModsArgs) -> Result<Vec<Mod>> {
    let mod_type = ModType::from(args.mod_type.clone());

    let (sort_field, sort_order) = match args.sort_by.as_str() {
        "downloads" => ("6", "desc"), // TotalDownloads
        "updated" => ("3", "desc"),   // LastUpdated
        "name" => ("4", "asc"),       // Name
        _ => ("2", "desc"),           // Popularity (relevance default)
    };

    let mut query = vec![
        ("gameId", MINECRAFT_ID.to_string()),
        ("searchFilter", args.query.clone()),
        ("sortField", sort_field.to_string()),
        ("sortOrder", sort_order.to_string()),
        ("classId", mod_type.curseforge_id().to_string()),
        // Zero-based pagination offset. CurseForge caps `index + pageSize` at
        // 10000, and `pageSize` itself at 50.
        ("index", args.offset.to_string()),
        ("pageSize", "50".to_string()),
    ];

    let has_concrete_game_version = !args.game_version.is_empty() && args.game_version != "any";

    if has_concrete_game_version {
        let mut game_version = args.game_version.clone();
        // Resource packs, shaders and data packs are indexed on CurseForge by
        // the major.minor version only.
        if mod_type != ModType::Mod && mod_type != ModType::Modpack {
            let trimmed_version = game_version.split('.').collect::<Vec<&str>>();
            if trimmed_version.len() >= 2 {
                game_version = format!("{}.{}", trimmed_version[0], trimmed_version[1]);
            }
        }
        query.push(("gameVersion", game_version));
    }

    if has_concrete_game_version && (mod_type == ModType::Mod || mod_type == ModType::Modpack) {
        let mod_loader_type = ModLoader::from(args.mod_loader.clone());
        if mod_loader_type != ModLoader::Unknown {
            let Some(curseforge_id) = mod_loader_type.curseforge_id() else {
                return Ok(Vec::new());
            };
            query.push(("modLoaderType", curseforge_id.to_string()));
        }
    }

    if !args.categories.is_empty() {
        let ids = args
            .categories
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(",");
        query.push(("categoryIds", format!("[{ids}]")));
    }
    // CurseForge search exposes no open-source facet; that filter is
    // Modrinth-only and the frontend restricts the source set accordingly.

    let found: Answer<List<Project>> = API.get("/v1/mods/search", &query).await?;
    let mods = found.data.into_iter().map(|project| {
        let mut found = Mod::from(project);
        found.autoinstallable = args.filter_on && found.downloadable;
        found
    });
    Ok(mods.collect())
}

/// Fetches the CurseForge category list for a content type and maps it into
/// selectable search facets. CurseForge exposes numeric category ids (passed
/// back verbatim as `categoryIds`); the class rows and non-leaf groupings are
/// skipped so only user-facing categories remain.
pub async fn get_categories_curseforge(mod_type: ModType) -> Result<Vec<SearchCategory>> {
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

pub async fn get_latest_mod_version_curseforge(
    id: String,
    minecraft_version: String,
    mod_loader: ModLoader,
    mod_type: ModType,
    file_id: Option<String>,
) -> Result<Option<ModFile>> {
    let files = format!("/v1/mods/{}/files", check_provider_id(&id, true)?);
    if let Some(file_id) = file_id {
        let path = format!("{files}/{}", check_provider_id(&file_id, true)?);
        let file: Answer<ModFile> = API.get(&path, &[]).await?;
        return Ok(Some(file.data));
    }

    let mut query = vec![("gameVersion", minecraft_version)];
    if mod_type == ModType::Mod && mod_loader != ModLoader::Unknown {
        let Some(curseforge_id) = mod_loader.curseforge_id() else {
            return Ok(None);
        };
        query.push(("modLoaderType", curseforge_id.to_string()));
    }
    let files: Answer<List<ModFile>> = API.get(&files, &query).await?;
    let mut files = files.data.0;
    files.sort_by_key(|file| std::cmp::Reverse(file.file_date));
    // An author can bar third-party downloads per file, so take the
    // newest file that has a URL. With none, keep the newest so the
    // caller reports why it cannot be installed.
    let has_url = |file: &&ModFile| {
        file.download_url
            .as_deref()
            .is_some_and(|url| !url.trim().is_empty())
    };
    let newest = files.iter().find(has_url).or(files.first());
    Ok(Some(newest.ok_or(ErrorCode::NoVersion)?.clone()))
}

pub async fn download_mod_curseforge(
    settings: &impl SettingsStore,
    event_sink: &impl EventSink,
    id: String,
    minecraft_version: String,
    mod_loader: ModLoader,
    mod_type: ModType,
    file_id: Option<String>,
) -> Result<(PathBuf, String)> {
    log::info!(
        "Downloading CurseForge mod {id} for {minecraft_version} ({mod_loader:?}, file_id={file_id:?})"
    );
    let file = get_latest_mod_version_curseforge(
        id.clone(),
        minecraft_version,
        mod_loader,
        mod_type,
        file_id,
    )
    .await?
    .ok_or(ErrorCode::NoVersion)?;
    let file = UniversalModFile::try_from(file)?;
    let current_usage = settings.get_i64("curseforgeUsage")?.unwrap_or_default();
    settings.set_i64("curseforgeUsage", current_usage + 1)?;
    get_file(file, id, event_sink).await
}

/// The files with these fingerprints that a public project holds. CurseForge
/// still finds the files of a project it removed, such as a mod uploaded
/// without its author's permission, and calls them available, so the projects
/// are looked up too.
async fn public_files(fingerprints: &[u32]) -> Result<Vec<ModFile>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Matches {
        exact_matches: List<Match>,
    }
    #[derive(Deserialize)]
    struct Match {
        file: ModFile,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ProjectState {
        id: u64,
        is_available: bool,
    }

    let found: Answer<Matches> = API
        .post(
            &format!("/v1/fingerprints/{MINECRAFT_ID}"),
            &json!({ "fingerprints": fingerprints }),
        )
        .await?;
    let mut files: Vec<ModFile> = found
        .data
        .exact_matches
        .into_iter()
        .map(|found| found.file)
        .filter(|file| file.is_available)
        .collect();
    let mut project_ids: Vec<u64> = files.iter().map(|file| file.mod_id).collect();
    project_ids.sort_unstable();
    project_ids.dedup();
    let public: HashSet<u64> = projects::<ProjectState>(&project_ids)
        .await?
        .into_iter()
        .filter(|project| project.is_available)
        .map(|project| project.id)
        .collect();
    files.retain(|file| public.contains(&file.mod_id));
    Ok(files)
}

/// Those of the projects that CurseForge knows, in one request.
async fn projects<T: DeserializeOwned>(ids: &[u64]) -> Result<Vec<T>> {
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

/// Looks every jar up in one fingerprint request, and ignores the files of
/// projects that are no longer public. The second list names the
/// jars that are published, but whose author bars other apps from downloading
/// them.
pub(crate) async fn identify_modpack_curseforge(
    jars: &[UnknownJar],
) -> Result<(Vec<IdentifiedMod>, Vec<String>)> {
    log::info!("Identifying {} file(s) on CurseForge", jars.len());
    let fingerprints: Vec<u32> = jars.iter().map(|jar| jar.fingerprint).collect();
    let cache_key = fingerprint_cache_key(&fingerprints);

    let files = match CURSEFORGE_FINGERPRINT_CACHE.get(&cache_key).await {
        Some(files) => files,
        None => {
            let files = public_files(&fingerprints).await?;
            CURSEFORGE_FINGERPRINT_CACHE
                .insert(cache_key, files.clone())
                .await;
            files
        }
    };

    let mut mods = Vec::new();
    let mut barred = Vec::new();
    for file in files {
        let Some(hash) = file.hashes.iter().find(|hash| hash.algo == 1) else {
            continue;
        };
        let download_url = file
            .download_url
            .as_deref()
            .filter(|url| !url.trim().is_empty());
        // Copies of one file under several names share a single match.
        for jar in jars.iter().filter(|jar| jar.sha1 == hash.value) {
            let Some(download_url) = download_url else {
                barred.push(jar.file_name.clone());
                continue;
            };
            mods.push(IdentifiedMod {
                installed_mod: InstalledMod {
                    sha512: Some(jar.sha512.clone()),
                    ..InstalledMod::minimal(
                        file.mod_id.to_string(),
                        ModSource::CurseForge,
                        download_url.to_string(),
                    )
                },
                file_name: jar.file_name.clone(),
            });
        }
    }
    Ok((mods, barred))
}

#[cfg(test)]
pub(crate) async fn clear_curseforge_fingerprint_cache() {
    CURSEFORGE_FINGERPRINT_CACHE.invalidate_all();
    CURSEFORGE_FINGERPRINT_CACHE.run_pending_tasks().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha1::Digest;

    #[test]
    fn file_without_a_download_url_is_not_installable() {
        let file = |download_url: Option<&str>| ModFile {
            id: 1,
            mod_id: 2,
            is_available: true,
            file_name: "mod.jar".to_string(),
            hashes: Vec::new(),
            file_date: DateTime::default(),
            file_length: 0,
            download_url: download_url.map(ToOwned::to_owned),
        };

        for missing in [None, Some(""), Some("  ")] {
            assert_eq!(
                UniversalModFile::try_from(file(missing))
                    .unwrap_err()
                    .to_string(),
                "thirdPartyDownloadDisabled"
            );
        }
        assert_eq!(
            UniversalModFile::try_from(file(Some("https://example.invalid/mod.jar")))
                .unwrap()
                .download_url,
            "https://example.invalid/mod.jar"
        );
    }

    use crate::mc_mod::http::ProviderServer;
    use crate::models::{InstalledModpack, ModLoader};
    use httpmock::prelude::*;
    use tempfile::tempdir;

    fn curseforge_search_args(query: &str) -> SearchModsArgs {
        SearchModsArgs {
            query: query.to_string(),
            mod_type: "mod".to_string(),
            filter_on: false,
            game_version: String::new(),
            mod_loader: String::new(),
            categories: Vec::new(),
            open_source: false,
            sort_by: "relevance".to_string(),
            offset: 0,
        }
    }

    fn curseforge_get_mod_args(id: &str) -> GetModArgs {
        GetModArgs {
            id: id.to_string(),
            downloadable: true,
            show_previous_version: false,
            deletable: false,
            version_target: String::new(),
            mod_loader: ModLoader::Forge,
            modpack: String::new(),
            selectable: false,
            select_url: None,
        }
    }

    fn setup_modpack(mc_folder: &std::path::Path, name: &str) {
        let modpack_dir = mc_folder.join("modpacks").join(name);
        std::fs::create_dir_all(&modpack_dir).unwrap();
        std::fs::write(
            modpack_dir.join("modConfigV2.json"),
            serde_json::to_vec(&InstalledModpack {
                mod_config_version: String::new(),
                quadrant_version: String::new(),
                name: name.to_string(),
                version: "1.20.1".to_string(),
                mod_loader: ModLoader::Forge,
                mods: Vec::new(),
            })
            .unwrap(),
        )
        .unwrap();
    }

    fn shown<T: std::fmt::Debug>(result: Result<T>) -> String {
        crate::error::user_facing(result.unwrap_err()).to_string()
    }

    /// What each request about project 42 and a search are shown as.
    async fn every_failure() -> Vec<String> {
        let id = || "42".to_string();
        let latest = |file_id: Option<String>| {
            get_latest_mod_version_curseforge(
                id(),
                "1.20.1".to_string(),
                ModLoader::Forge,
                ModType::Mod,
                file_id,
            )
        };
        vec![
            shown(get_mod_curseforge(curseforge_get_mod_args("42")).await),
            shown(get_mod_owners_curseforge(id()).await),
            shown(get_mod_deps_curseforge(id()).await),
            shown(search_mods_curseforge(curseforge_search_args("jei")).await),
            shown(get_categories_curseforge(ModType::Mod).await),
            shown(latest(None).await),
            shown(latest(Some("1".to_string())).await),
        ]
    }

    // CurseForge answers a missing project and a refused key with no body at
    // all, and a bad request with a JSON problem report.
    #[tokio::test]
    async fn a_request_curseforge_refuses_is_an_error_and_not_an_answer() {
        for (status, body, expected) in [
            (404, "", "errorNotFound"),
            (403, "", "errorForbidden"),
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

        let mut args = curseforge_search_args("odd");
        args.filter_on = true;
        let mods = search_mods_curseforge(args).await.unwrap();
        let ids: Vec<_> = mods.iter().map(|found| found.id.as_str()).collect();
        assert_eq!(ids, ["6", "7"]);
        assert_eq!(mods[0].url, "https://curseforge.com/minecraft/mc-mods/bare");
        assert!(mods[0].thumbnail_urls.is_empty());
        assert!(mods[0].downloadable && mods[0].autoinstallable);
        assert_eq!(mods[1].url, "https://example.invalid/barred");
        // Its author doesn't let other apps download it.
        assert!(!mods[1].downloadable && !mods[1].autoinstallable);
    }

    #[tokio::test]
    async fn get_mod_curseforge_uses_shared_http_cache() {
        let server = ProviderServer::start().await;

        let project = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/mods/42")
                .header("x-api-key", env!("ETERNAL_API_TOKEN"));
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

        let args = curseforge_get_mod_args("42");
        get_mod_curseforge(args.clone()).await.unwrap();
        get_mod_curseforge(args).await.unwrap();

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

        let dependencies = get_mod_deps_curseforge("42".into()).await.unwrap();
        batch.assert_calls(1);
        let shown: Vec<_> = dependencies
            .iter()
            .map(|each| (each.id.as_str(), each.downloadable))
            .collect();
        assert_eq!(shown, [("8", false), ("7", true)]);
    }

    #[tokio::test]
    async fn identify_modpack_curseforge_uses_manual_fingerprint_cache() {
        let server = ProviderServer::start().await;

        let temp_dir = tempdir().unwrap();
        let mc_folder = temp_dir.path().join(".minecraft");
        let modpack_dir = mc_folder.join("modpacks").join("alpha");
        setup_modpack(&mc_folder, "alpha");

        let file_bytes = b"curseforge-jar";
        std::fs::write(modpack_dir.join("unknown.jar"), file_bytes).unwrap();
        let sha1 = hex::encode(sha1::Sha1::digest(file_bytes));

        let fingerprint = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/fingerprints/432")
                .header("x-api-key", env!("ETERNAL_API_TOKEN"));
            then.status(200).json_body(json!({
                "data": {
                    "exactMatches": [{
                        "file": {
                            "id": 1,
                            "gameId": 432,
                            "modId": 123,
                            "isAvailable": true,
                            "fileName": "unknown.jar",
                            "hashes": [{
                                "value": sha1,
                                "algo": 1
                            }],
                            "fileDate": "2024-01-01T00:00:00+00:00",
                            "fileLength": 15,
                            "downloadUrl": "https://example.invalid/mod.jar"
                        }
                    }]
                }
            }));
        });

        let project = mock_projects(&server, json!([{ "id": 123, "isAvailable": true }]));

        let jars = super::super::unknown_jars(&mc_folder, "alpha")
            .await
            .unwrap();
        let first = identify_modpack_curseforge(&jars).await.unwrap();
        let second = identify_modpack_curseforge(&jars).await.unwrap();

        assert_eq!(first.0.len(), 1);
        assert_eq!(second.0.len(), 1);
        fingerprint.assert_calls(1);
        project.assert_calls(1);
    }

    fn mock_projects(server: &MockServer, projects: serde_json::Value) -> httpmock::Mock<'_> {
        server.mock(|when, then| {
            when.method(POST)
                .path("/v1/mods")
                .header("x-api-key", env!("ETERNAL_API_TOKEN"));
            then.status(200).json_body(json!({ "data": projects }));
        })
    }

    #[tokio::test]
    async fn every_file_curseforge_publishes_is_reported_as_published() {
        let server = ProviderServer::start().await;
        let temp_dir = tempdir().unwrap();
        let mc_folder = temp_dir.path().join(".minecraft");
        let modpack_dir = mc_folder.join("modpacks").join("alpha");
        setup_modpack(&mc_folder, "alpha");
        for (name, bytes) in [
            ("twice.jar", "published"),
            ("twice (1).jar", "published"),
            ("barred.jar", "author says no"),
            ("removed.jar", "project removed"),
            ("forgotten.jar", "project forgotten"),
            ("mine.jar", "my own"),
        ] {
            std::fs::write(modpack_dir.join(name), bytes).unwrap();
        }
        let published = |bytes: &str, mod_id: i64, download_url: Option<&str>| {
            json!({ "file": {
                "id": 1,
                "gameId": 432,
                "modId": mod_id,
                "isAvailable": true,
                "fileName": "published.jar",
                "hashes": [{ "value": hex::encode(sha1::Sha1::digest(bytes)), "algo": 1 }],
                "fileDate": "2024-01-01T00:00:00+00:00",
                "fileLength": 9,
                "downloadUrl": download_url,
            }})
        };
        server.mock(|when, then| {
            when.method(POST).path("/v1/fingerprints/432");
            then.status(200)
                .json_body(json!({ "data": { "exactMatches": [
                    published("published", 1, Some("https://example.invalid/published.jar")),
                    published("author says no", 2, None),
                    published("project removed", 3, Some("https://example.invalid/removed.jar")),
                    published("project forgotten", 4, None),
                ]}}));
        });
        mock_projects(
            &server,
            json!([
                { "id": 1, "isAvailable": true },
                { "id": 2, "isAvailable": true },
                { "id": 3, "isAvailable": false },
            ]),
        );
        server.mock(|when, then| {
            when.method(POST).path("/v2/version_files");
            then.status(503);
        });

        let listed =
            crate::account::mod_uploads::list_unknown_mods(&mc_folder, "alpha", true, true)
                .await
                .unwrap();

        // Modrinth being down doesn't hide what CurseForge answered.
        assert!(listed.provider_check_failed);
        let file = |name: &str| {
            let file = listed.files.iter().find(|file| file.file_name == name);
            let file = file.unwrap();
            let matches: Vec<_> = file.matches.iter().map(|mod_| mod_.id.as_str()).collect();
            (matches, file.barred_on.clone())
        };
        assert_eq!(file("twice.jar"), (vec!["1"], vec![]));
        assert_eq!(file("twice (1).jar"), (vec!["1"], vec![]));
        assert_eq!(file("barred.jar"), (vec![], vec![ModSource::CurseForge]));
        // Removed projects count as if CurseForge never had the file.
        assert_eq!(file("removed.jar"), (vec![], vec![]));
        assert_eq!(file("forgotten.jar"), (vec![], vec![]));
        assert_eq!(file("mine.jar"), (vec![], vec![]));
        // Identifying can't offer less than both providers were asked for.
        let identified =
            crate::mc_mod::identify_modpack(&mc_folder, "alpha".to_string(), true, true).await;
        assert!(identified.is_err());
    }

    #[tokio::test]
    async fn search_mods_curseforge_serializes_query_and_pagination_params() {
        let server = ProviderServer::start().await;

        let search = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/mods/search")
                .header("x-api-key", env!("ETERNAL_API_TOKEN"))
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

        let mut args = curseforge_search_args("jei");
        args.game_version = "1.20.1".to_string();
        args.mod_loader = "Forge".to_string();
        args.categories = vec!["423".to_string(), "5191".to_string()];
        args.sort_by = "updated".to_string();
        args.offset = 50;

        let mods = search_mods_curseforge(args).await.unwrap();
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

        search_mods_curseforge(curseforge_search_args("broken"))
            .await
            .unwrap_err();
    }

    #[tokio::test]
    async fn get_latest_mod_version_curseforge_sorts_files_by_date() {
        let server = ProviderServer::start().await;

        let files = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/mods/77/files")
                .header("x-api-key", env!("ETERNAL_API_TOKEN"))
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

        let file = get_latest_mod_version_curseforge(
            "77".to_string(),
            "1.20.1".to_string(),
            ModLoader::Forge,
            ModType::Mod,
            None,
        )
        .await
        .unwrap()
        .unwrap();

        files.assert();
        assert_eq!(file.id, 2);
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

        let latest = |id: &str| {
            get_latest_mod_version_curseforge(
                id.to_string(),
                "1.20.1".to_string(),
                ModLoader::Forge,
                ModType::Mod,
                None,
            )
        };
        assert_eq!(latest("78").await.unwrap().unwrap().id, 1);
        // Nothing downloadable: keep the file so the caller can say why.
        assert_eq!(latest("79").await.unwrap().unwrap().id, 3);
    }

    #[tokio::test]
    async fn get_latest_mod_version_curseforge_uses_explicit_file_id() {
        let server = ProviderServer::start().await;

        let file_lookup = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/mods/77/files/999")
                .header("x-api-key", env!("ETERNAL_API_TOKEN"));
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

        let file = get_latest_mod_version_curseforge(
            "77".to_string(),
            "1.20.1".to_string(),
            ModLoader::Forge,
            ModType::Mod,
            Some("999".to_string()),
        )
        .await
        .unwrap()
        .unwrap();

        file_lookup.assert();
        assert_eq!(file.id, 999);
        assert_eq!(file.file_name, "pinned.jar");
    }

    #[tokio::test]
    async fn get_categories_curseforge_skips_class_rows_and_invalid_entries() {
        let server = ProviderServer::start().await;

        let _mock = server.mock(|when, then| {
            when.method(GET)
                .path("/v1/categories")
                .header("x-api-key", env!("ETERNAL_API_TOKEN"))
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

        let categories = get_categories_curseforge(ModType::Mod).await.unwrap();

        assert_eq!(categories.len(), 1);
        assert_eq!(categories[0].id, "423");
        assert_eq!(categories[0].name, "Map and Information");
        assert_eq!(categories[0].header, "categories");
        assert_eq!(categories[0].source, ModSource::CurseForge);
    }
}
