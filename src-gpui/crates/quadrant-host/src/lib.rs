use std::{
    collections::HashMap,
    convert::Infallible,
    fmt, fs,
    path::PathBuf,
    sync::{Arc, Once},
    time::Duration,
};

#[cfg(test)]
mod account_tests;
pub mod app_paths;
mod config_store;
mod content;
mod events;
mod keyring;
mod modpacks;
mod pack_pushes;
mod pack_updates;
mod prism;
pub mod sign_in;
#[cfg(feature = "single-instance")]
pub mod single_instance;
#[cfg(test)]
mod testing;
pub mod updates;

use anyhow::anyhow;
use futures::StreamExt;
use quadrant_core::{
    Result,
    account::{
        KEYRING_SERVICE,
        client::{AccountClient, AppCredentials},
        id::{Notification, NotificationCursor, NotificationWsFrame},
        mod_uploads::{UnknownModFiles, UploadOutcome, list_unknown_mods},
        quadrant_settings_sync::SettingsPull,
        quadrant_share::QuadrantShareSubmissionResponse,
        quadrant_sync::CloudLink,
    },
    content::ContentLocation,
    error::is_signed_out,
    events::HostEvent,
    mc_mod::{
        IdentifiedMod, Mod, ModType, UniversalModFile, check_mod_updates, get_user_agent,
        identify_modpack, install_mod, install_remote_file,
    },
    models::{InstalledMod, InstalledModpack, LocalModpack, ModLoader, ModSource},
    modpacks::{
        FREE_MODPACK, PackChange, Replaced, apply_modpack, backfill_mod_hashes, create_modpack,
        delete_mod, delete_modpack, export_modpack_to, get_modpacks, install_modpack,
        install_synced_modpack, register_mod, replaced_by_install, set_modpack_sync_date,
        update_modpack,
    },
    pack_dir::PackDir,
    ports::{EventSink, SettingsStore},
    prism::{PrismInstance, PrismSyncPlan},
    settings::{self, Setting, SettingValue, Values},
    telemetry::{AppInfo, get_telemetry_info, remove_telemetry, send_telemetry},
};
use serde_json::Value;
use tokio::{
    sync::{Mutex as AsyncMutex, broadcast},
    task::JoinHandle,
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, client::IntoClientRequest, handshake::client::Request},
};
use url::Url;
use uuid::Uuid;

pub use keyring::KeyringSecretStore;
pub use quadrant_core::error::{ErrorCode, user_facing};

use config_store::ConfigStore;
use content::InstalledContent;
use events::Events;
use keyring::Account;
use modpacks::require_modpack;
use pack_pushes::PackPushes;
use pack_updates::{PackUpdates, is_update};
use prism::PrismLauncher;

/// A new value for each sign-in, for the other Quadrant processes that share
/// this folder. The tokens can't tell them, since a refresh replaces those too.
const LAST_LOGIN: Setting<Option<String>> = Setting::new("lastLogin", || None);
const CURSOR_CREATED_AT: Setting<Option<String>> =
    Setting::new("notificationCursorCreatedAt", || None);
const CURSOR_NOTIFICATION_ID: Setting<Option<String>> =
    Setting::new("notificationCursorNotificationId", || None);
const SETTINGS_SYNC_INTERVAL_SECS: u64 = 120;
/// How often the background worker checks whether the access token is there and
/// due for a proactive refresh. Refresh timing is governed by the stored
/// deadline, not this interval, so a short poll just bounds how late a refresh
/// can fire.
const TOKEN_REFRESH_CHECK_INTERVAL_SECS: u64 = 60;
const WS_REPLAY_LIMIT: usize = 500;
const NOTIFICATION_HISTORY_LIMIT: usize = WS_REPLAY_LIMIT;
const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The API pings every 30 seconds, so this much silence means the connection
/// is gone even though no error reached the socket.
const WS_READ_TIMEOUT: Duration = Duration::from_secs(90);
const MODPACK_MEMBERSHIP_NOTIFICATION_TYPE: &str = "modpack_membership";
static LOGGER_INIT: Once = Once::new();
#[derive(Debug, Clone)]
pub struct QuadrantHostOptions {
    pub data_dir: PathBuf,
    pub mc_folder: Option<PathBuf>,
    pub api_base_url: Option<String>,
    pub oauth_client_id: String,
    pub oauth_client_secret: String,
    pub quadrant_api_key: String,
    pub config_store_name: String,
    pub keyring_service_name: String,
    pub app_version: String,
    pub os_name: String,
    pub user_agent: String,
}

impl QuadrantHostOptions {
    pub fn new(
        data_dir: PathBuf,
        oauth_client_id: impl Into<String>,
        oauth_client_secret: impl Into<String>,
        quadrant_api_key: impl Into<String>,
    ) -> Self {
        Self {
            data_dir,
            mc_folder: None,
            api_base_url: None,
            oauth_client_id: oauth_client_id.into(),
            oauth_client_secret: oauth_client_secret.into(),
            quadrant_api_key: quadrant_api_key.into(),
            config_store_name: "config.json".to_string(),
            keyring_service_name: KEYRING_SERVICE.to_string(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            os_name: std::env::consts::OS.to_uppercase(),
            user_agent: get_user_agent(),
        }
    }
}

#[derive(Clone)]
pub struct QuadrantHost {
    inner: Arc<QuadrantHostInner>,
}

struct QuadrantHostInner {
    options: QuadrantHostOptions,
    config_store: ConfigStore,
    prism: PrismLauncher,
    content: InstalledContent,
    pushes: PackPushes,
    updates: PackUpdates,
    account: Arc<Account>,
    events: Events,
    /// Names this process to the API, which doesn't notify it of its own pushes.
    connection_id: String,
    /// Set from [`QuadrantHost::start_background_workers`] until they stop.
    session: AsyncMutex<Option<Session>>,
}

/// The background work for whoever is signed in and the notifications it has
/// seen, which end together. Signing in or out replaces it, so nothing of one
/// account reaches the next.
struct Session {
    notifications: Arc<AsyncMutex<NotificationRuntimeState>>,
    task: JoinHandle<()>,
}

impl Session {
    fn start(host: QuadrantHost) -> Self {
        host.inner.updates.reset();
        let notifications = Arc::<AsyncMutex<NotificationRuntimeState>>::default();
        let seen = Arc::clone(&notifications);
        Self {
            notifications,
            task: tokio::spawn(async move { host.run_session(&seen).await }),
        }
    }

