use quadrant_core::providers::Provider;

use crate::{
    command_error,
    mc_mod::{GetModArgs, Mod},
};

#[tauri::command]
pub async fn get_mod_modrinth(args: GetModArgs) -> Result<Mod, tauri::Error> {
    let found = Provider::Modrinth.project(&args.id).await;
    let project = found.map_err(command_error)?;
    Ok(Mod::looked_up(project, args))
}

#[tauri::command]
pub async fn get_mod_owners_modrinth(id: String) -> Result<Vec<String>, tauri::Error> {
    let owners = Provider::Modrinth.owners(&id).await;
    owners.map_err(command_error)
}

#[tauri::command]
pub async fn get_mod_deps_modrinth(id: String) -> Result<Vec<Mod>, tauri::Error> {
    let dependencies = Provider::Modrinth.dependencies(&id).await;
    let dependencies = dependencies.map_err(command_error)?;
    Ok(dependencies.into_iter().map(Mod::dependency).collect())
}
