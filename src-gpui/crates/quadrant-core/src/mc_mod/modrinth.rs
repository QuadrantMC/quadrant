use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use chrono::prelude::*;
use serde::Deserialize;
use serde_json::json;

use crate::{
    Result,
    error::ErrorCode,
    models::{ModLoader, ModSource},
    ports::{EventSink, SettingsStore},
};

use super::http::{Api, List};
use super::{
    GetModArgs, IdentifiedMod, InstalledMod, Mod, ModType, SearchCategory, SearchModsArgs,
    UniversalModFile, UnknownJar, check_provider_id, get_file, get_mod_url,
};

pub(super) const API: Api = Api {
    base: "https://api.modrinth.com",
    test_base: "QUADRANT_TEST_MODRINTH_API_BASE",
    key: None,
};

/// A project as its own route returns it, or as a search hit, which has other
/// names for some of the fields.
#[derive(Deserialize)]
struct Project {
    #[serde(alias = "project_id")]
    id: String,
    /// Of a hit, the type it is most of all: a mod that is also a data pack
    /// is a mod, even in a search for data packs.
    project_type: String,
    slug: Option<String>,
    title: String,
    description: Option<String>,
    downloads: Option<i64>,
    #[serde(alias = "date_modified")]
    updated: Option<String>,
    license: Option<License>,
    /// Ids of the project's versions. A hit lists Minecraft versions here.
    versions: Option<List<String>>,
    icon_url: Option<String>,
    gallery: Option<List<Picture>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum License {
    Hit(String),
    Project { name: String },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Picture {
    Hit(String),
    Project { url: String },
}

impl Project {
    fn into_mod(self, mod_type: ModType) -> Mod {
        // An id opens the same page as the slug.
        let slug = self.slug.unwrap_or_else(|| self.id.clone());
        Mod {
            id: self.id,
            name: self.title,
            description: self.description.unwrap_or_default(),
            download_count: self.downloads.unwrap_or_default(),
            version: self
                .versions
                .and_then(|versions| versions.into_iter().last())
                .unwrap_or_default(),
            date_modified: self.updated.unwrap_or_default(),
            mod_type,
            source: ModSource::Modrinth,
            url: get_mod_url(slug.clone(), mod_type, ModSource::Modrinth),
            slug,
            thumbnail_urls: self
                .gallery
                .into_iter()
                .flatten()
                .map(|(Picture::Hit(url) | Picture::Project { url })| url)
                .collect(),
            license: self
                .license
                .map(|(License::Hit(name) | License::Project { name })| name)
                .unwrap_or_default(),
            mod_icon_url: self.icon_url.unwrap_or_default(),
            downloadable: true,
            show_previous_version: false,
            new_version: None,
            deleteable: false,
            autoinstallable: false,
            selectable: false,
            select_url: None,
            modpack: None,
        }
    }

    /// The project as something Quadrant can install, which a modpack or a
    /// plugin isn't.
    fn into_installable_mod(self) -> Result<Mod> {
        let mod_type = match self.project_type.as_str() {
            "mod" => ModType::Mod,
            "resourcepack" => ModType::ResourcePack,
            "shader" => ModType::ShaderPack,
            _ => return Err(ErrorCode::UnsupportedDownload.into()),
        };
        Ok(self.into_mod(mod_type))
    }
}

pub async fn search_mods_modrinth(args: SearchModsArgs) -> Result<Vec<Mod>> {
    let mod_type = ModType::from(args.mod_type.clone());

    // Facet groups are AND-ed together; identifiers within a single group are
    // OR-ed. `project_type` scopes the content type, loader/version/open-source
    // each constrain further, and the selected categories form one OR group.
    let mut facet_groups: Vec<String> = vec![format!("[\"project_type:{mod_type}\"]")];

    if !args.game_version.is_empty() && args.game_version != "any" {
        facet_groups.push(format!("[\"versions:{}\"]", args.game_version));
    }

    let loader = ModLoader::from(args.mod_loader.clone());
    if loader != ModLoader::Unknown
        && let Some(loader_slug) = loader.modrinth_slug()
    {
        facet_groups.push(format!("[\"categories:{loader_slug}\"]"));
    }

    if !args.categories.is_empty() {
        let inner = args
            .categories
            .iter()
            .map(|category| format!("\"categories:{category}\""))
            .collect::<Vec<_>>()
            .join(",");
        facet_groups.push(format!("[{inner}]"));
    }

    if args.open_source {
        facet_groups.push("[\"open_source:true\"]".to_string());
    }

    let facets_param = format!("[{}]", facet_groups.join(","));

    let index = match args.sort_by.as_str() {
        "downloads" => "downloads",
        "updated" => "updated",
        _ => "relevance",
    };

    #[derive(Deserialize)]
    struct Found {
        hits: List<Project>,
    }
    let query = [
        ("query", args.query),
        ("limit", "100".to_string()),
        ("offset", args.offset.to_string()),
        ("index", index.to_string()),
        ("facets", facets_param),
    ];
    let found: Found = API.get("/v2/search", &query).await?;
    let mods = found.hits.into_iter().map(|hit| Mod {
        version: String::new(),
        autoinstallable: args.filter_on,
        ..hit.into_mod(mod_type)
    });
    Ok(mods.collect())
}

/// Fetches the Modrinth tag list and maps it into selectable search facets for
/// the given content type. Modrinth groups tags by `header` (categories,
/// resolutions, features, performance impact); loader tags are filtered out
/// because the loader is chosen separately.
pub async fn get_categories_modrinth(mod_type: ModType) -> Result<Vec<SearchCategory>> {
    #[derive(Deserialize)]
    struct Tag {
        name: String,
        project_type: String,
        header: String,
    }

    let project_type = mod_type.to_string();
    let tags: List<Tag> = API.get("/v2/tag/category", &[]).await?;
    Ok(tags
        .into_iter()
        .filter(|tag| tag.project_type == project_type && !tag.name.is_empty())
        .map(|tag| SearchCategory {
            name: prettify_slug(&tag.name),
            id: tag.name,
            header: tag.header,
            source: ModSource::Modrinth,
        })
        .collect())
}

/// Turns a Modrinth tag slug (e.g. `game-mechanics`) into a display label
/// (`Game Mechanics`).
fn prettify_slug(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub async fn get_mod_modrinth(args: GetModArgs) -> Result<Mod> {
    let id = check_provider_id(&args.id, false)?;
    let project: Project = API.get(&format!("/v2/project/{id}"), &[]).await?;
    Ok(args.apply_to(project.into_installable_mod()?))
}

pub async fn get_mod_owners_modrinth(id: String) -> Result<Vec<String>> {
    #[derive(Deserialize)]
    struct Member {
        user: User,
    }
    #[derive(Deserialize)]
    struct User {
        username: String,
    }

    let id = check_provider_id(&id, false)?;
    let members: List<Member> = API.get(&format!("/v2/project/{id}/members"), &[]).await?;
    Ok(members
        .into_iter()
        .map(|member| member.user.username)
        .collect())
}

pub async fn get_mod_deps_modrinth(id: String) -> Result<Vec<Mod>> {
    #[derive(Deserialize)]
    struct Dependencies {
        projects: List<Project>,
    }

    let id = check_provider_id(&id, false)?;
    let path = format!("/v2/project/{id}/dependencies");
    let dependencies: Dependencies = API.get(&path, &[]).await?;
    // One of a type Quadrant can't install is left out instead of failing
    // the whole list.
    Ok(dependencies
        .projects
        .into_iter()
        .filter_map(|project| project.into_installable_mod().ok())
        .map(|dependency| Mod {
            modpack: Some(String::new()),
            ..dependency
        })
        .collect())
}

#[derive(Deserialize)]
struct Version {
    project_id: String,
    date_published: DateTime<Utc>,
    files: List<ModrinthFile>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct ModrinthHash {
    pub sha512: String,
    pub sha1: String,
}

#[derive(Deserialize, Debug, Clone)]
pub struct ModrinthFile {
    pub hashes: ModrinthHash,
    pub url: String,
    pub filename: String,
    pub primary: bool,
    pub size: u64,
}

impl From<ModrinthFile> for UniversalModFile {
    fn from(value: ModrinthFile) -> Self {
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

/// Project ids asked for at a time, so the URL stays short enough for servers.
const PROJECTS_PER_REQUEST: usize = 100;

/// Which of `project_ids` anyone can still open. The others were never
/// approved, were withdrawn, or were taken down by the moderators.
async fn public_projects(project_ids: &HashSet<&str>) -> Result<HashSet<String>> {
    #[derive(Deserialize)]
    struct ProjectState {
        id: String,
        status: String,
    }

    let project_ids: Vec<&str> = project_ids.iter().copied().collect();
    let mut public = HashSet::new();
    for ids in project_ids.chunks(PROJECTS_PER_REQUEST) {
        let query = [("ids", serde_json::to_string(ids)?)];
        let projects: List<ProjectState> = API.get("/v2/projects", &query).await?;
        public.extend(
            projects
                .into_iter()
                .filter(|project| {
                    matches!(
                        project.status.as_str(),
                        "approved" | "archived" | "unlisted"
                    )
                })
                .map(|project| project.id),
        );
    }
    Ok(public)
}

pub async fn get_latest_mod_version_modrinth(
    id: String,
    minecraft_version: String,
    mod_loader: ModLoader,
    mod_type: ModType,
) -> Result<Option<ModrinthFile>> {
    let id = check_provider_id(&id, false)?;
    let mut query = vec![("game_versions", format!("[\"{}\"]", minecraft_version))];
    if mod_type == ModType::Mod
        && let Some(loader_slug) = mod_loader.modrinth_slug()
    {
        query.push(("loaders", format!("[\"{}\"]", loader_slug)));
    }
    let versions: List<Version> = API
        .get(&format!("/v2/project/{id}/version"), &query)
        .await?;
    let newest = versions
        .into_iter()
        .min_by_key(|version| std::cmp::Reverse(version.date_published))
        .ok_or(ErrorCode::NoVersion)?;
    let files = newest.files.0;
    let primary = files.iter().find(|file| file.primary);
    Ok(primary.or(files.first()).cloned())
}

pub async fn download_mod_modrinth(
    settings: &impl SettingsStore,
    event_sink: &impl EventSink,
    id: String,
    minecraft_version: String,
    mod_loader: ModLoader,
    mod_type: ModType,
) -> Result<(PathBuf, String)> {
    log::info!("Downloading Modrinth mod {id} for {minecraft_version} ({mod_loader:?})");
    let file = get_latest_mod_version_modrinth(id.clone(), minecraft_version, mod_loader, mod_type)
        .await?
        .ok_or(ErrorCode::NoVersion)?;
    let current_usage = settings.get_i64("modrinthUsage")?.unwrap_or_default();
    settings.set_i64("modrinthUsage", current_usage + 1)?;
    get_file(file.into(), id, event_sink).await
}

/// Looks every jar up in one `POST /v2/version_files` by its SHA-1, and ignores
/// the files of projects that are no longer public.
pub(crate) async fn identify_modpack_modrinth(jars: &[UnknownJar]) -> Result<Vec<IdentifiedMod>> {
    log::info!("Identifying {} file(s) on Modrinth", jars.len());
    let hashes: Vec<&str> = jars.iter().map(|jar| jar.sha1.as_str()).collect();
    let versions: HashMap<String, Version> = API
        .post(
            "/v2/version_files",
            &json!({ "hashes": hashes, "algorithm": "sha1" }),
        )
        .await?;

    let project_ids: HashSet<&str> = versions
        .values()
        .map(|version| version.project_id.as_str())
        .collect();
    let public = public_projects(&project_ids).await?;

    let mut mods = Vec::new();
    for jar in jars {
        let Some(identifier) = versions
            .get(&jar.sha1)
            .filter(|version| public.contains(&version.project_id))
        else {
            continue;
        };
        let Some(file) = identifier
            .files
            .0
            .iter()
            .find(|file| file.hashes.sha1 == jar.sha1)
        else {
            continue;
        };
        mods.push(IdentifiedMod {
            installed_mod: InstalledMod {
                sha512: Some(jar.sha512.clone()),
                ..InstalledMod::minimal(
                    identifier.project_id.clone(),
                    ModSource::Modrinth,
                    file.url.clone(),
                )
            },
            file_name: jar.file_name.clone(),
        });
    }

    Ok(mods)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        mc_mod::http::ProviderServer,
        models::{InstalledModpack, ModLoader},
    };
    use httpmock::prelude::*;
    use tempfile::tempdir;

    fn modrinth_search_args(query: &str) -> SearchModsArgs {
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

    fn modrinth_get_mod_args(id: &str) -> GetModArgs {
        GetModArgs {
            id: id.to_string(),
            downloadable: true,
            show_previous_version: false,
            deletable: false,
            version_target: String::new(),
            mod_loader: ModLoader::Fabric,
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
                mod_loader: ModLoader::Fabric,
                mods: Vec::new(),
            })
            .unwrap(),
        )
        .unwrap();
    }

    fn shown<T: std::fmt::Debug>(result: Result<T>) -> String {
        crate::error::user_facing(result.unwrap_err()).to_string()
    }

    // Modrinth answers 404 for a deleted project with no body at all.
    #[tokio::test]
    async fn what_modrinth_deleted_is_not_found() {
        let server = ProviderServer::start().await;
        server.mock(|_, then| {
            then.status(404);
        });
        let id = || "gone".to_string();
        assert_eq!(
            shown(get_mod_modrinth(modrinth_get_mod_args("gone")).await),
            "errorNotFound"
        );
        assert_eq!(shown(get_mod_owners_modrinth(id()).await), "errorNotFound");
        assert_eq!(shown(get_mod_deps_modrinth(id()).await), "errorNotFound");
    }

    // Its errors are JSON, which once passed for an answer with nothing in it.
    #[tokio::test]
    async fn a_request_modrinth_refuses_is_an_error_and_not_an_answer() {
        let server = ProviderServer::start().await;
        server.mock(|_, then| {
            then.status(429).json_body(json!({
                "error": "ratelimit_error",
                "description": "You are being rate-limited."
            }));
        });
        let id = || "sodium".to_string();
        let latest = get_latest_mod_version_modrinth(
            id(),
            "1.20.1".to_string(),
            ModLoader::Fabric,
            ModType::Mod,
        );
        for shown in [
            shown(get_mod_modrinth(modrinth_get_mod_args("sodium")).await),
            shown(get_mod_owners_modrinth(id()).await),
            shown(get_mod_deps_modrinth(id()).await),
            shown(search_mods_modrinth(modrinth_search_args("sodium")).await),
            shown(get_categories_modrinth(ModType::Mod).await),
            shown(crate::mc_mod::get_versions().await.map(|_| ())),
            shown(latest.await),
        ] {
            assert_eq!(shown, "errorRateLimited");
        }
    }

    #[tokio::test]
    async fn modrinth_out_of_reach_is_a_network_error() {
        let _server = ProviderServer::start().await;
        ProviderServer::answer_from("http://127.0.0.1:1");
        assert_eq!(
            shown(get_mod_modrinth(modrinth_get_mod_args("sodium")).await),
            "errorNetwork"
        );
    }

    #[tokio::test]
    async fn a_hit_modrinth_left_things_out_of_doesnt_cost_the_page() {
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/v2/search");
            then.status(200).json_body(json!({ "hits": [
                { "project_id": 5 },
                {
                    "project_id": "bare",
                    "project_type": "mod",
                    "title": "Bare",
                    "slug": null,
                    "description": null,
                    "icon_url": null,
                    "gallery": null,
                },
                {
                    "project_id": "odd",
                    "project_type": "mod",
                    "title": "Odd",
                    "slug": "odd",
                    "versions": ["1.20.1"],
                    "gallery": [7, "https://example.invalid/screenshot.png"],
                },
            ]}));
        });

        let mods = search_mods_modrinth(modrinth_search_args("odd"))
            .await
            .unwrap();
        let names: Vec<_> = mods.iter().map(|found| found.name.as_str()).collect();
        assert_eq!(names, ["Bare", "Odd"]);
        assert_eq!(mods[0].url, "https://modrinth.com/mod/bare");
        assert_eq!(mods[0].description, "");
        assert_eq!(
            mods[1].thumbnail_urls,
            ["https://example.invalid/screenshot.png"]
        );
        // What a hit calls versions are Minecraft's, not the mod's.
        assert_eq!(mods[1].version, "");
    }

    #[tokio::test]
    async fn get_mod_modrinth_uses_shared_http_cache() {
        let server = ProviderServer::start().await;

        let project = server.mock(|when, then| {
            when.method(GET).path("/v2/project/demo-mod");
            then.status(200)
                .header("cache-control", "public, max-age=300")
                .json_body(json!({
                    "id": "demo",
                    "title": "Demo Mod",
                    "downloads": 42,
                    "versions": ["1.0.0"],
                    "project_type": "mod",
                    "slug": "demo-mod",
                    "description": "cached",
                    "license": { "id": "MIT", "name": "MIT License", "url": null },
                    "icon_url": "https://example.invalid/icon.png",
                    "gallery": [{ "url": "https://example.invalid/screenshot.png" }]
                }));
        });

        let args = modrinth_get_mod_args("demo-mod");
        get_mod_modrinth(args.clone()).await.unwrap();
        get_mod_modrinth(args).await.unwrap();

        project.assert_calls(1);
    }

    #[tokio::test]
    async fn identify_modpack_modrinth_looks_every_jar_up_in_one_request() {
        use sha1::{Digest, Sha1};

        let server = ProviderServer::start().await;

        let temp_dir = tempdir().unwrap();
        let mc_folder = temp_dir.path().join(".minecraft");
        let modpack_dir = mc_folder.join("modpacks").join("alpha");
        setup_modpack(&mc_folder, "alpha");

        let sha1 = |bytes: &[u8]| hex::encode(Sha1::digest(bytes));
        let (known, other) = (sha1(b"modrinth-jar"), sha1(b"other-jar"));
        let (pulled, deleted) = (sha1(b"pulled-jar"), sha1(b"deleted-jar"));
        std::fs::write(modpack_dir.join("pulled.jar"), b"pulled-jar").unwrap();
        std::fs::write(modpack_dir.join("deleted.jar"), b"deleted-jar").unwrap();
        std::fs::write(modpack_dir.join("unknown.jar"), b"modrinth-jar").unwrap();
        std::fs::write(modpack_dir.join("other.jar"), b"other-jar").unwrap();
        std::fs::write(modpack_dir.join("notes.txt"), b"not a jar").unwrap();

        let version_of = |sha1: &str, project: &str| {
            json!({
                "files": [{
                    "hashes": { "sha512": "unused", "sha1": sha1 },
                    "url": "https://cdn.modrinth.com/data/gone/versions/1/gone.jar",
                    "filename": "gone.jar",
                    "primary": true,
                    "size": 12
                }],
                "project_id": project,
                "date_published": "2024-01-01T00:00:00Z"
            })
        };
        let project_lookup = server.mock(|when, then| {
            when.method(GET).path("/v2/projects");
            then.status(200).json_body(json!([
                { "id": "demo-project", "status": "approved" },
                { "id": "pulled-project", "status": "withheld" }
            ]));
        });
        let version_lookup = server.mock(|when, then| {
            when.method(POST)
                .path("/v2/version_files")
                .json_body_includes(json!({ "algorithm": "sha1" }).to_string());
            then.status(200).json_body(json!({
                known.clone(): {
                    "files": [{
                        "hashes": { "sha512": "unused", "sha1": known },
                        "url": "https://cdn.modrinth.com/data/demo/versions/1/unknown.jar",
                        "filename": "unknown.jar",
                        "primary": true,
                        "size": 12
                    }],
                    "project_id": "demo-project",
                    "date_published": "2024-01-01T00:00:00Z"
                },
                pulled.clone(): version_of(&pulled, "pulled-project"),
                deleted.clone(): version_of(&deleted, "deleted-project")
            }));
        });

        let jars = super::super::unknown_jars(&mc_folder, "alpha")
            .await
            .unwrap();
        assert_eq!(jars.len(), 4);
        assert!(jars.iter().any(|jar| jar.sha1 == other));
        let identified = identify_modpack_modrinth(&jars).await.unwrap();

        version_lookup.assert_calls(1);
        project_lookup.assert_calls(1);
        assert_eq!(identified.len(), 1);
        assert_eq!(identified[0].file_name, "unknown.jar");
        assert_eq!(identified[0].installed_mod.id, "demo-project");
        assert_eq!(
            identified[0].installed_mod.sha512.as_deref(),
            Some(super::super::sha512_hex(b"modrinth-jar").as_str())
        );
    }

    #[tokio::test]
    async fn get_mod_deps_modrinth_reads_projects_from_one_response() {
        let server = ProviderServer::start().await;
        let dependencies = server.mock(|when, then| {
            when.method(GET).path("/v2/project/root/dependencies");
            then.status(200).json_body(json!({
                "projects": [
                    { "id": "lib", "title": "Lib", "slug": "lib", "project_type": "mod" },
                    { "id": "pack", "title": "Pack", "slug": "pack", "project_type": "modpack" }
                ],
                "versions": []
            }));
        });
        let project_lookup = server.mock(|when, then| {
            when.method(GET).path_includes("/v2/project/lib");
            then.status(500);
        });

        let deps = get_mod_deps_modrinth("root".to_string()).await.unwrap();

        dependencies.assert_calls(1);
        project_lookup.assert_calls(0);
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].id, "lib");
        assert_eq!(deps[0].name, "Lib");
        assert!(deps[0].downloadable);
    }

