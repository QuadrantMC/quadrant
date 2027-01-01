//! What has to be ready before a window opens, whoever drives it: the host on
//! its data folder, and the globals and listeners the views rely on.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow};
use gpui::App;
use quadrant_core::settings::{CHANNEL, Values};
use quadrant_host::{
    DISCORD_APPLICATION_ID, QuadrantHost, QuadrantHostOptions, single_instance, updates,
};

use crate::{
    APP_IDENTIFIER, app,
    args::{Args, Relaunch},
    assistants::AssistantSetup,
    autostart::Autostart,
    backend::Backend,
    color_theme::{self, Themes},
    events,
    minecraft_versions::MinecraftVersions,
    notifications,
    prefs::Prefs,
    remote_images,
    route::Route,
    snackbar, social, theme,
};

/// The host with everything read from it before the window opens.
pub struct Services {
    pub backend: Backend,
    /// The page last picked in the rail.
    pub last_page: Route,
    prefs: Prefs,
    themes: Themes,
    /// The login item for this data folder, if the platform has one.
    autostart: Option<Autostart>,
    /// The AI assistants of the user, if this run is the user's.
    assistants: Option<AssistantSetup>,
}

impl Services {
    /// Starts the host on `args`' folders and brings its older settings up to
    /// date.
    pub fn start(args: &Args) -> Result<Self> {
        let host = build_host(
            args.data_dir.clone(),
            args.mc_folder.clone(),
            args.api_url.clone(),
            credentials(args),
        )?;
        // Not the links: a sign-in link carries its code.
        log::debug!(
            "Quadrant {} started with data folder {:?}, Minecraft folder {:?}, {:?}, {} link(s)",
            env!("CARGO_PKG_VERSION"),
            args.data_dir,
            args.mc_folder,
            args.mode,
            args.urls.len()
        );
        if let Err(error) = migrate_legacy_channel(&host) {
            log::warn!("Couldn't move the old update channel setting: {error:#}");
        }
        if let Err(error) = updates::rename_retired_channel(&host) {
            log::warn!("Couldn't move the update channel to preview: {error}");
        }
        Ok(Self {
            autostart: login_item(args)
                .inspect_err(|error| log::warn!("No launch at login: {error:#}"))
                .ok(),
            assistants: AssistantSetup::of_run(args),
            ..Self::new(host)?
        })
    }

    /// `host` as it is, without a login item or assistants.
    pub fn new(host: QuadrantHost) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .context("failed to start the async runtime")?;
        Ok(Self {
            last_page: app::last_page(&host),
            prefs: Prefs::read(&host),
            themes: Themes::scan(&color_theme::folder(&host.options().data_dir)),
            backend: Backend::new(host, runtime),
            autostart: None,
            assistants: None,
        })
    }

    /// Hands the services to `cx`. Views may be built from here on.
    pub fn install(self, cx: &mut App) {
        gpui_component::init(cx);
        theme::install(cx);
        remote_images::install(cx);
        cx.set_global(self.backend);
        if let Some(autostart) = self.autostart {
            cx.set_global(autostart);
        }
        if let Some(assistants) = self.assistants {
            cx.set_global(assistants);
        }
        cx.set_global(self.themes);
        events::install(cx);
        social::person::install(cx);
        self.prefs.install(cx);
        app::bind_zoom_keys(cx);
        snackbar::install(cx);
        notifications::install(cx);
        // The process ends only once the copies do, and a world of friends should
        // hear of it at once.
        #[cfg(feature = "launcher")]
        cx.on_app_quit(|cx| {
            let backend = Backend::global(cx);
            backend.give_up_copies();
            // Here, since gpui gives what it gets back too little time.
            backend.stop_playing_together();
            async {}
        })
        .detach();
    }
}

/// The login item of the run's data folder.
fn login_item(args: &Args) -> Result<Autostart> {
    let sandbox = args.data_dir.as_deref().map(single_instance::key);
    let item = Autostart::new(sandbox.as_deref(), &args.relaunch(Relaunch::Login))?;
    // Only an installed build rewrites the real one; a debug build would
    // point it into `target/`.
    if !cfg!(debug_assertions) && args.is_real() {
        item.refresh();
    }
    Ok(item)
}