    /// Nothing of the session runs anymore once this returns, so nothing can
    /// store or show something of its account afterwards.
    async fn end(self) {
        self.task.abort();
        let _ = self.task.await;
    }
}

impl QuadrantHost {
    pub fn new(options: QuadrantHostOptions) -> Result<Self> {
        LOGGER_INIT.call_once(|| {
            colog::init();
        });
        fs::create_dir_all(&options.data_dir)?;
        quadrant_core::account::set_backend_base_url_override(options.api_base_url.as_deref())?;

        let config_store = ConfigStore::open(options.data_dir.join(&options.config_store_name))?;
        settings::initialize(&config_store)?;

        quadrant_core::models::set_quadrant_version(options.app_version.clone());

        if let Some(mc_folder) = &options.mc_folder {
            config_store.set(
                &settings::MC_FOLDER,
                mc_folder.to_string_lossy().to_string(),
            )?;
        }

        let account = Arc::new(Account::new(
            KeyringSecretStore::new(options.keyring_service_name.clone()),
            AppCredentials {
                user_agent: options.user_agent.clone(),
                client_id: options.oauth_client_id.clone(),
                client_secret: options.oauth_client_secret.clone(),
                api_key: options.quadrant_api_key.clone(),
            },
        ));
        let events = Events::new();
        let connection_id = Uuid::now_v7().to_string();
        let prism = PrismLauncher::new(config_store.clone());

        Ok(Self {
            inner: Arc::new(QuadrantHostInner {
                content: InstalledContent::new(config_store.clone(), prism.clone()),
                prism,
                pushes: PackPushes::new(
                    account.clone(),
                    config_store.clone(),
                    events.clone(),
                    connection_id.clone(),
                ),
                updates: PackUpdates::new(account.clone(), config_store.clone(), events.clone()),
                account,
                events,
                connection_id,
                session: AsyncMutex::default(),
                config_store,
                options,
            }),
        })
    }

    pub fn options(&self) -> &QuadrantHostOptions {
        &self.inner.options
    }