    #[tokio::test]
    async fn search_mods_modrinth_serializes_query_and_facets() {
        let server = ProviderServer::start().await;

        let search = server.mock(|when, then| {
            when.method(GET)
                .path("/v2/search")
                .query_param("query", "sodium")
                .query_param("limit", "100")
                .query_param("offset", "20")
                .query_param("index", "downloads")
                .query_param(
                    "facets",
                    concat!(
                        "[[\"project_type:mod\"],[\"versions:1.20.1\"],",
                        "[\"categories:fabric\"],",
                        "[\"categories:optimization\",\"categories:utility\"],",
                        "[\"open_source:true\"]]"
                    ),
                );
            then.status(200).json_body(json!({
                "hits": [{
                    "title": "Sodium",
                    "project_id": "AANobbMI",
                    "project_type": "mod",
                    "downloads": 1000,
                    "date_modified": "2024-01-01T00:00:00Z",
                    "slug": "sodium",
                    "description": "fast",
                    "license": "LGPL-3.0",
                    "icon_url": "https://example.invalid/icon.png",
                    "gallery": ["https://example.invalid/screenshot.png"]
                }]
            }));
        });

        let mut args = modrinth_search_args("sodium");
        args.game_version = "1.20.1".to_string();
        args.mod_loader = "Fabric".to_string();
        args.categories = vec!["optimization".to_string(), "utility".to_string()];
        args.open_source = true;
        args.sort_by = "downloads".to_string();
        args.offset = 20;

        let mods = search_mods_modrinth(args).await.unwrap();
        search.assert();

        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].name, "Sodium");
        assert_eq!(mods[0].id, "AANobbMI");
        assert_eq!(mods[0].slug, "sodium");
        assert_eq!(mods[0].source, ModSource::Modrinth);
        assert_eq!(mods[0].download_count, 1000);
        assert_eq!(
            mods[0].thumbnail_urls,
            vec!["https://example.invalid/screenshot.png".to_string()]
        );
    }

    #[tokio::test]
    async fn search_mods_modrinth_errors_on_http_error_status() {
        let server = ProviderServer::start().await;

        let _mock = server.mock(|when, then| {
            when.method(GET).path("/v2/search");
            then.status(500).body("search backend exploded");
        });

        let error = search_mods_modrinth(modrinth_search_args("broken"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("500"));
    }

    #[tokio::test]
    async fn search_mods_modrinth_errors_on_malformed_json() {
        let server = ProviderServer::start().await;

        let _mock = server.mock(|when, then| {
            when.method(GET).path("/v2/search");
            then.status(200)
                .header("content-type", "application/json")
                .body("{not-json");
        });

        search_mods_modrinth(modrinth_search_args("malformed"))
            .await
            .unwrap_err();
    }

    #[tokio::test]
    async fn get_latest_mod_version_modrinth_prefers_newest_primary_file() {
        let server = ProviderServer::start().await;

        let versions = server.mock(|when, then| {
            when.method(GET)
                .path("/v2/project/demo-mod/version")
                .query_param("game_versions", "[\"1.20.1\"]")
                .query_param("loaders", "[\"fabric\"]");
            then.status(200).json_body(json!([
                {
                    "project_id": "demo",
                    "date_published": "2024-01-01T00:00:00Z",
                    "files": [{
                        "hashes": { "sha512": "unused", "sha1": "old" },
                        "url": "https://example.invalid/old.jar",
                        "filename": "old.jar",
                        "primary": true,
                        "size": 1
                    }]
                },
                {
                    "project_id": "demo",
                    "date_published": "2024-06-01T00:00:00Z",
                    "files": [
                        {
                            "hashes": { "sha512": "unused", "sha1": "extra" },
                            "url": "https://example.invalid/extra.jar",
                            "filename": "extra.jar",
                            "primary": false,
                            "size": 2
                        },
                        {
                            "hashes": { "sha512": "unused", "sha1": "new" },
                            "url": "https://example.invalid/new.jar",
                            "filename": "new.jar",
                            "primary": true,
                            "size": 3
                        }
                    ]
                }
            ]));
        });

        let file = get_latest_mod_version_modrinth(
            "demo-mod".to_string(),
            "1.20.1".to_string(),
            ModLoader::Fabric,
            ModType::Mod,
        )
        .await
        .unwrap()
        .unwrap();

        versions.assert();
        assert_eq!(file.filename, "new.jar");
        assert_eq!(file.hashes.sha1, "new");
    }

    #[tokio::test]
    async fn get_latest_mod_version_modrinth_errors_when_no_versions() {
        let server = ProviderServer::start().await;

        let _mock = server.mock(|when, then| {
            when.method(GET).path("/v2/project/empty-mod/version");
            then.status(200).json_body(json!([]));
        });

        let error = get_latest_mod_version_modrinth(
            "empty-mod".to_string(),
            "1.20.1".to_string(),
            ModLoader::Fabric,
            ModType::Mod,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("noVersion"));
    }

    #[tokio::test]
    async fn get_categories_modrinth_maps_and_filters_tags() {
        let server = ProviderServer::start().await;

        let _mock = server.mock(|when, then| {
            when.method(GET).path("/v2/tag/category");
            then.status(200).json_body(json!([
                { "name": "game-mechanics", "project_type": "mod", "header": "categories" },
                { "name": "optimization", "project_type": "mod", "header": "categories" },
                { "name": "32x", "project_type": "resourcepack", "header": "resolutions" },
                { "name": "", "project_type": "mod", "header": "categories" }
            ]));
        });

        let categories = get_categories_modrinth(ModType::Mod).await.unwrap();

        assert_eq!(categories.len(), 2);
        assert_eq!(categories[0].id, "game-mechanics");
        assert_eq!(categories[0].name, "Game Mechanics");
        assert_eq!(categories[0].header, "categories");
        assert_eq!(categories[0].source, ModSource::Modrinth);
        assert_eq!(categories[1].id, "optimization");
        assert_eq!(categories[1].name, "Optimization");
        assert_eq!(categories[1].header, "categories");
    }
}
