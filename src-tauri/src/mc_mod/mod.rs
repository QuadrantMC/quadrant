use quadrant_core::{
    error::ErrorCode,
    mc_mod::{FileChoice, ProjectRef, SearchQuery, SortBy},
    models::ModLoader,
    pack_dir::PackDir,
    settings,
};
use quadrant_host::QuadrantHost;
use serde::Deserialize;
use tauri::Manager;

use crate::command_error;

pub use card::{GetModArgs, Mod};
pub use quadrant_core::{mc_mod::{IdentifiedMod, MinecraftVersion, SearchCategory, UniversalModFile}, models::ModType};
pub use quadrant_core::models::{InstalledMod, ModSource};

mod card;
pub mod content;
#[cfg(feature = "curseforge")]
pub mod curseforge;
pub mod modrinth;

host_commands! {
    identify_modpack(modpack: String) -> Vec<IdentifiedMod>;
}

#[tauri::command]
pub async fn install_mod(
    id: String,
    minecraft_version: String,
    mod_loader: ModLoader,
    source: ModSource,
    modpack: Option<String>,
    mod_type: ModType,
    file_id: Option<String>,
    content_location: Option<String>,
    app: tauri::AppHandle,
) -> Result<(), tauri::Error> {
    let file = match file_id {
        Some(file_id) => FileChoice::Exact(file_id),
        None => FileChoice::Newest {
            minecraft: minecraft_version,
            loader: mod_loader,
        },
    };
    let provider = source.provider().map_err(command_error)?;
    app.state::<QuadrantHost>()
        .install(
            &ProjectRef { provider, id },
            file,
            mod_type,
            modpack.as_deref(),
            content_location.as_deref(),
        )
        .await
        .map_err(command_error)
}

#[tauri::command]
pub async fn install_remote_file(
    file: UniversalModFile,
    mod_type: ModType,
    modpack: Option<String>,
    source: ModSource,
    id: String,
    app: tauri::AppHandle,
) -> Result<(), tauri::Error> {
    let provider = source.provider().map_err(command_error)?;
    app.state::<QuadrantHost>()
        .install(
            &ProjectRef { provider, id },
            FileChoice::Resolved(file),
            mod_type,
            modpack.as_deref(),
            None,
        )
        .await
        .map_err(command_error)
}

#[tauri::command]
pub async fn check_mod_updates(
    mod_to_update: Mod,
    minecraft_version: String,
    mod_loader: ModLoader,
    modpack_name: String,
    app: tauri::AppHandle,
) -> Result<Option<Mod>, tauri::Error> {
    let host = app.state::<QuadrantHost>().inner().clone();
    updated(
        &host,
        mod_to_update,
        minecraft_version,
        mod_loader,
        modpack_name,
    )
    .await
    .map_err(command_error)
}

async fn updated(
    host: &QuadrantHost,
    card: Mod,
    minecraft_version: String,
    mod_loader: ModLoader,
    modpack_name: String,
) -> quadrant_core::Result<Option<Mod>> {
    let manifest = PackDir::open(&host.get_minecraft_folder()?, &modpack_name)?.manifest()?;
    let installed = manifest
        .iter()
        .flat_map(|manifest| &manifest.mods)
        .find(|entry| entry.id == card.project.id)
        .map(|entry| entry.download_url.as_str());
    let show_unupgradeable = host.setting(&settings::SHOW_UNUPGRADEABLE_MODS)?;
    let project = &card.project;
    let newest = match project.source.provider() {
        Ok(provider) => {
            provider
                .latest_file(
                    &project.id,
                    minecraft_version,
                    mod_loader,
                    project.mod_type,
                )
                .await?
        }
        Err(ErrorCode::CurseforgeDisabled) => return Ok(None),
        Err(_) => None,
    };
    Ok(card.updated(newest, installed, show_unupgradeable))
}

#[tauri::command]
pub fn get_user_url(username: String, source: ModSource) -> String {
    match source.site() {
        Some(site) => site.user_url(&username),
        None => String::new(),
    }
}

#[tauri::command]
pub async fn get_versions() -> Result<Vec<MinecraftVersion>, tauri::Error> {
    quadrant_core::mc_mod::get_versions()
        .await
        .map_err(command_error)
}

