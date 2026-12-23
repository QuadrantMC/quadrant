/// `host_commands!` for what the host leaves to its account client.
macro_rules! account_commands {
    ($($name:ident($($arg:ident: String),*) -> $ret:ty;)*) => {$(
        #[tauri::command]
        pub async fn $name($($arg: String,)* app: tauri::AppHandle) -> Result<$ret, tauri::Error> {
            tauri::Manager::state::<quadrant_host::QuadrantHost>(&app)
                .account()
                .$name($(&$arg),*)
                .await
                .map_err($crate::command_error)
        }
    )*};
}

pub mod id;
pub mod mod_uploads;
pub mod quadrant_settings_sync;
pub mod quadrant_share;
pub mod quadrant_sync;

host_commands! {
    clear_account_token() -> ();
}