    /// Everything the Quadrant API does for the signed-in account. Where the
    /// host has a method for the same thing, that one also keeps the modpacks,
    /// settings and notifications here in step.
    pub fn account(&self) -> &AccountClient<KeyringSecretStore> {
        &self.inner.account
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<HostEvent> {
        self.inner.events.subscribe()
    }

    fn publish(&self, event: HostEvent) {
        self.inner.events.publish(event);
    }

    /// Starts watching notifications and keeping the settings synced and the
    /// access token fresh, for whoever is signed in until
    /// [`Self::stop_background_workers`].
    pub async fn start_background_workers(&self) -> Result<()> {
        let mut session = self.inner.session.lock().await;
        if session.is_none() {
            *session = Some(Session::start(self.clone()));
        }
        Ok(())
    }

    pub async fn stop_background_workers(&self) -> Result<()> {
        let mut session = self.inner.session.lock().await;
        if let Some(session) = session.take() {
            session.end().await;
        }
        Ok(())
    }

    /// What a declared setting is, which is its default while it is unset.
    pub fn setting<T: SettingValue>(&self, setting: &Setting<T>) -> Result<T> {
        self.inner.config_store.get(setting)
    }

    /// Every stored value, to read several settings as they are together.
    pub fn config_values(&self) -> Result<Values> {
        self.inner.config_store.entries()
    }

    /// Changes the settings for the person using Quadrant, in one write. If
    /// that edits a synced setting, settings sync takes the copy here as the
    /// newest.
    pub fn change_settings(&self, change: impl FnOnce(&mut Values)) -> Result<()> {
        self.inner.config_store.change(change)
    }

    pub fn get_config_value(&self, key: &str) -> Result<Option<Value>> {
        self.inner.config_store.get_value(key)
    }

    /// [`Self::change_settings`] for one key, declared or not.
    pub fn set_config_value(&self, key: &str, value: Value) -> Result<()> {
        self.change_settings(|values| {
            values.insert(key.to_string(), value);
        })
    }

    /// Drops a config key entirely, so a later read falls back to the default
    /// rather than seeing a stored `null`.
    pub fn remove_config_value(&self, key: &str) -> Result<()> {
        self.change_settings(|values| {
            values.remove(key);
        })
    }

    pub fn get_minecraft_folder(&self) -> Result<PathBuf> {
        self.inner.config_store.minecraft_folder()
    }

    pub fn get_modpacks_folder(&self) -> Result<PathBuf> {
        Ok(self.get_minecraft_folder()?.join("modpacks"))
    }

    pub async fn get_modpacks(&self, hide_free: bool) -> Result<Vec<LocalModpack>> {
        get_modpacks(&self.get_minecraft_folder()?, hide_free).await
    }

    /// Records the file hashes older manifests lack. Hosts run it in the
    /// background at every launch; see [`backfill_mod_hashes`].
    pub async fn backfill_mod_hashes(&self) -> Result<usize> {
        backfill_mod_hashes(&self.get_minecraft_folder()?).await
    }

    /// Prunes the shared mod cache by the `cacheKeepAlive` setting (days).
    /// Hosts run it once in the background at launch; lookups never prune.
    pub async fn prune_mod_cache(&self) -> Result<()> {
        quadrant_core::mc_mod::cache::init_cache(self.setting(&settings::CACHE_KEEP_ALIVE)?).await
    }

    pub fn frontend_apply_modpack(&self, name: String) -> Result<()> {
        apply_modpack(&self.get_minecraft_folder()?, &name)
    }

    /// Lists Prism instances, or nothing when the feature is off or Prism is
    /// not installed.
    pub fn get_prism_instances(&self) -> Result<Vec<PrismInstance>> {
        self.inner.prism.instances()
    }

    pub async fn apply_modpack_to_prism_instance(
        &self,
        name: String,
        instance_id: String,
    ) -> Result<()> {
        self.inner.prism.apply(&name, &instance_id).await
    }

    /// What applying the named modpack would change about each listed
    /// instance's components, so a frontend can show the move without knowing
    /// the component rules. Nothing while the feature is off, and no network.
    pub async fn get_prism_sync_plans(&self, name: String) -> Result<Vec<PrismSyncPlan>> {
        self.inner.prism.sync_plans(&name).await
    }

    pub fn detach_prism_instance(&self, instance_id: String) -> Result<()> {
        self.inner.prism.detach(&instance_id)
    }

    /// Every place installed resource packs and shader packs can live: the
    /// Minecraft folder, plus one location per Prism instance while the
    /// `prismLauncher` setting is on.
    ///
    /// With `include_files` false the pack folders are never read, which is
    /// what a caller that only needs the ids and names of the locations pays
    /// for.
    pub fn get_installed_content(&self, include_files: bool) -> Result<Vec<ContentLocation>> {
        self.inner.content.locations(include_files)
    }

    /// The folder `mod_type` is installed into for one content location.
    ///
    /// Takes a location id from [`Self::get_installed_content`] rather than a
    /// path, so a frontend never names a folder for itself.
    pub fn content_folder(&self, location_id: &str, mod_type: ModType) -> Result<PathBuf> {
        self.inner.content.folder(location_id, mod_type)
    }

    /// Copies installed packs from one content location into another, returning
    /// how many were copied.
    pub fn copy_content(
        &self,
        from_location: &str,
        to_location: &str,
        mod_type: ModType,
        file_names: Vec<String>,
    ) -> Result<usize> {
        self.inner
            .content
            .copy(from_location, to_location, mod_type, &file_names)
    }

    /// Permanently removes installed packs from one content location,
    /// returning how many were removed.
    pub fn delete_content(
        &self,
        location: &str,
        mod_type: ModType,
        file_names: Vec<String>,
    ) -> Result<usize> {
        self.inner.content.delete(location, mod_type, &file_names)
    }

    pub async fn delete_mod(&self, modpack_name: String, mod_id: String) -> Result<()> {
        delete_mod(&self.get_minecraft_folder()?, &modpack_name, &mod_id)?;
        self.inner.pushes.push_change(&modpack_name).await;
        Ok(())
    }

    pub async fn update_modpack(
        &self,
        modpack_source: String,
        name: Option<String>,
        version: Option<String>,
        mod_loader: Option<ModLoader>,
    ) -> Result<()> {
        let modpack = name.clone().unwrap_or_else(|| modpack_source.clone());
        update_modpack(
            &self.get_minecraft_folder()?,
            self.inner.prism.instances_dir_for_maintenance()?.as_deref(),
            &modpack_source,
            PackChange {
                name,
                version,
                mod_loader,
            },
        )?;
        self.inner.pushes.push_change(&modpack).await;
        Ok(())
    }

    pub async fn create_modpack(
        &self,
        name: String,
        version: String,
        mod_loader: ModLoader,
    ) -> Result<()> {
        create_modpack(&self.get_minecraft_folder()?, &name, &version, mod_loader)
    }

    pub async fn delete_modpack(&self, name: String) -> Result<()> {
        delete_modpack(
            &self.get_minecraft_folder()?,
            self.inner.prism.instances_dir_for_maintenance()?.as_deref(),
            &name,
        )
    }

    pub async fn register_mod(&self, mod_: InstalledMod, modpack: String) -> Result<()> {
        register_mod(&self.get_minecraft_folder()?, &modpack, mod_).await?;
        self.inner.pushes.push_change(&modpack).await;
        Ok(())
    }

    pub async fn install_modpack(&self, mod_config: InstalledModpack) -> Result<()> {
        install_modpack(
            &self.get_minecraft_folder()?,
            mod_config,
            &self.inner.config_store,
            &self.inner.events,
        )
        .await
    }

    /// Installs a cloud pack and links it to its cloud copy, as one change.
    pub async fn install_synced_modpack(
        &self,
        mod_config: InstalledModpack,
        link: &CloudLink,
    ) -> Result<()> {
        install_synced_modpack(
            &self.get_minecraft_folder()?,
            mod_config,
            link,
            &self.inner.config_store,
            &self.inner.events,
        )
        .await
    }

    /// See [`replaced_by_install`].
    pub fn replaced_by_install(&self, name: &str, cloud_id: Option<&str>) -> Result<Replaced> {
        replaced_by_install(&self.get_minecraft_folder()?, name, cloud_id)
    }

    /// Applies an empty pack for Minecraft `version`, so that no mods are.
    pub async fn clear_applied_modpack(&self, version: String) -> Result<()> {
        // Made anew every time, so one that got mods or is for an old version
        // still clears the mods folder. There is none the first time.
        let _ = self.delete_modpack(FREE_MODPACK.to_string()).await;
        self.create_modpack(FREE_MODPACK.to_string(), version, ModLoader::Unknown)
            .await?;
        self.frontend_apply_modpack(FREE_MODPACK.to_string())
    }

    pub async fn export_modpack_to(&self, modpack: String, destination: PathBuf) -> Result<()> {
        let mc_folder = self.get_minecraft_folder()?;
        let event_sink = self.inner.events.clone();
        tokio::task::spawn_blocking(move || {
            export_modpack_to(&mc_folder, &modpack, &destination, &event_sink)
        })
        .await?
    }

    pub fn set_modpack_sync_date(
        &self,
        time: u64,
        modpack: String,
        modpack_id: Option<String>,
    ) -> Result<()> {
        set_modpack_sync_date(
            &self.get_minecraft_folder()?,
            time,
            &modpack,
            modpack_id.as_deref(),
        )
    }

    pub async fn check_mod_updates(
        &self,
        mod_to_update: Mod,
        minecraft_version: String,
        mod_loader: ModLoader,
        modpack_name: String,
    ) -> Result<Option<Mod>> {
        let manifest = PackDir::open(&self.get_minecraft_folder()?, &modpack_name)?.manifest()?;
        let installed = manifest
            .iter()
            .flat_map(|manifest| &manifest.mods)
            .find(|mod_| mod_.id == mod_to_update.id);
        let show_unupgradeable_mods = self.setting(&settings::SHOW_UNUPGRADEABLE_MODS)?;

        check_mod_updates(
            mod_to_update,
            minecraft_version,
            mod_loader,
            installed,
            show_unupgradeable_mods,
        )
        .await
    }

    pub async fn install_mod(
        &self,
        id: String,
        minecraft_version: String,
        mod_loader: ModLoader,
        source: ModSource,
        modpack: Option<String>,
        mod_type: ModType,
        file_id: Option<String>,
        content_location: Option<String>,
    ) -> Result<()> {
        let install_roots = self.inner.content.install_roots(
            mod_type,
            modpack.as_deref(),
            content_location.as_deref(),
        )?;
        install_mod(
            &install_roots,
            &self.inner.config_store,
            &self.inner.events,
            id,
            minecraft_version,
            mod_loader,
            source,
            modpack.clone(),
            mod_type,
            file_id,
        )
        .await?;
        if let (ModType::Mod, Some(modpack)) = (mod_type, modpack) {
            self.inner.pushes.push_change(&modpack).await;
        }
        Ok(())
    }

    pub async fn install_remote_file(
        &self,
        file: UniversalModFile,
        mod_type: ModType,
        modpack: Option<String>,
        source: ModSource,
        id: String,
    ) -> Result<()> {
        let install_roots = self
            .inner
            .content
            .install_roots(mod_type, modpack.as_deref(), None)?;
        install_remote_file(
            &install_roots,
            &self.inner.events,
            file,
            mod_type,
            modpack.clone(),
            source,
            id,
        )
        .await?;
        if let (ModType::Mod, Some(modpack)) = (mod_type, modpack) {
            self.inner.pushes.push_change(&modpack).await;
        }
        Ok(())
    }

    pub async fn identify_modpack(&self, modpack: String) -> Result<Vec<IdentifiedMod>> {
        identify_modpack(
            &self.get_minecraft_folder()?,
            modpack,
            self.setting(&settings::CURSEFORGE)?,
            self.setting(&settings::MODRINTH)?,
        )
        .await
    }

    /// Signs out: asks the server to end the session, then deletes the local
    /// tokens. A server that can't be reached or refuses doesn't keep the user
    /// signed in here.
    pub async fn clear_account_token(&self) -> Result<()> {
        let mut session = self.inner.session.lock().await;
        let was_running = self.end_session(&mut session).await;
        let signed_out = self.account().sign_out().await;
        if was_running {
            *session = Some(Session::start(self.clone()));
        }
        signed_out
    }

    /// Ends the session and forgets what was saved of it. Returns whether one
    /// was running.
    async fn end_session(&self, session: &mut Option<Session>) -> bool {
        let running = session.take();
        let was_running = running.is_some();
        if let Some(running) = running {
            running.end().await;
        }
        self.forget_notifications();
        was_running
    }

    pub async fn oauth2_login(
        &self,
        code: String,
        redirect_uri: String,
        code_verifier: Option<String>,
    ) -> Result<()> {
        self.account()
            .log_in(&code, &redirect_uri, code_verifier.as_deref())
            .await?;
        let login = Uuid::now_v7().to_string();
        if let Err(error) = self.inner.config_store.set(&LAST_LOGIN, Some(login)) {
            log::warn!("Couldn't tell other Quadrant processes about the sign-in: {error:#}");
        }
        // This may be another account than the last one.
        let mut session = self.inner.session.lock().await;
        if self.end_session(&mut session).await {
            *session = Some(Session::start(self.clone()));
        }
        drop(session);
        self.publish(HostEvent::AccountChanged);
        Ok(())
    }

    pub async fn read_notification(&self, notification_id: String) -> Result<()> {
        self.account().read_notification(&notification_id).await?;

        if let Some(notifications) = self
            .mark_notification_read_and_snapshot(&notification_id)
            .await
        {
            self.publish(HostEvent::NotificationsChanged(notifications));
        }

        Ok(())
    }

    pub async fn sync_modpack(&self, modpack: LocalModpack, overwrite: bool) -> Result<()> {
        self.inner.pushes.push(&modpack, overwrite).await
    }

    pub async fn delete_synced_modpack(&self, modpack_id: String) -> Result<()> {
        self.inner.pushes.delete(&modpack_id).await
    }

    pub async fn answer_invite(
        &self,
        modpack_id: String,
        notification_id: String,
        answer: bool,
    ) -> Result<()> {
        self.account().answer_invite(&modpack_id, answer).await?;
        self.read_notification(notification_id).await
    }

    pub async fn share_modpack(
        &self,
        modpack_name: String,
    ) -> Result<QuadrantShareSubmissionResponse> {
        let modpack = require_modpack(&self.inner.config_store, &modpack_name).await?;
        modpack.ensure_manifest_readable()?;
        self.share_modpack_raw(modpack.into()).await
    }

    pub async fn share_modpack_raw(
        &self,
        mut mod_config: InstalledModpack,
    ) -> Result<QuadrantShareSubmissionResponse> {
        // Renderer-built configs (e.g. the Sync tab) omit the manifest metadata,
        // which serde otherwise defaults to a V1 config.
        mod_config.mod_config_version = "2".to_string();
        mod_config.quadrant_version = quadrant_core::models::quadrant_version();
        let response = self
            .account()
            .share_modpack_raw(&self.inner.config_store, &mod_config)
            .await?;
        self.publish(HostEvent::ModpackShared(response.clone()));
        if let Err(error) = self.send_telemetry().await {
            log::warn!("Share succeeded but follow-up telemetry failed: {error}");
        }
        Ok(response)
    }

    /// The pack's unknown jars, with what blocks their upload and the provider
    /// projects that publish them.
    pub async fn list_unknown_mods(&self, modpack: String) -> Result<UnknownModFiles> {
        list_unknown_mods(
            &self.get_minecraft_folder()?,
            &modpack,
            self.setting(&settings::CURSEFORGE)?,
            self.setting(&settings::MODRINTH)?,
        )
        .await
    }

    pub async fn upload_unknown_mod(
        &self,
        modpack: String,
        file_name: String,
        reference_existing: bool,
    ) -> Result<UploadOutcome> {
        let outcome = self
            .account()
            .upload_unknown_mod(
                &self.get_minecraft_folder()?,
                &modpack,
                &file_name,
                reference_existing,
            )
            .await?;
        match outcome {
            UploadOutcome::Uploaded { .. }
            | UploadOutcome::AlreadyOwned { .. }
            | UploadOutcome::ReferencedExisting { .. } => {
                self.inner.pushes.push_change(&modpack).await
            }
            UploadOutcome::ExistingCopyAvailable { .. }
            | UploadOutcome::Refused { .. }
            | UploadOutcome::AlreadyInPack { .. } => {}
        }
        Ok(outcome)
    }

    pub async fn get_quadrant_settings(&self) -> Result<SettingsPull> {
        self.account()
            .get_quadrant_settings(&self.inner.config_store, &self.inner.events)
            .await
    }

    pub async fn submit_quadrant_settings(&self) -> Result<()> {
        self.account()
            .submit_quadrant_settings(&self.inner.config_store)
            .await
    }

    pub async fn get_telemetry_info(&self) -> Result<AppInfo> {
        get_telemetry_info(
            &self.inner.config_store,
            self.inner.options.app_version.clone(),
            self.inner.options.os_name.clone(),
        )
        .await
    }

    pub async fn send_telemetry(&self) -> Result<()> {
        send_telemetry(
            &self.inner.config_store,
            &self.inner.options.user_agent,
            self.inner.options.app_version.clone(),
            self.inner.options.os_name.clone(),
            &self.inner.options.quadrant_api_key,
        )
        .await
    }

    pub async fn remove_telemetry(&self) -> Result<()> {
        remove_telemetry(
            &self.inner.config_store,
            &self.inner.options.user_agent,
            &self.inner.options.quadrant_api_key,
        )
        .await
    }

    /// Works for whoever is signed in. That can also change without a call
    /// here, when the refresh token is refused or another Quadrant process
    /// signs in or out. Whichever loop notices first ends the session. One task runs all three loops, so ending it leaves none
    /// of them behind.
    async fn run_session(&self, notifications: &AsyncMutex<NotificationRuntimeState>) {
        loop {
            while !self.account().is_signed_in().unwrap_or(false) {
                tokio::time::sleep(Duration::from_secs(TOKEN_REFRESH_CHECK_INTERVAL_SECS)).await;
            }
            tokio::select! {
                _ = self.notification_worker_loop(notifications) => {}
                () = self.settings_sync_loop() => {}
                () = self.token_refresh_loop() => {}
            }
            log::info!("The session has ended");
            *notifications.lock().await = NotificationRuntimeState::default();
            self.inner.updates.reset();
            self.forget_notifications();
            self.publish(HostEvent::AccountChanged);
        }
    }

    async fn notification_worker_loop(
        &self,
        notifications: &AsyncMutex<NotificationRuntimeState>,
    ) -> std::result::Result<Infallible, AnotherAccount> {
        let mut reconnect_attempt = 0;
        loop {
            let bootstrapped = self.bootstrap_notifications(notifications).await;
            log_unless_another_account("Notification bootstrap failed", bootstrapped)?;

            let mut connected_for = None;
            let socket = self
                .run_notification_socket(notifications, &mut connected_for)
                .await;
            log_unless_another_account("Notification socket cycle ended", socket)?;

            let caught_up = self.bootstrap_notifications(notifications).await;
            log_unless_another_account(
                "Notification catch-up failed after socket cycle",
                caught_up,
            )?;

            reconnect_attempt = next_reconnect_attempt(reconnect_attempt, connected_for);
            tokio::time::sleep(reconnect_delay(reconnect_attempt)).await;
        }
    }

    async fn settings_sync_loop(&self) {
        let mut interval = tokio::time::interval(Duration::from_secs(SETTINGS_SYNC_INTERVAL_SECS));
        loop {
            interval.tick().await;
            if let Err(error) = self.sync_remote_settings().await {
                log::warn!("Settings sync worker failed: {error:#}");
            }
        }
    }

    /// Keeps the access token fresh in the background so token-dependent actions
    /// never fire with an expired token. The first tick fires immediately, so a
    /// token that expired while the app was closed is refreshed on startup.
    ///
    /// Returns once the account is gone or another process signed in. Any
    /// request can find the refresh token refused, so each round looks for the
    /// tokens as well.
    async fn token_refresh_loop(&self) {
        let mut interval =
            tokio::time::interval(Duration::from_secs(TOKEN_REFRESH_CHECK_INTERVAL_SECS));
        let mut failures = 0;
        let mut ticks_to_skip = 0;
        let last_login = || self.setting(&LAST_LOGIN).ok();
        let login = last_login();
        loop {
            interval.tick().await;
            let signed_in_elsewhere = last_login().is_some_and(|last| Some(last) != login);
            if signed_in_elsewhere || matches!(self.account().is_signed_in(), Ok(false)) {
                return;
            }
            if ticks_to_skip > 0 {
                ticks_to_skip -= 1;
                continue;
            }
            match self.refresh_account_token_if_due().await {
                Ok(()) => failures = 0,
                Err(error) if is_signed_out(&error) => return,
                Err(error) => {
                    failures += 1;
                    ticks_to_skip = token_refresh_ticks_to_skip(failures);
                    log::warn!("Proactive token refresh worker failed: {error:#}");
                }
            }
        }
    }

    /// Refreshes the access token when its recorded deadline has passed and
    /// signals the frontend to re-read account state. A no-op when the user is
    /// signed out or the token is not yet due.
    async fn refresh_account_token_if_due(&self) -> Result<()> {
        if !self.account().needs_refresh()? {
            return Ok(());
        }
        self.account().refresh().await?;
        self.publish(HostEvent::AccountChanged);
        Ok(())
    }

    async fn bootstrap_notifications(
        &self,
        seen: &AsyncMutex<NotificationRuntimeState>,
    ) -> Result<()> {
        let cursor = self.load_notification_cursor()?;
        let (mut notifications, next_cursor) = self
            .account()
            .get_notifications_since(cursor.clone())
            .await?;
        notifications.sort_by(|left, right| {
            left.created_at_unix
                .cmp(&right.created_at_unix)
                .then_with(|| left.notification_id.cmp(&right.notification_id))
        });

        if notifications.is_empty() && next_cursor == cursor {
            return Ok(());
        }

        let updates = self.inner.updates.pending(&notifications);
        let merge_outcome = {
            let mut seen = seen.lock().await;
            let merge_outcome = merge_notifications_and_collect_updates(&mut seen, notifications)?;
            if seen.cursor != next_cursor {
                seen.cursor = next_cursor.clone();
            }
            merge_outcome
        };

        self.persist_notification_cursor(&next_cursor)?;

        if let Some(notifications) = merge_outcome.notifications_for_ui {
            self.publish(HostEvent::NotificationsChanged(notifications));
        }

        for modpack_id in merge_outcome.membership_modpack_ids {
            self.inner.events.synced_modpacks_changed(Some(modpack_id));
        }

        for update in updates {
            self.inner.updates.carry_out(&update).await;
        }

        Ok(())
    }

    /// Runs one socket connection until it fails, recording in `connected_for`
    /// how long it stayed open once the handshake succeeded.
    async fn run_notification_socket(
        &self,
        seen: &AsyncMutex<NotificationRuntimeState>,
        connected_for: &mut Option<Duration>,
    ) -> Result<()> {
        let token = self.account().access_token()?;
        let cursor = seen.lock().await.cursor.clone();

        let ws_url = self.build_notification_ws_url(&cursor, &self.inner.connection_id)?;
        let mut request = ws_url.as_str().into_client_request()?;
        request
            .headers_mut()
            .insert("Authorization", format!("Bearer {token}").parse()?);
        request
            .headers_mut()
            .insert("User-Agent", self.inner.options.user_agent.parse()?);

        let mut socket = open_socket(request).await?;
        let connected_at = tokio::time::Instant::now();
        let result = self.read_notification_frames(seen, &mut socket).await;
        *connected_for = Some(connected_at.elapsed());
        result
    }

    async fn read_notification_frames(
        &self,
        seen: &AsyncMutex<NotificationRuntimeState>,
        socket: &mut NotificationSocket,
    ) -> Result<()> {
        loop {
            let frame = match tokio::time::timeout(WS_READ_TIMEOUT, socket.next()).await {
                Ok(Some(frame)) => frame?,
                Ok(None) => return Err(anyhow!("notification websocket stream ended")),
                Err(_) => return Err(anyhow!("notification websocket went silent")),
            };
            match frame {
                Message::Text(payload) => self.handle_notification_ws_frame(seen, &payload).await?,
                Message::Close(frame) => {
                    let reason = frame
                        .map(|frame| frame.reason.to_string())
                        .unwrap_or_else(|| "closed".to_string());
                    return Err(anyhow!("notification websocket closed: {reason}"));
                }
                Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => {}
            }
        }
    }

    async fn handle_notification_ws_frame(
        &self,
        seen: &AsyncMutex<NotificationRuntimeState>,
        payload: &str,
    ) -> Result<()> {
        match serde_json::from_str::<NotificationWsFrame>(payload)? {
            NotificationWsFrame::Connected { server_time } => {
                log::info!("Notification websocket connected at {server_time}");
            }
            NotificationWsFrame::Notification {
                delivery: _,
                notification,
            } => {
                let notifications_to_emit = {
                    let mut seen = seen.lock().await;
                    let outcome = seen.upsert(notification.clone())?;
                    outcome.changed.then(|| seen.notifications_for_ui())
                };

                if let Some(notifications) = notifications_to_emit {
                    self.publish(HostEvent::NotificationsChanged(notifications));
                }

                if is_update(&notification) {
                    self.inner.updates.carry_out(&notification).await;
                }

                if is_modpack_membership_notification(&notification)
                    && let Some(modpack_id) = notification.resource_id
                {
                    self.inner.events.synced_modpacks_changed(Some(modpack_id));
                }
            }
            NotificationWsFrame::ReplayComplete { truncated, .. } => {
                if truncated {
                    self.bootstrap_notifications(seen).await?;
                }
            }
            NotificationWsFrame::Error { error } => {
                if error.to_lowercase().contains("lagged") {
                    self.bootstrap_notifications(seen).await?;
                }
                return Err(anyhow!("notification websocket error frame: {error}"));
            }
            NotificationWsFrame::Unknown => {
                // Newer backends may add event types; ignoring them keeps the
                // socket alive instead of forcing a reconnect/re-bootstrap loop.
                log::debug!("Ignoring unknown notification websocket frame: {payload}");
            }
        }

        Ok(())
    }

    fn build_notification_ws_url(
        &self,
        cursor: &NotificationCursor,
        connection_id: &str,
    ) -> Result<Url> {
        let base = self
            .inner
            .options
            .api_base_url
            .clone()
            .unwrap_or_else(quadrant_core::account::backend_base_url);
        let mut url = Url::parse(&base)?;
        match url.scheme() {
            "https" => url
                .set_scheme("wss")
                .map_err(|_| anyhow!("invalid ws scheme"))?,
            "http" => url
                .set_scheme("ws")
                .map_err(|_| anyhow!("invalid ws scheme"))?,
            "wss" | "ws" => {}
            _ => return Err(anyhow!("unsupported backend scheme")),
        }
        let base_path = url.path().trim_end_matches('/');
        url.set_path(&format!("{base_path}/account/notifications/ws"));
        {
            let mut query = url.query_pairs_mut();
            if let Some(created_at) = cursor.created_at.as_deref() {
                query.append_pair("since", created_at);
            }
            query.append_pair("replay_limit", &WS_REPLAY_LIMIT.to_string());
            query.append_pair("modpack_sync", "true");
            query.append_pair("connection_id", connection_id);
        }
        Ok(url)
    }

    async fn sync_remote_settings(&self) -> Result<()> {
        if !self.setting(&settings::SYNC_SETTINGS)? {
            return Ok(());
        }

        match self.get_quadrant_settings().await? {
            SettingsPull::LocalNewer | SettingsPull::NoRemote => {
                self.submit_quadrant_settings().await
            }
            SettingsPull::UpToDate | SettingsPull::Applied => Ok(()),
        }
    }

    async fn mark_notification_read_and_snapshot(
        &self,
        notification_id: &str,
    ) -> Option<Vec<Notification>> {
        let session = self.inner.session.lock().await;
        let mut seen = session.as_ref()?.notifications.lock().await;
        seen.mark_read(notification_id)
            .then(|| seen.notifications_for_ui())
    }

    fn load_notification_cursor(&self) -> Result<NotificationCursor> {
        let values = self.inner.config_store.entries()?;
        Ok(NotificationCursor {
            created_at: CURSOR_CREATED_AT.read(&values),
            notification_id: CURSOR_NOTIFICATION_ID.read(&values),
        })
    }

    /// Takes the last account's notifications off the screen and forgets how far
    /// they were read, so the next one gets all of its own. Signing in does it
    /// again, so a failure is no reason to fail a sign-out.
    fn forget_notifications(&self) {
        if let Err(error) = self.persist_notification_cursor(&NotificationCursor::default()) {
            log::warn!("Failed to forget the notification cursor: {error:#}");
        }
        self.publish(HostEvent::NotificationsChanged(Vec::new()));
    }

    fn persist_notification_cursor(&self, cursor: &NotificationCursor) -> Result<()> {
        self.inner.config_store.edit(|values| {
            CURSOR_CREATED_AT.write(values, cursor.created_at.clone());
            CURSOR_NOTIFICATION_ID.write(values, cursor.notification_id.clone());
        })
    }
}

#[derive(Default, Clone)]
struct NotificationRuntimeState {
    by_key: HashMap<String, Notification>,
    key_by_notification_id: HashMap<String, String>,
    cursor: NotificationCursor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UpsertOutcome {
    changed: bool,
}

/// A notification is for another account than those before it. The requests of
/// a session use whichever tokens are stored, and another Quadrant process can
/// replace them at any time.
#[derive(Debug)]
struct AnotherAccount;

impl fmt::Display for AnotherAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the notifications are another account's")
    }
}

impl std::error::Error for AnotherAccount {}

/// The next step makes up for a failed one, except for [`AnotherAccount`].
fn log_unless_another_account(
    failure: &str,
    result: Result<()>,
) -> std::result::Result<(), AnotherAccount> {
    match result.map_err(anyhow::Error::downcast) {
        Ok(()) => Ok(()),
        Err(Ok(another_account)) => Err(another_account),
        Err(Err(error)) => {
            log::warn!("{failure}: {error:#}");
            Ok(())
        }
    }
}

struct MergeNotificationsOutcome {
    notifications_for_ui: Option<Vec<Notification>>,
    membership_modpack_ids: Vec<String>,
}

impl NotificationRuntimeState {
    fn upsert(
        &mut self,
        notification: Notification,
    ) -> std::result::Result<UpsertOutcome, AnotherAccount> {
        let known = self.by_key.values().next();
        if known.is_some_and(|known| known.user_id != notification.user_id) {
            return Err(AnotherAccount);
        }
        self.advance_cursor(&notification);
        let identity_key = notification_identity_key(&notification);
        let changed = match self.by_key.get(&identity_key) {
            Some(existing) if existing == &notification => false,
            Some(_) => {
                if let Some(previous) = self
                    .by_key
                    .insert(identity_key.clone(), notification.clone())
                {
                    self.key_by_notification_id
                        .remove(previous.notification_id.as_str());
                }
                self.key_by_notification_id
                    .insert(notification.notification_id.clone(), identity_key);
                true
            }
            None => {
                self.by_key
                    .insert(identity_key.clone(), notification.clone());
                self.key_by_notification_id
                    .insert(notification.notification_id.clone(), identity_key);
                if self.by_key.len() > NOTIFICATION_HISTORY_LIMIT {
                    self.forget_oldest();
                }
                true
            }
        };
        Ok(UpsertOutcome { changed })
    }