/// The search the page asks for, in its own words.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSearchModsArgs {
    /// Source provider to query.
    pub source: ModSource,
    /// Free-text search query.
    pub query: String,
    /// Requested content type.
    pub mod_type: String,
    /// Whether results should be treated as auto-installable into the current
    /// modpack context (mirrors the "match current modpack" toggle).
    #[serde(default)]
    pub filter_on: bool,
    /// Explicit Minecraft version to filter on. Empty or `"any"` disables it.
    #[serde(default)]
    pub game_version: String,
    /// Explicit mod loader to filter on. Empty/`Unknown` disables it.
    #[serde(default)]
    pub mod_loader: String,
    /// Provider-specific category identifiers (CurseForge numeric ids as
    /// strings, or Modrinth tag slugs). Matched as OR.
    #[serde(default)]
    pub categories: Vec<String>,
    /// Restrict to open-source projects (Modrinth only).
    #[serde(default)]
    pub open_source: bool,
    /// Sort key: `relevance` | `downloads` | `name` | `updated`.
    #[serde(default)]
    pub sort_by: String,
    /// Zero-based offset into the provider's result set, for pagination /
    /// "search further". `0` returns the first page.
    #[serde(default)]
    pub offset: u32,
}

impl From<GlobalSearchModsArgs> for SearchQuery {
    fn from(args: GlobalSearchModsArgs) -> Self {
        Self {
            text: args.query,
            mod_type: args.mod_type.into(),
            minecraft_version: Some(args.game_version)
                .filter(|version| !version.is_empty() && version != "any"),
            mod_loader: Some(ModLoader::from(args.mod_loader))
                .filter(|loader| *loader != ModLoader::Unknown),
            categories: args.categories,
            open_source: args.open_source,
            sort: match args.sort_by.as_str() {
                "downloads" => SortBy::Downloads,
                "updated" => SortBy::Updated,
                "name" => SortBy::Name,
                _ => SortBy::Relevance,
            },
            offset: args.offset,
        }
    }
}

#[tauri::command]
pub async fn search_mods(args: GlobalSearchModsArgs) -> Result<Vec<Mod>, tauri::Error> {
    let Ok(provider) = args.source.provider() else {
        return Ok(Vec::new());
    };
    let suits = args.filter_on;
    let found = provider.search(args.into()).await.map_err(command_error)?;
    Ok(found
        .into_iter()
        .map(|project| Mod::found(project, suits))
        .collect())
}

#[tauri::command]
pub async fn get_categories(
    source: ModSource,
    mod_type: String,
) -> Result<Vec<SearchCategory>, tauri::Error> {
    match source.provider() {
        Ok(provider) => provider
            .categories(ModType::from(mod_type))
            .await
            .map_err(command_error),
        Err(_) => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_pages_words_become_a_query() {
        let args = |args| serde_json::from_value::<GlobalSearchModsArgs>(args).unwrap();
        let full = args(serde_json::json!({
            "source": "ModSource.curseForge",
            "query": "jei",
            "modType": "Shader",
            "filterOn": true,
            "gameVersion": "1.20.1",
            "modLoader": "NeoForge",
            "categories": ["423"],
            "openSource": true,
            "sortBy": "updated",
            "offset": 50,
        }));
        assert!(full.filter_on);
        let full = SearchQuery::from(full);
        assert_eq!(full.text, "jei");
        assert_eq!(full.mod_type, ModType::ShaderPack);
        assert_eq!(full.minecraft_version.as_deref(), Some("1.20.1"));
        assert_eq!(full.mod_loader, Some(ModLoader::NeoForge));
        assert_eq!(full.categories, ["423"]);
        assert!(full.open_source);
        assert_eq!((full.sort, full.offset), (SortBy::Updated, 50));

        for unset in ["", "any"] {
            let bare = SearchQuery::from(args(serde_json::json!({
                "source": "ModSource.modRinth",
                "query": "",
                "modType": "Mod",
                "gameVersion": unset,
                "modLoader": "",
            })));
            assert_eq!((bare.minecraft_version, bare.mod_loader), (None, None));
            assert_eq!(bare.sort, SortBy::Relevance);
        }
    }
}
