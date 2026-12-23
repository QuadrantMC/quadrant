use quadrant_host::QuadrantHost;
use tauri::{AppHandle, Manager};

use crate::{command_error, modpacks::general::LocalModpack};

pub use quadrant_core::account::quadrant_sync::{ModpackOwner, SyncedModpack};

host_commands! {
    delete_synced_modpack(modpack_id: String) -> ();
    sync_modpack(modpack: LocalModpack, overwrite: bool) -> ();
    answer_invite(modpack_id: String, notification_id: String, answer: bool) -> ();
}

account_commands! {
    kick_member(modpack_id: String, username: String) -> ();
}

#[tauri::command]
pub async fn get_synced_modpacks(
    show_owners: bool,
    modpack_id: Option<String>,
    app: AppHandle,
) -> Result<Vec<SyncedModpack>, tauri::Error> {
    app.state::<QuadrantHost>()
        .account()
        .get_synced_modpacks(show_owners, modpack_id.as_deref())
        .await
        .map_err(command_error)
}

#[tauri::command]
pub async fn invite_member(
    modpack_id: String,
    username: String,
    admin: bool,
    app: AppHandle,
) -> Result<(), tauri::Error> {
    app.state::<QuadrantHost>()
        .account()
        .invite_member(&modpack_id, &username, admin)
        .await
        .map_err(command_error)
}