/// The OS keyring service the Quadrant ID sign-in is kept under. The default
/// data folder shares the Tauri app's sign-in; any other data folder gets
/// one of its own, so a sandbox never acts as the user's real account.
fn keyring_service(custom_data_dir: Option<&Path>) -> Option<String> {
    custom_data_dir.map(|dir| format!("{APP_IDENTIFIER}@{}", dir.display()))
}

/// The Quadrant ID client and API key baked in at build time, or none at all
/// while screenshot or perf mode drives the window: it must never sign in,
/// sync or share for real.
fn credentials(args: &Args) -> [&'static str; 3] {
    if !args.interactive() {
        return ["", "", ""];
    }
    [
        option_env!("QUADRANT_OAUTH2_CLIENT_ID").unwrap_or_default(),
        option_env!("QUADRANT_OAUTH2_CLIENT_SECRET").unwrap_or_default(),
        option_env!("QUADRANT_API_KEY").unwrap_or_default(),
    ]
}

/// Whether startup reports usage (the host sends nothing unless data collection
/// is on): never from a test run or a build without the API key.
fn reports_usage(args: &Args) -> bool {
    args.is_real() && !args.background && !credentials(args)[2].is_empty()
}

/// Starts what runs in the background from launch: the usage report, the list
/// of Minecraft versions, the mods' file hash backfill and the mod cache's
/// pruning.
pub fn start_background_jobs(args: &Args, cx: &mut App) {
    #[cfg(feature = "launcher")]
    crate::fonts::find_log_font(cx);
    MinecraftVersions::refresh(cx);
    let backend = Backend::global(cx);
    if reports_usage(args) {
        backend.run_logged(cx, "send the usage report", |host| async move {
            host.send_telemetry().await
        });
    }
    // As with the login item, a debug build would point them into `target/`.
    if !cfg!(debug_assertions)
        && let Some(AssistantSetup(assistants)) = AssistantSetup::global(cx).cloned()
    {
        backend.run_logged(cx, "look after the AI assistants", |_| async move {
            assistants.repair();
            Ok(())
        });
    }
    backend.run_logged(cx, "record the mods' file hashes", |host| async move {
        let hashed = host.backfill_mod_hashes().await?;
        if hashed > 0 {
            log::info!("Recorded the file hash of {hashed} mod(s)");
        }
        Ok(())
    });
    if args.is_real() {
        backend.run_logged(cx, "prune the mod cache", |host| async move {
            host.prune_mod_cache().await
        });
    }
}

/// The API's User-Agent. The API takes usage reports only from agents naming
/// usequadrant.dev.
fn user_agent() -> String {
    format!(
        "QuadrantMC/quadrant/v{} (usequadrant.dev) (QUADRANT NATIVE/GPUI)",
        env!("CARGO_PKG_VERSION")
    )
}

/// The data folder in use: `--data-dir`, else the one shared with the Tauri
/// app.
pub fn data_folder(custom: Option<&Path>) -> Result<PathBuf> {
    match custom {
        Some(dir) => Ok(std::path::absolute(dir)?),
        None => Ok(dirs::data_dir()
            .ok_or_else(|| anyhow!("no data folder on this system; pass --data-dir"))?
            .join(APP_IDENTIFIER)),
    }
}

pub fn build_host(
    data_dir: Option<PathBuf>,
    mc_folder: Option<PathBuf>,
    api_url: Option<String>,
    credentials: [&str; 3],
) -> Result<QuadrantHost> {
    QuadrantHost::new(host_options(data_dir, mc_folder, api_url, credentials)?)
}