    /// Keeps a long session from growing the list without bound: the server
    /// replays no more than this many on a reconnect either.
    fn forget_oldest(&mut self) {
        let Some(oldest_key) = self
            .by_key
            .iter()
            .min_by(|(_, left), (_, right)| {
                left.created_at_unix
                    .cmp(&right.created_at_unix)
                    .then_with(|| left.notification_id.cmp(&right.notification_id))
            })
            .map(|(key, _)| key.clone())
        else {
            return;
        };
        if let Some(oldest) = self.by_key.remove(&oldest_key) {
            self.key_by_notification_id
                .remove(oldest.notification_id.as_str());
        }
    }

    fn mark_read(&mut self, notification_id: &str) -> bool {
        let Some(identity_key) = self.key_by_notification_id.get(notification_id).cloned() else {
            return false;
        };
        let Some(notification) = self.by_key.get_mut(identity_key.as_str()) else {
            return false;
        };
        if notification.read {
            return false;
        }
        notification.read = true;
        true
    }

    fn notifications_for_ui(&self) -> Vec<Notification> {
        let mut notifications = self.by_key.values().cloned().collect::<Vec<_>>();
        notifications.sort_by(|a, b| {
            b.created_at_unix
                .cmp(&a.created_at_unix)
                .then_with(|| b.notification_id.cmp(&a.notification_id))
        });
        notifications
    }

