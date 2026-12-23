use quadrant_core::{
    mc_mod::{SearchQuery, SortBy},
    models::ModLoader,
};
use serde::Deserialize;

use crate::command_error;

pub use quadrant_core::mc_mod::{
    GetModArgs, IdentifiedMod, MinecraftVersion, Mod, ModType, SearchCategory, UniversalModFile,
};
pub use quadrant_core::models::{InstalledMod, ModSource};

pub mod content;
#[cfg(feature = "curseforge")]
pub mod curseforge;
pub mod modrinth;

host_commands! {
    check_mod_updates(
        mod_to_update: Mod,
        minecraft_version: String,
        mod_loader: ModLoader,
        modpack_name: String,
    ) -> Option<Mod>;
    install_mod(
        id: String,
        minecraft_version: String,
        mod_loader: ModLoader,
        source: ModSource,
        modpack: Option<String>,
        mod_type: ModType,
        file_id: Option<String>,
        content_location: Option<String>,
    ) -> ();
    install_remote_file(
        file: UniversalModFile,
        mod_type: ModType,
        modpack: Option<String>,
        source: ModSource,
        id: String,
    ) -> ();
    identify_modpack(modpack: String) -> Vec<IdentifiedMod>;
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
            installable: args.filter_on,
        }
    }
}

#[tauri::command]
pub async fn search_mods(args: GlobalSearchModsArgs) -> Result<Vec<Mod>, tauri::Error> {
    match args.source.provider() {
        Ok(provider) => provider.search(args.into()).await.map_err(command_error),
        Err(_) => Ok(Vec::new()),
    }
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
        let query = |args| -> SearchQuery {
            serde_json::from_value::<GlobalSearchModsArgs>(args)
                .unwrap()
                .into()
        };
        let full = query(serde_json::json!({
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
        assert_eq!(full.text, "jei");
        assert_eq!(full.mod_type, ModType::ShaderPack);
        assert_eq!(full.minecraft_version.as_deref(), Some("1.20.1"));
        assert_eq!(full.mod_loader, Some(ModLoader::NeoForge));
        assert_eq!(full.categories, ["423"]);
        assert!(full.open_source && full.installable);
        assert_eq!((full.sort, full.offset), (SortBy::Updated, 50));

        for unset in ["", "any"] {
            let bare = query(serde_json::json!({
                "source": "ModSource.modRinth",
                "query": "",
                "modType": "Mod",
                "gameVersion": unset,
                "modLoader": "",
            }));
            assert_eq!((bare.minecraft_version, bare.mod_loader), (None, None));
            assert_eq!(bare.sort, SortBy::Relevance);
        }
    }
}
