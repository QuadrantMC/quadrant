use quadrant_core::models::ModLoader;

use crate::command_error;

pub use quadrant_core::mc_mod::{
    GetModArgs, GlobalSearchModsArgs, IdentifiedMod, MinecraftVersion, Mod, ModType,
    SearchCategory, UniversalModFile,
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

#[tauri::command]
pub async fn search_mods(args: GlobalSearchModsArgs) -> Result<Vec<Mod>, tauri::Error> {
    quadrant_core::mc_mod::search_mods(args)
        .await
        .map_err(command_error)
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
