pub const BASE_URL: &str = "https://api.curseforge.com";
pub const MINECRAFT_ID: i32 = 432;

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use chrono::prelude::*;
use moka::future::Cache as MokaCache;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};

use crate::{
    Result,
    error::ErrorCode,
    models::{InstalledMod, ModLoader, ModSource},
    ports::{EventSink, SettingsStore},
};

use super::{
    GetModArgs, IdentifiedMod, Mod, ModType, SearchCategory, SearchModsArgs, UniversalModFile,
    UnknownJar, check_provider_id, get_file, get_mod_url,
};
use crate::mc_mod::http::{json, provider_cached_client, provider_http_client};

pub(crate) fn curseforge_api_base() -> String {
    #[cfg(test)]
    if let Ok(base_url) = std::env::var("QUADRANT_TEST_CURSEFORGE_API_BASE") {
        return base_url;
    }

    BASE_URL.to_string()
}

/// The files [`public_files`] found for a set of fingerprints.
static CURSEFORGE_FINGERPRINT_CACHE: Lazy<MokaCache<String, Vec<ModFile>>> = Lazy::new(|| {
    MokaCache::builder()
        .max_capacity(128)
        .time_to_live(Duration::from_secs(600))
        .build()
});

#[derive(Serialize, Clone, Deserialize, Debug)]
pub struct ModFilesResponse {
    data: Vec<ModFile>,
}

#[derive(Serialize, Clone, Deserialize, Debug)]
pub struct ModFileResponse {
    data: ModFile,
}

#[derive(Serialize, Clone, Deserialize, Debug)]
pub struct ExactMatchesResponse {
    data: ExactMatches,
}

#[derive(Serialize, Clone, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ModFile {
    pub id: u64,
    pub game_id: u64,
    pub mod_id: u64,
    pub is_available: bool,
    pub file_name: String,
    pub hashes: Vec<Hash>,
    pub file_date: String,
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
            .ok_or_else(|| {
                anyhow::Error::from(crate::error::ErrorCode::ThirdPartyDownloadDisabled)
            })?;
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

#[derive(Serialize, Clone, Deserialize, Debug)]
pub struct Hash {
    pub value: String,
    pub algo: u8,
}

#[derive(Serialize, Clone, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExactMatches {
    pub exact_matches: Vec<ExactMatch>,
}

#[derive(Serialize, Clone, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExactMatch {
    pub file: ModFile,
}