    fn advance_cursor(&mut self, notification: &Notification) {
        let current_created_at = self.cursor.created_at.as_deref();
        let current_notification_id = self.cursor.notification_id.as_deref();
        let is_newer = match current_created_at {
            None => true,
            Some(created_at) => {
                notification.created_at.as_str() > created_at
                    || (notification.created_at.as_str() == created_at
                        && current_notification_id
                            .map(|id| notification.notification_id.as_str() > id)
                            .unwrap_or(true))
            }
        };

        if is_newer {
            self.cursor = NotificationCursor {
                created_at: Some(notification.created_at.clone()),
                notification_id: Some(notification.notification_id.clone()),
            };
        }
    }
}

fn merge_notifications_and_collect_updates(
    runtime: &mut NotificationRuntimeState,
    notifications: Vec<Notification>,
) -> std::result::Result<MergeNotificationsOutcome, AnotherAccount> {
    let mut changed = false;
    let mut membership_modpack_ids: Vec<String> = Vec::new();

    for notification in notifications {
        let outcome = runtime.upsert(notification.clone())?;
        changed |= outcome.changed;

        // Gating on `changed` keeps a re-bootstrap of the same history from
        // re-emitting refreshes the renderer has already acted on.
        if outcome.changed
            && is_modpack_membership_notification(&notification)
            && let Some(resource_id) = notification.resource_id.as_deref()
            && !membership_modpack_ids.iter().any(|id| id == resource_id)
        {
            membership_modpack_ids.push(resource_id.to_string());
        }
    }

    Ok(MergeNotificationsOutcome {
        notifications_for_ui: changed.then(|| runtime.notifications_for_ui()),
        membership_modpack_ids,
    })
}

/// After `failures` refreshes in a row failed, how many checks to let pass
/// before the next try: 1, 3, 7, ... up to 31, so an unreachable server is
/// asked at most every 32 minutes instead of every minute.
fn token_refresh_ticks_to_skip(failures: u32) -> u32 {
    (1 << failures.min(5)) - 1
}

/// A connection that stayed open this long was healthy, so the next drop is
/// retried quickly again. One the server accepts and then drops at once keeps
/// backing off instead of being retried every second.
const WS_STABLE_CONNECTION: Duration = Duration::from_secs(30);

fn next_reconnect_attempt(previous: u32, connected_for: Option<Duration>) -> u32 {
    if connected_for.is_some_and(|uptime| uptime >= WS_STABLE_CONNECTION) {
        1
    } else {
        previous.saturating_add(1)
    }
}

fn reconnect_delay(attempt: u32) -> Duration {
    let secs = match attempt {
        0 | 1 => 1,
        2 => 2,
        3 => 5,
        4 => 10,
        5 => 30,
        _ => 60,
    };
    Duration::from_secs(secs)
}

fn is_modpack_membership_notification(notification: &Notification) -> bool {
    notification.notification_type.as_deref() == Some(MODPACK_MEMBERSHIP_NOTIFICATION_TYPE)
}

fn notification_identity_key(notification: &Notification) -> String {
    if is_update(notification)
        && let Some(resource_id) = notification.resource_id.as_deref()
    {
        return format!("modpack_sync:{resource_id}");
    }
    notification.notification_id.clone()
}

type NotificationSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn open_socket(request: Request) -> Result<NotificationSocket> {
    // The updater plugin builds rustls with a second crypto provider, and the socket
    // panics on two unless one is the default. An error means one already is.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let (socket, _) = tokio::time::timeout(WS_CONNECT_TIMEOUT, connect_async(request))
        .await
        .map_err(|_| anyhow!("notification websocket connect timed out"))??;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::{
        Notification, NotificationCursor, NotificationRuntimeState, QuadrantHost,
        QuadrantHostOptions, is_modpack_membership_notification,
        merge_notifications_and_collect_updates,
    };
    use quadrant_core::account::KEYRING_SERVICE;
    use serde_json::Value;
    use std::path::PathBuf;
    use tempfile::tempdir;

    #[test]
    fn failed_token_refreshes_back_off() {
        let skips: Vec<_> = (1..=7).map(super::token_refresh_ticks_to_skip).collect();
        assert_eq!(skips, [1, 3, 7, 15, 31, 31, 31]);
    }

    #[test]
    fn reconnects_back_off_until_a_connection_stays_up() {
        use super::{next_reconnect_attempt, reconnect_delay};
        use std::time::Duration;

        let mut attempt = 0;
        for _ in 0..6 {
            attempt = next_reconnect_attempt(attempt, Some(Duration::from_secs(1)));
        }
        assert_eq!(reconnect_delay(attempt), Duration::from_secs(60));
        assert_eq!(next_reconnect_attempt(attempt, None), 7);

        attempt = next_reconnect_attempt(attempt, Some(Duration::from_secs(45)));
        assert_eq!(reconnect_delay(attempt), Duration::from_secs(1));
    }

    fn notification(id: &str, unix: i64, read: bool) -> Notification {
        Notification {
            notification_id: id.to_string(),
            user_id: "u1".to_string(),
            notification_type: Some("invite_to_sync".to_string()),
            resource_id: None,
            message: "{\"simple_message\":\"hello\"}".to_string(),
            created_at: format!("2026-03-20T10:{unix:02}:00Z"),
            created_at_unix: unix,
            read,
        }
    }

    fn membership_notification(id: &str, unix: i64, resource_id: &str) -> Notification {
        Notification {
            notification_type: Some("modpack_membership".to_string()),
            resource_id: Some(resource_id.to_string()),
            message: "{\"notification_type\":\"modpack_membership\"}".to_string(),
            ..notification(id, unix, false)
        }
    }

    #[test]
    fn notification_merge_deduplicates_and_orders() {
        let mut state = NotificationRuntimeState::default();
        assert!(
            merge_notifications_and_collect_updates(
                &mut state,
                vec![notification("n1", 1, false), notification("n2", 2, false)]
            )
            .unwrap()
            .notifications_for_ui
            .is_some()
        );
        assert!(
            merge_notifications_and_collect_updates(&mut state, vec![notification("n1", 1, false)])
                .unwrap()
                .notifications_for_ui
                .is_none()
        );

        let notifications = state.notifications_for_ui();
        assert_eq!(notifications[0].notification_id, "n2");
        assert_eq!(
            state.cursor,
            NotificationCursor {
                created_at: Some("2026-03-20T10:02:00Z".to_string()),
                notification_id: Some("n2".to_string()),
            }
        );
    }

    #[test]
    fn notification_state_keeps_only_the_newest_history() {
        let mut state = NotificationRuntimeState::default();
        let total = super::NOTIFICATION_HISTORY_LIMIT + 5;
        merge_notifications_and_collect_updates(
            &mut state,
            (0..total)
                .rev()
                .map(|index| notification(&format!("n{index:04}"), index as i64, false))
                .collect(),
        )
        .unwrap();

        let notifications = state.notifications_for_ui();
        assert_eq!(notifications.len(), super::NOTIFICATION_HISTORY_LIMIT);
        assert_eq!(
            notifications[0].notification_id,
            format!("n{:04}", total - 1)
        );
        assert_eq!(notifications.last().unwrap().notification_id, "n0005");
        assert!(!state.mark_read("n0004"));
        assert!(state.mark_read("n0005"));
    }

    #[test]
    fn membership_notifications_are_told_apart_by_type() {
        assert!(is_modpack_membership_notification(
            &membership_notification("m1", 1, "pack-1")
        ));
        assert!(!is_modpack_membership_notification(&notification(
            "n1", 1, false
        )));
    }

    #[test]
    fn notification_merge_collects_each_membership_modpack_once() {
        let mut state = NotificationRuntimeState::default();
        let outcome = merge_notifications_and_collect_updates(
            &mut state,
            vec![
                membership_notification("m1", 1, "pack-1"),
                membership_notification("m2", 2, "pack-1"),
                membership_notification("m3", 3, "pack-2"),
            ],
        )
        .unwrap();
        assert_eq!(outcome.membership_modpack_ids, ["pack-1", "pack-2"]);

        let replayed = merge_notifications_and_collect_updates(
            &mut state,
            vec![membership_notification("m1", 1, "pack-1")],
        )
        .unwrap();
        assert!(replayed.membership_modpack_ids.is_empty());
    }

    #[test]
    fn host_options_default_to_compatible_keyring_name() {
        let options =
            QuadrantHostOptions::new(PathBuf::from("C:/quadrant"), "client", "secret", "api-key");
        assert_eq!(options.keyring_service_name, KEYRING_SERVICE);
    }

    #[test]
    fn config_commands_round_trip_through_the_host_store() {
        let temp_dir = tempdir().unwrap();
        let host = QuadrantHost::new(QuadrantHostOptions::new(
            temp_dir.path().to_path_buf(),
            "client",
            "secret",
            "api-key",
        ))
        .unwrap();

        host.set_config_value("custom", Value::String("value".to_string()))
            .unwrap();
        assert_eq!(
            host.get_config_value("custom").unwrap(),
            Some(Value::String("value".to_string()))
        );
    }

    #[test]
    fn notification_websocket_preserves_custom_api_base_path() {
        let api_base_url = "https://example.test/custom/api";
        let _api = crate::testing::ApiBase::set(api_base_url);
        let temp_dir = tempdir().unwrap();
        let mut options =
            QuadrantHostOptions::new(temp_dir.path().to_path_buf(), "client", "secret", "api-key");
        options.api_base_url = Some(api_base_url.to_string());
        let host = QuadrantHost::new(options).unwrap();

        let url = host
            .build_notification_ws_url(&NotificationCursor::default(), "connection")
            .unwrap();
        assert_eq!(url.scheme(), "wss");
        assert_eq!(url.path(), "/custom/api/account/notifications/ws");
    }

    #[test]
    fn host_new_materializes_defaults_and_mc_folder() {
        let temp_dir = tempdir().unwrap();
        let mc_folder = temp_dir.path().join("mc");
        let mut options =
            QuadrantHostOptions::new(temp_dir.path().to_path_buf(), "client", "secret", "api-key");
        options.mc_folder = Some(mc_folder.clone());
        let host = QuadrantHost::new(options).unwrap();

        assert_eq!(
            host.get_config_value("curseforge").unwrap(),
            Some(Value::Bool(true))
        );
        assert_eq!(
            host.get_config_value("mcFolder").unwrap(),
            Some(Value::String(mc_folder.to_string_lossy().to_string()))
        );
    }

    #[tokio::test]
    async fn a_refused_tls_handshake_is_an_error_not_a_panic() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("wss://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { drop(listener.accept().await.unwrap()) });

        let request = super::IntoClientRequest::into_client_request(url).unwrap();
        assert!(super::open_socket(request).await.is_err());
        server.await.unwrap();
    }
}