pub fn host_options(
    data_dir: Option<PathBuf>,
    mc_folder: Option<PathBuf>,
    api_url: Option<String>,
    [client_id, client_secret, api_key]: [&str; 3],
) -> Result<QuadrantHostOptions> {
    let keyring_service = keyring_service(data_dir.as_deref());
    let data_dir = match data_dir {
        Some(data_dir) => data_dir,
        None => data_folder(None)?,
    };
    let mut options = QuadrantHostOptions::new(data_dir, client_id, client_secret, api_key);
    // The host persists this as the `mcFolder` setting in the data folder.
    options.mc_folder = mc_folder;
    options.api_base_url = api_url;
    options.discord_application_id = Some(DISCORD_APPLICATION_ID.to_string());
    // The host's defaults name its own crate's version; telemetry, the API's
    // User-Agent and the manifests the app writes name this app's.
    options.app_version = env!("CARGO_PKG_VERSION").to_string();
    options.user_agent = user_agent();
    if let Some(service) = keyring_service {
        options.keyring_service_name = service;
    }
    Ok(options)
}

/// The update channel used to live in its own `updateConfig.json`. The
/// Tauri app folds it into the config on startup; an install that goes
/// from an old Quadrant straight to this app needs the same.
fn migrate_legacy_channel(host: &QuadrantHost) -> Result<()> {
    if host.config_values()?.contains_key(CHANNEL.key) {
        return Ok(());
    }
    let legacy = host.options().data_dir.join("updateConfig.json");
    let Ok(contents) = std::fs::read_to_string(&legacy) else {
        return Ok(());
    };
    let Ok(legacy) = serde_json::from_str::<Values>(&contents) else {
        return Ok(());
    };
    host.change_settings(|values| CHANNEL.write(values, CHANNEL.read(&legacy)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Mode;

    fn host(dir: &Path) -> QuadrantHost {
        let (data, mc) = (dir.join("data"), dir.join("mc"));
        build_host(Some(data), Some(mc), None, ["", "", ""]).unwrap()
    }

    #[test]
    fn the_host_names_this_apps_version() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(host.options().app_version, version);
        assert!(
            host.options()
                .user_agent
                .contains(&format!("/v{version} (usequadrant.dev)"))
        );
    }

    #[test]
    fn a_custom_data_folder_keeps_its_own_sign_in() {
        assert_eq!(keyring_service(None), None);
        let sandbox = keyring_service(Some(Path::new("sandbox"))).unwrap();
        assert_ne!(sandbox, quadrant_core::account::KEYRING_SERVICE);
        assert_ne!(Some(sandbox), keyring_service(Some(Path::new("other"))));
    }

    #[test]
    fn only_a_real_interactive_run_reports_usage() {
        let real = Args::default();
        let has_key = !credentials(&real)[2].is_empty();
        assert_eq!(reports_usage(&real), has_key);
        let background = Args {
            background: true,
            ..Args::default()
        };
        assert!(!reports_usage(&background));
        let sandbox = Args {
            data_dir: Some("sandbox".into()),
            ..Args::default()
        };
        assert!(!reports_usage(&sandbox));
        let screenshot = Args {
            mode: Mode::Screenshot("shots".into()),
            ..Args::default()
        };
        assert!(!reports_usage(&screenshot));
    }

    #[test]
    fn screenshots_run_without_credentials() {
        let screenshot = Args {
            mode: Mode::Screenshot("shots".into()),
            ..Args::default()
        };
        assert_eq!(credentials(&screenshot), ["", "", ""]);
    }

    #[test]
    fn the_legacy_channel_moves_into_the_config_once() {
        let temp = tempfile::tempdir().unwrap();
        let host = host(temp.path());
        let channel = || host.get_config_value("channel").unwrap();

        migrate_legacy_channel(&host).unwrap();
        assert_eq!(channel(), None, "no legacy file, nothing to move");

        let legacy = temp.path().join("data").join("updateConfig.json");
        std::fs::write(&legacy, r#"{"channel":"preview"}"#).unwrap();
        migrate_legacy_channel(&host).unwrap();
        assert_eq!(channel(), Some("preview".into()));

        std::fs::write(&legacy, r#"{"channel":"stable"}"#).unwrap();
        migrate_legacy_channel(&host).unwrap();
        assert_eq!(channel(), Some("preview".into()), "a set channel wins");
    }
}