/// Whether the author lets third-party apps download this project. When
/// they do not, every file's `downloadUrl` is null.
fn allows_distribution(mod_data: &serde_json::Value) -> bool {
    mod_data["allowModDistribution"].as_bool().unwrap_or(true)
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

pub async fn get_mod_curseforge(args: GetModArgs) -> Result<Mod> {
    let id = check_provider_id(&args.id, true)?;
    let res_json: serde_json::Value = json(
        provider_cached_client()
            .get(format!("{}/v1/mods/{}", curseforge_api_base(), id))
            .header("X-API-Key", env!("ETERNAL_API_TOKEN")),
    )
    .await?;
    let res_data = &res_json["data"];
    let mod_class =
        ModType::from_curseforge_class(res_data["classId"].as_i64().unwrap_or_default());
    let screenshots: Vec<String> = res_data["screenshots"]
        .as_array()
        .unwrap_or(&vec![])
        .iter()
        .map(|screenshot| {
            screenshot["thumbnailUrl"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    let logo = res_data["logo"]["url"]
        .as_str()
        .unwrap_or("https://github.com/QuadrantMC/quadrant/raw/next/public/logoNoBg.png")
        .to_string();
    Ok(Mod {
        id: args.id,
        name: res_data["name"].as_str().unwrap_or_default().to_string(),
        description: res_data["summary"].as_str().unwrap_or_default().to_string(),
        download_count: res_data["downloadCount"].as_i64().unwrap_or_default(),
        version: res_data["dateModified"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        date_modified: res_data["dateModified"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        mod_type: mod_class,
        source: ModSource::CurseForge,
        slug: res_data["slug"].as_str().unwrap_or_default().to_string(),
        thumbnail_urls: screenshots,
        url: res_data["links"]["websiteUrl"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        license: "Unknown".to_string(),
        mod_icon_url: logo,
        downloadable: args.downloadable && allows_distribution(res_data),
        show_previous_version: args.show_previous_version,
        new_version: None,
        deleteable: args.deletable,
        autoinstallable: false,
        selectable: args.selectable,
        select_url: args.select_url,
        modpack: Some(args.modpack),
    })
}

pub async fn get_mod_owners_curseforge(id: String) -> Result<Vec<String>> {
    let id = check_provider_id(&id, true)?;
    let res_json: serde_json::Value = json(
        provider_cached_client()
            .get(format!("{}/v1/mods/{}", curseforge_api_base(), id))
            .header("X-API-Key", env!("ETERNAL_API_TOKEN")),
    )
    .await?;
    let mut owners = Vec::new();
    if let Some(authors) = res_json["data"]["authors"].as_array() {
        for author in authors {
            if let Some(username) = author["name"].as_str() {
                owners.push(username.to_string());
            }
        }
    }
    Ok(owners)
}

pub async fn get_mod_deps_curseforge(id: String) -> Result<Vec<Mod>> {
    let id = check_provider_id(&id, true)?;
    let res_json: serde_json::Value = json(
        provider_cached_client()
            .get(format!("{}/v1/mods/{}", curseforge_api_base(), id))
            .header("X-API-Key", env!("ETERNAL_API_TOKEN")),
    )
    .await?;
    // Every file names its own dependencies, so most come up once per file.
    let mut seen = HashSet::new();
    let mods_to_get: Vec<String> = res_json["data"]["latestFiles"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|file| file["dependencies"].as_array().into_iter().flatten())
        .filter_map(|mod_info| {
            if let (Some(mod_info_id), Some(relation_type)) = (
                mod_info["modId"].as_u64(),
                mod_info["relationType"].as_i64(),
            ) && relation_type == 3
            {
                return Some(mod_info_id.to_string());
            }
            None
        })
        .filter(|id| seen.insert(id.clone()))
        .collect();

    let mut mods = Vec::new();
    for mod_to_get in mods_to_get {
        mods.push(
            get_mod_curseforge(GetModArgs {
                id: mod_to_get,
                show_previous_version: false,
                downloadable: true,
                deletable: false,
                mod_loader: ModLoader::Unknown,
                version_target: String::new(),
                modpack: String::new(),
                selectable: false,
                select_url: None,
            })
            .await?,
        );
    }
    Ok(mods)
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

    let raw_uri = reqwest::Url::parse_with_params(
        format!("{}/v1/mods/search", curseforge_api_base()).as_str(),
        query.iter().map(|(key, value)| (*key, value.as_str())),
    )?;

    let response_json: serde_json::Value = json(
        provider_cached_client()
            .get(raw_uri)
            .header("X-API-Key", env!("ETERNAL_API_TOKEN")),
    )
    .await?;

    let mut mods = Vec::new();
    if let Some(data) = response_json["data"].as_array() {
        for mod_data in data {
            mods.push(Mod {
                id: mod_data["id"].as_i64().unwrap_or_default().to_string(),
                name: mod_data["name"].as_str().unwrap_or_default().to_string(),
                description: mod_data["summary"].as_str().unwrap_or_default().to_string(),
                download_count: mod_data["downloadCount"].as_i64().unwrap_or_default(),
                version: mod_data["dateModified"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                date_modified: mod_data["dateModified"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                mod_type: ModType::from_curseforge_class(
                    mod_data["classId"].as_i64().unwrap_or_default(),
                ),
                source: ModSource::CurseForge,
                slug: mod_data["slug"].as_str().unwrap_or_default().to_string(),
                thumbnail_urls: mod_data["screenshots"]
                    .as_array()
                    .unwrap_or(&vec![])
                    .iter()
                    .map(|screenshot| {
                        screenshot["thumbnailUrl"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect(),
                url: get_mod_url(
                    mod_data["slug"].as_str().unwrap_or_default().to_string(),
                    ModType::from_curseforge_class(
                        mod_data["classId"].as_i64().unwrap_or_default(),
                    ),
                    ModSource::CurseForge,
                ),
                license: "Unknown".to_string(),
                mod_icon_url: mod_data["logo"]["url"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                downloadable: allows_distribution(mod_data),
                show_previous_version: false,
                new_version: None,
                deleteable: false,
                autoinstallable: args.filter_on && allows_distribution(mod_data),
                selectable: false,
                select_url: None,
                modpack: None,
            });
        }
    }
    Ok(mods)
}

/// Fetches the CurseForge category list for a content type and maps it into
/// selectable search facets. CurseForge exposes numeric category ids (passed
/// back verbatim as `categoryIds`); the class rows and non-leaf groupings are
/// skipped so only user-facing categories remain.
pub async fn get_categories_curseforge(mod_type: ModType) -> Result<Vec<SearchCategory>> {
    let class_id = mod_type.curseforge_id();
    let raw_uri = reqwest::Url::parse_with_params(
        format!("{}/v1/categories", curseforge_api_base()).as_str(),
        [
            ("gameId", MINECRAFT_ID.to_string()),
            ("classId", class_id.to_string()),
        ]
        .iter()
        .map(|(key, value)| (*key, value.as_str())),
    )?;

    let response_json: serde_json::Value = json(
        provider_cached_client()
            .get(raw_uri)
            .header("X-API-Key", env!("ETERNAL_API_TOKEN")),
    )
    .await?;

    let mut categories = Vec::new();
    if let Some(data) = response_json["data"].as_array() {
        for category in data {
            // Skip the class row itself; only real categories are selectable.
            if category["isClass"].as_bool().unwrap_or(false) {
                continue;
            }
            let id = category["id"].as_i64().unwrap_or_default();
            let name = category["name"].as_str().unwrap_or_default().to_string();
            if id == 0 || name.is_empty() {
                continue;
            }
            categories.push(SearchCategory {
                id: id.to_string(),
                name,
                header: "categories".to_string(),
                source: ModSource::CurseForge,
            });
        }
    }

    Ok(categories)
}

pub async fn get_latest_mod_version_curseforge(
    id: String,
    minecraft_version: String,
    mod_loader: ModLoader,
    mod_type: ModType,
    file_id: Option<String>,
) -> Result<Option<ModFile>> {
    let id = check_provider_id(&id, true)?;
    let mut url = format!("{}/v1/mods/{}/files", curseforge_api_base(), id);
    let mut query = vec![("gameVersion", minecraft_version)];
    if let Some(file_id) = file_id.clone() {
        // Explicit file installs do not use modLoaderType, so preserve them even if
        // the last selected UI loader is Modrinth-only.
        url = format!("{}/{}", url, check_provider_id(&file_id, true)?);
    } else if mod_type == ModType::Mod && mod_loader != ModLoader::Unknown {
        let Some(curseforge_id) = mod_loader.curseforge_id() else {
            return Ok(None);
        };
        query.push(("modLoaderType", curseforge_id.to_string()));
    }

    if file_id.is_some() {
        let file: ModFileResponse = json(
            provider_cached_client()
                .get(&url)
                .header("X-API-Key", env!("ETERNAL_API_TOKEN")),
        )
        .await?;
        return Ok(Some(file.data));
    }

    let url = reqwest::Url::parse_with_params(
        url.as_str(),
        query.iter().map(|(key, value)| (*key, value.as_str())),
    )?;
    let files: ModFilesResponse = json(
        provider_cached_client()
            .get(url)
            .header("X-API-Key", env!("ETERNAL_API_TOKEN")),
    )
    .await?;
    let mut data = files.data;
    if data.is_empty() {
        return Err(ErrorCode::NoVersion.into());
    }
    data.sort_by(|a, b| {
        let date_a = DateTime::parse_from_rfc3339(&a.file_date).ok();
        let date_b = DateTime::parse_from_rfc3339(&b.file_date).ok();
        date_b.cmp(&date_a)
    });
    // An author can bar third-party downloads per file, so take the
    // newest file that has a URL. With none, keep the newest so the
    // caller reports why it cannot be installed.
    let has_url = |file: &&ModFile| {
        file.download_url
            .as_deref()
            .is_some_and(|url| !url.trim().is_empty())
    };
    Ok(data.iter().find(has_url).or(data.first()).cloned())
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

#[derive(Deserialize)]
struct ProjectsResponse {
    data: Vec<ProjectState>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectState {
    id: u64,
    is_available: bool,
}

/// The files with these fingerprints that a public project holds. CurseForge
/// still finds the files of a project it removed, such as a mod uploaded
/// without its author's permission, and calls them available, so the projects
/// are looked up too.
async fn public_files(fingerprints: &[u32]) -> Result<Vec<ModFile>> {
    let mut files: Vec<ModFile> = provider_http_client()
        .post(format!(
            "{}/v1/fingerprints/{}",
            curseforge_api_base(),
            MINECRAFT_ID
        ))
        .header("X-API-Key", env!("ETERNAL_API_TOKEN"))
        .json(&serde_json::json!({ "fingerprints": fingerprints }))
        .send()
        .await?
        .error_for_status()?
        .json::<ExactMatchesResponse>()
        .await?
        .data
        .exact_matches
        .into_iter()
        .map(|found| found.file)
        .filter(|file| file.is_available)
        .collect();
    if files.is_empty() {
        return Ok(files);
    }

    let mut project_ids: Vec<u64> = files.iter().map(|file| file.mod_id).collect();
    project_ids.sort_unstable();
    project_ids.dedup();
    let response = provider_http_client()
        .post(format!("{}/v1/mods", curseforge_api_base()))
        .header("X-API-Key", env!("ETERNAL_API_TOKEN"))
        .json(&serde_json::json!({ "modIds": project_ids }))
        .send()
        .await?;
    // The answer when CurseForge knows none of the projects.
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    let projects = response
        .error_for_status()?
        .json::<ProjectsResponse>()
        .await?
        .data;
    files.retain(|file| {
        projects
            .iter()
            .any(|project| project.id == file.mod_id && project.is_available)
    });
    Ok(files)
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
    fn a_project_is_distributable_unless_the_author_says_otherwise() {
        assert!(allows_distribution(
            &json!({ "allowModDistribution": true })
        ));
        assert!(allows_distribution(&json!({})));
        assert!(allows_distribution(
            &json!({ "allowModDistribution": null })
        ));
        assert!(!allows_distribution(
            &json!({ "allowModDistribution": false })
        ));
    }

    #[test]
    fn file_without_a_download_url_is_not_installable() {
        let file = |download_url: Option<&str>| ModFile {
            id: 1,
            game_id: 432,
            mod_id: 2,
            is_available: true,
            file_name: "mod.jar".to_string(),
            hashes: Vec::new(),
            file_date: String::new(),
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

    use crate::mc_mod::http::{
        PROVIDER_HTTP_TEST_MUTEX, ProviderServer, clear_provider_http_cache,
    };
    use crate::models::{InstalledModpack, ModLoader};
    use httpmock::prelude::*;
    use serde_json::json;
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
    async fn get_mod_curseforge_uses_shared_http_cache() {
        let _guard = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        clear_provider_http_cache().await;

        let server = MockServer::start();
        unsafe {
            std::env::set_var("QUADRANT_TEST_CURSEFORGE_API_BASE", server.base_url());
        }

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

        unsafe {
            std::env::remove_var("QUADRANT_TEST_CURSEFORGE_API_BASE");
        }
        clear_provider_http_cache().await;
    }

    #[tokio::test]
    async fn a_dependency_of_several_files_is_listed_once() {
        let _guard = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        clear_provider_http_cache().await;

        let server = MockServer::start();
        unsafe {
            std::env::set_var("QUADRANT_TEST_CURSEFORGE_API_BASE", server.base_url());
        }
        let file = |ids: &[u32]| {
            let dependencies: Vec<_> = ids
                .iter()
                .map(|id| json!({ "modId": id, "relationType": 3 }))
                .collect();
            json!({ "dependencies": dependencies })
        };
        server.mock(|when, then| {
            when.method(GET).path("/v1/mods/42");
            then.status(200).json_body(json!({
                "data": { "latestFiles": [file(&[8, 7]), file(&[7, 8]), file(&[7, 9])] }
            }));
        });
        for id in [7, 8, 9] {
            server.mock(|when, then| {
                when.method(GET).path(format!("/v1/mods/{id}"));
                then.status(200).json_body(json!({
                    "data": {
                        "id": id,
                        "classId": 6,
                        "name": format!("Library {id}"),
                        "summary": "",
                        "downloadCount": 5,
                        "dateModified": "2024-01-01T00:00:00Z",
                        "slug": format!("library-{id}"),
                        "screenshots": [],
                        "links": { "websiteUrl": "https://example.invalid/mod" },
                        "logo": { "url": "https://example.invalid/logo.png" }
                    }
                }));
            });
        }

        let dependencies = get_mod_deps_curseforge("42".into()).await.unwrap();
        let ids: Vec<_> = dependencies.iter().map(|each| each.id.as_str()).collect();
        assert_eq!(ids, ["8", "7", "9"]);

        unsafe {
            std::env::remove_var("QUADRANT_TEST_CURSEFORGE_API_BASE");
        }
        clear_provider_http_cache().await;
    }

    #[tokio::test]
    async fn identify_modpack_curseforge_uses_manual_fingerprint_cache() {
        let _guard = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        clear_provider_http_cache().await;
        clear_curseforge_fingerprint_cache().await;

        let server = MockServer::start();
        unsafe {
            std::env::set_var("QUADRANT_TEST_CURSEFORGE_API_BASE", server.base_url());
        }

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

        unsafe {
            std::env::remove_var("QUADRANT_TEST_CURSEFORGE_API_BASE");
        }
        clear_curseforge_fingerprint_cache().await;
        clear_provider_http_cache().await;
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
        let _guard = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        clear_provider_http_cache().await;
        clear_curseforge_fingerprint_cache().await;
        let server = MockServer::start();
        unsafe {
            std::env::set_var("QUADRANT_TEST_CURSEFORGE_API_BASE", server.base_url());
            std::env::set_var("QUADRANT_TEST_MODRINTH_API_BASE", server.base_url());
        }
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

        unsafe {
            std::env::remove_var("QUADRANT_TEST_CURSEFORGE_API_BASE");
            std::env::remove_var("QUADRANT_TEST_MODRINTH_API_BASE");
        }
        clear_curseforge_fingerprint_cache().await;
        clear_provider_http_cache().await;
    }

    #[tokio::test]
    async fn search_mods_curseforge_serializes_query_and_pagination_params() {
        let _guard = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        clear_provider_http_cache().await;

        let server = MockServer::start();
        unsafe {
            std::env::set_var("QUADRANT_TEST_CURSEFORGE_API_BASE", server.base_url());
        }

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

        unsafe {
            std::env::remove_var("QUADRANT_TEST_CURSEFORGE_API_BASE");
        }
        clear_provider_http_cache().await;
    }

    #[tokio::test]
    async fn search_mods_curseforge_errors_on_http_error_status() {
        let _guard = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        clear_provider_http_cache().await;

        let server = MockServer::start();
        unsafe {
            std::env::set_var("QUADRANT_TEST_CURSEFORGE_API_BASE", server.base_url());
        }

        let _mock = server.mock(|when, then| {
            when.method(GET).path("/v1/mods/search");
            then.status(500)
                .header("content-type", "text/plain")
                .body("search backend exploded");
        });

        search_mods_curseforge(curseforge_search_args("broken"))
            .await
            .unwrap_err();

        unsafe {
            std::env::remove_var("QUADRANT_TEST_CURSEFORGE_API_BASE");
        }
        clear_provider_http_cache().await;
    }

    #[tokio::test]
    async fn get_latest_mod_version_curseforge_sorts_files_by_date() {
        let _guard = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        clear_provider_http_cache().await;

        let server = MockServer::start();
        unsafe {
            std::env::set_var("QUADRANT_TEST_CURSEFORGE_API_BASE", server.base_url());
        }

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

        unsafe {
            std::env::remove_var("QUADRANT_TEST_CURSEFORGE_API_BASE");
        }
        clear_provider_http_cache().await;
    }

    #[tokio::test]
    async fn get_latest_mod_version_curseforge_prefers_a_downloadable_file() {
        let _guard = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        clear_provider_http_cache().await;

        let server = MockServer::start();
        unsafe {
            std::env::set_var("QUADRANT_TEST_CURSEFORGE_API_BASE", server.base_url());
        }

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

        unsafe {
            std::env::remove_var("QUADRANT_TEST_CURSEFORGE_API_BASE");
        }
        clear_provider_http_cache().await;
    }

    #[tokio::test]
    async fn get_latest_mod_version_curseforge_uses_explicit_file_id() {
        let _guard = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        clear_provider_http_cache().await;

        let server = MockServer::start();
        unsafe {
            std::env::set_var("QUADRANT_TEST_CURSEFORGE_API_BASE", server.base_url());
        }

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

        unsafe {
            std::env::remove_var("QUADRANT_TEST_CURSEFORGE_API_BASE");
        }
        clear_provider_http_cache().await;
    }

    #[tokio::test]
    async fn get_categories_curseforge_skips_class_rows_and_invalid_entries() {
        let _guard = PROVIDER_HTTP_TEST_MUTEX.lock().await;
        clear_provider_http_cache().await;

        let server = MockServer::start();
        unsafe {
            std::env::set_var("QUADRANT_TEST_CURSEFORGE_API_BASE", server.base_url());
        }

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

        unsafe {
            std::env::remove_var("QUADRANT_TEST_CURSEFORGE_API_BASE");
        }
        clear_provider_http_cache().await;
    }
}
