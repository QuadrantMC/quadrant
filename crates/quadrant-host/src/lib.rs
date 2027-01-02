use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Once},
};

pub mod app_paths;
pub mod assistants;
mod config_store;
mod content;
mod entries;
mod events;
mod features;
mod keyring;
#[cfg(feature = "launcher")]
pub mod launcher;
mod library;
mod loopback;
#[cfg(feature = "launcher")]
pub mod minecraft;
mod modpacks;
mod mods;
mod network;
mod notifications;
mod pack_compare;
mod pack_files;
mod pack_history;
mod pack_mods;
mod pack_moves;
mod pack_pushes;
#[cfg(feature = "launcher")]
pub mod pack_repairs;
mod pack_server;
mod pack_updates;
mod places;
#[cfg(feature = "launcher")]
pub mod play_together;
mod prism;
mod recently_deleted;
mod session;
pub mod sign_in;
#[cfg(feature = "single-instance")]
pub mod single_instance;
mod social;
#[cfg(feature = "test-support")]
pub mod test_support;
#[cfg(test)]
mod testing;
pub mod updates;

use quadrant_core::{
    Result,
    account::{
        KEYRING_SERVICE,
        client::{AccountClient, AppCredentials},
        id::AccountInfo,
        notice::Notice,
        quadrant_settings_sync::SettingsPull,
    },
    content::ContentLocation,
    events::HostEvent,
    http::get_user_agent,
    install::modpack::delete_unfinished_modpacks,
    models::ModType,
    ports::SettingsStore as _,
    prism::{PrismInstance, PrismSyncPlan},
    proxy::ProxyChoice,
    settings::{self, LibraryOf, Setting, SettingValue, Values},
    telemetry::{AppInfo, get_telemetry_info, remove_telemetry, send_telemetry},
};
use serde_json::Value;
use tokio::sync::broadcast;
use uuid::Uuid;

pub use content::AbsentIn;
pub use entries::PackCopy;
pub use keyring::KeyringSecretStore;
pub use library::{LibraryState, NotesPlace};
pub use pack_compare::PackRef;
pub use pack_files::MadePack;
pub use pack_mods::{CheckedMod, UpdateOffer};
pub use places::OtherLaunchers;
pub use quadrant_core::error::{ErrorCode, user_facing};
pub use recently_deleted::PutBack;

use config_store::ConfigStore;
use content::{InstalledContent, settle_games};
use events::Events;
use features::Features;
use keyring::{Account, LAST_LOGIN};
use library::LibrarySync;
use notifications::Notifications;
use pack_pushes::PackPushes;
use pack_updates::PackUpdates;
use places::Places;
use prism::PrismLauncher;
use session::Session;
#[cfg(feature = "launcher")]
use {
    launcher::Launcher,
    minecraft::Minecraft,
    play_together::PlayTogether,
    quadrant_core::{account::minecraft::skins::Skins, launcher::shared::Shared},
};

static LOGGER_INIT: Once = Once::new();

/// What these say names the IP addresses of the user and of who they play with,
/// iroh's in every line and without `RUST_LOG` too. So they say nothing, whatever
/// that is. Each stands for all that begins with it.
const NAME_ADDRESSES: [&str; 9] = [
    "hyper_util",
    "igd_next",
    "iroh",
    "n0_",
    "netlink_",
    "netwatch",
    "noq",
    "portmapper",
    // The fields of spans, whoever has them.
    "tracing",
];

/// Logs all but that. A filter of the logger's own wouldn't do, since a longer
/// name in `RUST_LOG`, like `iroh::socket`, wins over it.
struct WithoutAddresses<L>(L);

impl<L: log::Log> log::Log for WithoutAddresses<L> {
    fn enabled(&self, about: &log::Metadata) -> bool {
        let target = about.target();
        !NAME_ADDRESSES.iter().any(|name| target.starts_with(name)) && self.0.enabled(about)
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            self.0.log(record);
        }
    }

    fn flush(&self) {
        self.0.flush();
    }
}

/// A data folder that was empty still has the introduction to show. One that
/// already had settings skips it, so an update doesn't put it in front of
/// somebody who has been using Quadrant.
fn remember_introduction(store: &ConfigStore, first_start: bool) -> Result<()> {
    if store.get_value(settings::INTRODUCTION_DONE.key)?.is_some() {
        return Ok(());
    }
    store.set(&settings::INTRODUCTION_DONE, !first_start)
}

fn start_logging() {
    let logger = colog::default_builder().build();
    let most = logger.filter();
    log::set_boxed_logger(Box::new(WithoutAddresses(logger))).expect("nothing else logs");
    log::set_max_level(most);
}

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
    /// What Quadrant is to Discord ([`DISCORD_APPLICATION_ID`]), without which
    /// games are never shown there.
    pub discord_application_id: Option<String>,
    /// Features to show whatever the server says, by their names.
    pub features: Vec<String>,
}

/// Quadrant's application in Discord's developer portal, which is public. Its
/// name is what Discord says is played.
pub const DISCORD_APPLICATION_ID: &str = match option_env!("QUADRANT_DISCORD_APP_ID") {
    Some(id) if !id.is_empty() => id,
    _ => "1581589058851708991",
};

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
            discord_application_id: None,
            features: development_features(),
        }
    }
}

/// What `QUADRANT_FEATURES` names, separated by commas. Only development builds
/// listen to it.
fn development_features() -> Vec<String> {
    let named = cfg!(debug_assertions).then(|| std::env::var("QUADRANT_FEATURES").ok());
    let named = named.flatten().unwrap_or_default();
    named
        .split(',')
        .map(|name| name.trim().to_string())
        .collect()
}

#[derive(Clone)]
pub struct QuadrantHost {
    inner: Arc<QuadrantHostInner>,
}

struct QuadrantHostInner {
    options: QuadrantHostOptions,
    config_store: ConfigStore,
    places: Places,
    prism: PrismLauncher,
    content: InstalledContent,
    pushes: Arc<PackPushes>,
    notifications: Arc<Notifications>,
    library: Arc<LibrarySync>,
    account: Arc<Account>,
    events: Events,
    features: Arc<Features>,
    #[cfg(feature = "launcher")]
    minecraft: Arc<Minecraft>,
    #[cfg(feature = "launcher")]
    launcher: Launcher,
    #[cfg(feature = "launcher")]
    play_together: PlayTogether,
    session: Arc<Session>,
}

impl QuadrantHost {
    pub fn new(options: QuadrantHostOptions) -> Result<Self> {
        #[cfg(feature = "launcher")]
        let shared = Shared::new(&options.data_dir);
        Self::with(
            options,
            #[cfg(feature = "launcher")]
            shared,
        )
    }

    fn with(
        options: QuadrantHostOptions,
        #[cfg(feature = "launcher")] shared: Shared,
    ) -> Result<Self> {
        LOGGER_INIT.call_once(start_logging);
        fs::create_dir_all(&options.data_dir)?;
        quadrant_core::http::set_backend_base_url_override(options.api_base_url.as_deref())?;

        let config_store = ConfigStore::open(options.data_dir.join(&options.config_store_name))?;
        // Before the defaults, which fill an empty file.
        let first_start = config_store.entries()?.is_empty();
        config_store.initialize()?;
        remember_introduction(&config_store, first_start)?;

        network::apply(&config_store, &options.keyring_service_name);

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
        let features = Arc::new(Features::new(
            config_store.clone(),
            events.clone(),
            &options.features,
        ));
        // Names this process to the API, which doesn't notify it of its own pushes.
        let connection_id = Uuid::now_v7().to_string();
        let pushes = Arc::new(PackPushes::new(
            account.clone(),
            config_store.clone(),
            events.clone(),
            connection_id.clone(),
        ));
        #[cfg(feature = "launcher")]
        let minecraft = Arc::new(Minecraft::new(
            account.clone(),
            KeyringSecretStore::new(options.keyring_service_name.clone()),
            config_store.clone(),
            Skins::new(&options.data_dir),
            options.user_agent.clone(),
        ));
        #[cfg(feature = "launcher")]
        let launcher = Launcher::new(
            launcher::instances(&options.data_dir, config_store.clone()),
            shared,
            config_store.clone(),
            events.clone(),
            minecraft.clone(),
            features.clone(),
            launcher::Discord::new(options.discord_application_id.clone()),
        );
        let places = Places::new(
            config_store.clone(),
            #[cfg(feature = "launcher")]
            launcher.clone(),
        );
        let prism = PrismLauncher::new(config_store.clone(), places.clone());

        let content = InstalledContent::new(
            config_store.clone(),
            places.clone(),
            prism.clone(),
            #[cfg(feature = "launcher")]
            launcher.clone(),
        );
        let notifications = Arc::new(Notifications::new(
            account.clone(),
            config_store.clone(),
            events.clone(),
            features.clone(),
            PackUpdates::new(
                account.clone(),
                config_store.clone(),
                events.clone(),
                pushes.clone(),
                content.clone(),
            ),
            options.user_agent.clone(),
            connection_id,
        ));

        let library = Arc::new(LibrarySync::new(
            account.clone(),
            config_store.clone(),
            events.clone(),
        ));

        Ok(Self {
            inner: Arc::new(QuadrantHostInner {
                content,
                places,
                prism,
                pushes,
                session: Arc::new(Session::new(
                    account.clone(),
                    config_store.clone(),
                    events.clone(),
                    notifications.clone(),
                    features.clone(),
                    library.clone(),
                    #[cfg(feature = "launcher")]
                    minecraft.clone(),
                    #[cfg(feature = "launcher")]
                    launcher.clone(),
                )),
                #[cfg(feature = "launcher")]
                minecraft,
                #[cfg(feature = "launcher")]
                launcher,
                #[cfg(feature = "launcher")]
                play_together: PlayTogether::new(&events),
                notifications,
                library,
                account,
                events,
                features,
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

    /// The signed-in account. What it says of the account's features decides
    /// from then on what is shown.
    pub async fn get_account_info(&self) -> Result<AccountInfo> {
        self.inner.session.account_info().await
    }

    /// The Minecraft accounts connected to the signed-in Quadrant ID.
    #[cfg(feature = "launcher")]
    pub fn minecraft(&self) -> &Minecraft {
        &self.inner.minecraft
    }

    /// Quadrant's own instances and their games.
    #[cfg(feature = "launcher")]
    pub fn launcher(&self) -> &Launcher {
        &self.inner.launcher
    }

    /// Whether the launcher is shown, which it never is in a build without it.
    /// [`Launcher::access`] also says whether it waits for a Quadrant ID.
    pub fn shows_launcher(&self) -> bool {
        #[cfg(feature = "launcher")]
        return self.launcher().is_shown();
        #[cfg(not(feature = "launcher"))]
        false
    }

    /// [`Self::shows_launcher`] for a process that is only here for a moment: asks
    /// the server first, unless it lately said that the account has it or, signed
    /// out, that everybody has.
    #[cfg(feature = "launcher")]
    pub async fn is_launcher_shown(&self) -> bool {
        let launcher = self.launcher();
        let has_it = launcher.access() != quadrant_core::events::LauncherAccess::Hidden;
        if !(has_it && launcher.answer_is_fresh())
            && let Err(error) = self.inner.session.ask_for_features().await
        {
            log::warn!("Couldn't ask which features there are: {error:#}");
        }
        launcher.is_shown()
    }

    /// Whether friends and what goes with them are shown.
    pub fn shows_social(&self) -> bool {
        self.inner.features.shows_social()
    }

    /// Whether `notice` is about something that is shown. The events only have
    /// such.
    pub fn shows_notice(&self, notice: &Notice) -> bool {
        !self.inner.features.hides(notice)
    }

    /// Whether playing together is shown, which it never is in a build without
    /// the launcher.
    pub fn shows_play_together(&self) -> bool {
        self.inner.features.shows_play_together()
    }

    /// [`Self::shows_social`] for a process that is only here for a moment: asks
    /// the server first, unless it lately said that the account has it.
    pub async fn is_social_shown(&self) -> bool {
        if !(self.shows_social() && self.inner.features.is_fresh())
            && let Err(error) = self.inner.session.account_info().await
        {
            log::warn!("Couldn't ask which features the account has: {error:#}");
        }
        self.shows_social()
    }

    /// Keeps [`Launcher::access`] right while nobody is signed in, for as long
    /// as the future is polled: what everybody has can be changed at any time.
    /// [`Self::start_background_workers`] does it for whoever is signed in.
    #[cfg(feature = "launcher")]
    pub async fn follow_features_of_all(&self) {
        self.inner.session.follow_features_of_all().await;
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<HostEvent> {
        self.inner.events.subscribe()
    }

    /// Starts watching notifications and keeping the settings synced and the
    /// access token fresh, for whoever is signed in until
    /// [`Self::stop_background_workers`].
    pub async fn start_background_workers(&self) -> Result<()> {
        self.inner.session.start_work().await;
        Ok(())
    }

    pub async fn stop_background_workers(&self) -> Result<()> {
        self.inner.session.stop_work().await;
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
        let (mut is_library, mut is_off) = (false, false);
        // Turning it on is what lets what is here go to whoever is signed in.
        let can_ask = !self.setting(&settings::SYNC_LIBRARY)? && self.inner.library.is_signed_in();
        let login = self.setting(&LAST_LOGIN)?.unwrap_or_default();
        self.inner.config_store.change(|values| {
            let library = |values: &Values| {
                let on = settings::SYNC_LIBRARY.read(values);
                (on, settings::FAVORITES.read(values))
            };
            let before = library(values);
            change(values);
            let after = library(values);
            is_library = before != after;
            is_off = before.0 && !after.0;
            if can_ask && !before.0 && after.0 {
                let of = settings::LIBRARY_OF.read(values);
                let of = LibraryOf {
                    asked: Some(login),
                    why_off: None,
                    ..of
                };
                settings::LIBRARY_OF.write(values, of);
            }
        })?;
        if is_off {
            self.inner.library.stopped();
        } else if is_library {
            self.inner.library.changed();
        }
        #[cfg(feature = "launcher")]
        self.inner.launcher.settings_changed();
        Ok(())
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

    /// Has every connection from now on take `choice`, at once and at each
    /// start. Without a `password` the one that is kept stays, as long as it is
    /// for the same proxy and name. Other processes follow at their next start.
    /// Waits for the system's keyring.
    pub fn set_proxy(&self, choice: ProxyChoice, password: Option<&str>) -> Result<()> {
        let keyring = &self.inner.options.keyring_service_name;
        network::set_proxy(&self.inner.config_store, keyring, choice, password)
    }

    pub fn get_minecraft_folder(&self) -> Result<PathBuf> {
        self.inner.config_store.minecraft_folder()
    }

    pub fn get_modpacks_folder(&self) -> Result<PathBuf> {
        Ok(self.get_minecraft_folder()?.join("modpacks"))
    }

    /// Prunes the shared mod cache by the `cacheKeepAlive` setting (days), and
    /// deletes for good what was deleted long ago or never got finished, and
    /// the points of modpacks' histories that are old.
    /// Hosts run it once in the background at launch; lookups never prune.
    pub async fn prune_mod_cache(&self) -> Result<()> {
        if let Err(error) = self.empty_recently_deleted().await {
            log::warn!("Couldn't empty what was recently deleted: {error:#}");
        }
        let mc_folder = self.get_minecraft_folder();
        if let Err(error) = mc_folder.and_then(|it| delete_unfinished_modpacks(&it)) {
            log::warn!("Couldn't delete what is left of imports: {error:#}");
        }
        if let Err(error) = self.tidy_histories().await {
            log::warn!("Couldn't tidy the histories of the modpacks: {error:#}");
        }
        settle_games(&self.inner.config_store);
        if let Err(error) = self.prune_pictures() {
            log::warn!("Couldn't look for pictures that nothing has: {error:#}");
        }
        #[cfg(feature = "launcher")]
        if let Err(error) = quadrant_core::launcher::screenshots::prune_thumbnails() {
            log::warn!("Couldn't delete old thumbnails: {error:#}");
        }
        quadrant_core::cache::init_cache(self.setting(&settings::CACHE_KEEP_ALIVE)?).await
    }

    /// The other launchers there are as the settings and
    /// [`Self::shows_launcher`] are now.
    pub fn other_launchers(&self) -> Result<OtherLaunchers> {
        self.inner.places.others()
    }

    /// Lists Prism instances, or nothing when Prism is none of
    /// [`Self::other_launchers`] or not installed.
    pub fn get_prism_instances(&self) -> Result<Vec<PrismInstance>> {
        self.inner.prism.instances()
    }

    /// Fails with `Forbidden` while the `prismLauncher` setting is off and with
    /// `LauncherOnly` while the user only plays in Quadrant, as does everything
    /// else that acts on an instance.
    pub async fn apply_modpack_to_prism_instance(
        &self,
        name: String,
        instance_id: String,
    ) -> Result<()> {
        self.inner.prism.apply(&name, &instance_id).await?;
        settle_games(&self.inner.config_store);
        Ok(())
    }

    /// What applying the named modpack would change about each listed
    /// instance's components, so a frontend can show the move without knowing
    /// the component rules. Nothing while the feature is off, and no network.
    pub async fn get_prism_sync_plans(&self, name: String) -> Result<Vec<PrismSyncPlan>> {
        self.inner.prism.sync_plans(&name).await
    }

    pub fn detach_prism_instance(&self, instance_id: String) -> Result<()> {
        self.inner.prism.detach(&instance_id)?;
        settle_games(&self.inner.config_store);
        Ok(())
    }

    /// Every place installed resource packs and shader packs can live: the
    /// Minecraft folder and one location per Prism instance while those are
    /// among [`Self::other_launchers`], and one per instance of Quadrant's own
    /// while the launcher is shown.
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

    /// Signs out: asks the server to end the session, then deletes the local
    /// tokens. A server that can't be reached or refuses doesn't keep the user
    /// signed in here.
    pub async fn clear_account_token(&self) -> Result<()> {
        // While the account can still say that it leaves.
        #[cfg(feature = "launcher")]
        self.stop_playing_together().await;
        self.inner.session.sign_out().await
    }

    pub async fn oauth2_login(
        &self,
        code: String,
        redirect_uri: String,
        code_verifier: Option<String>,
    ) -> Result<()> {
        #[cfg(feature = "launcher")]
        self.stop_playing_together().await;
        self.inner
            .session
            .sign_in(&code, &redirect_uri, code_verifier.as_deref())
            .await
    }

    pub async fn read_notification(&self, notification_id: String) -> Result<()> {
        self.inner.notifications.read(&notification_id).await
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Fixture, Folders, PACK};
    use httpmock::Method::{GET, POST};
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn no_wish_for_logs_gets_those_with_addresses() {
        let mut logger = colog::basic_builder();
        logger.parse_filters("debug,iroh=trace,iroh::socket=trace,noq_udp=trace");
        let logger = WithoutAddresses(logger.build());
        let says = |target| {
            let mut about = log::Metadata::builder();
            about.level(log::Level::Debug).target(target);
            log::Log::enabled(&logger, &about.build())
        };
        for target in [
            "igd_next::aio::tokio",
            "iroh",
            "iroh::socket",
            "iroh::socket::remote_map",
            "iroh_relay::client",
            "noq_udp",
            "tracing::span",
        ] {
            assert!(!says(target), "{target}");
        }
        assert!(says("quadrant_host::play_together"));
    }

    #[test]
    fn host_options_default_to_compatible_keyring_name() {
        let options =
            QuadrantHostOptions::new(PathBuf::from("C:/quadrant"), "client", "secret", "api-key");
        assert_eq!(options.keyring_service_name, KEYRING_SERVICE);
    }

    #[test]
    fn a_new_host_stores_the_defaults_and_the_minecraft_folder_it_is_given() {
        let folders = Folders::new();
        let mc_folder = folders.path().join("mc");
        let mut options =
            QuadrantHostOptions::new(folders.path().join("new"), "client", "secret", "api-key");
        options.mc_folder = Some(mc_folder.clone());
        let host = QuadrantHost::new(options).unwrap();

        assert_eq!(
            host.get_config_value("curseforge").unwrap(),
            Some(json!(true))
        );
        assert_eq!(host.get_minecraft_folder().unwrap(), mc_folder);
    }

    #[test]
    fn a_first_start_still_has_the_introduction_to_show() {
        let folders = Folders::new();
        let options =
            QuadrantHostOptions::new(folders.path().join("fresh"), "client", "secret", "api-key");
        let host = QuadrantHost::new(options).unwrap();

        assert!(!host.setting(&settings::INTRODUCTION_DONE).unwrap());
        assert!(!host.setting(&settings::FRIENDS_INTRODUCTION_DONE).unwrap());
    }

    #[test]
    fn an_existing_data_folder_skips_the_introduction() {
        let folders = Folders::new();
        let host = folders.host();

        assert!(host.setting(&settings::INTRODUCTION_DONE).unwrap());
        assert!(!host.setting(&settings::FRIENDS_INTRODUCTION_DONE).unwrap());
    }

    #[test]
    fn a_later_start_keeps_whether_the_introduction_was_shown() {
        let folders = Folders::new();
        let data = folders.path().join("fresh");
        let options = || QuadrantHostOptions::new(data.clone(), "client", "secret", "api-key");
        let host = QuadrantHost::new(options()).unwrap();
        host.set_config_value("introductionDone", json!(true))
            .unwrap();
        drop(host);

        let host = QuadrantHost::new(options()).unwrap();
        assert!(host.setting(&settings::INTRODUCTION_DONE).unwrap());
    }

    #[test]
    fn a_config_value_stays_until_it_is_removed() {
        let folders = Folders::new();
        let host = folders.host();
        host.set_config_value("custom", json!("value")).unwrap();
        assert_eq!(
            host.get_config_value("custom").unwrap(),
            Some(json!("value"))
        );

        host.remove_config_value("custom").unwrap();
        assert_eq!(host.get_config_value("custom").unwrap(), None);
    }

    #[test]
    fn a_synced_setting_changed_here_is_newer_than_the_cloud_copy() {
        let folders = Folders::new();
        let host = folders.host();
        let clock = || host.setting(&settings::LAST_SETTINGS_UPDATED).unwrap();
        let before = clock();

        host.set_config_value("silentNews", json!(true)).unwrap();
        assert_ne!(clock(), before);

        folders.set(&settings::LAST_SETTINGS_UPDATED, before.clone());
        host.remove_config_value("silentNews").unwrap();
        assert_ne!(clock(), before);
    }

    /// As after `quadrantmc settings unset`, while the app that wrote the defaults
    /// still runs.
    #[tokio::test]
    async fn an_unset_setting_counts_as_its_default() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let host = &fixture.host;
        let settings = fixture.server.mock(|when, then| {
            when.method(GET).path("/quadrant/settings_sync/get");
            then.status(200).json_body(json!({
                "settings": "{}",
                "sync_date": "2100-01-01T00:00:00+00:00",
            }));
        });
        let lookup = fixture.server.mock(|when, then| {
            when.method(POST).path("/v2/version_files");
            then.status(200).json_body(json!({}));
        });
        for key in ["autoQuadrantSync", "syncSettings", "modrinth"] {
            host.remove_config_value(key).unwrap();
        }
        // Nothing stands in for CurseForge here.
        host.set_config_value("curseforge", json!(false)).unwrap();

        fixture.install_file("picked", ModType::Mod).await;
        assert_eq!(pushes.count(), 1);

        host.start_background_workers().await.unwrap();
        while settings.calls_async().await == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        host.stop_background_workers().await.unwrap();

        fs::write(fixture.folders.pack_file("unknown.jar"), b"jar").unwrap();
        host.identify_modpack(PACK.to_string()).await.unwrap();
        lookup.assert();
    }

    /// Moving the clock to now instead would push the copy just pulled back over
    /// what another machine changes meanwhile.
    #[tokio::test]
    async fn settings_pulled_from_the_cloud_keep_the_cloud_copys_clock() {
        let fixture = Fixture::new();
        fixture.server.mock(|when, then| {
            when.method(GET).path("/quadrant/settings_sync/get");
            then.status(200).json_body(json!({
                "settings": json!({ "silentNews": true }).to_string(),
                "sync_date": "2100-01-01T00:00:00+00:00",
            }));
        });

        let pull = fixture.host.get_quadrant_settings().await.unwrap();

        assert_eq!(pull, SettingsPull::Applied);
        let stored = |key| fixture.host.get_config_value(key).unwrap();
        assert_eq!(stored("silentNews"), Some(json!(true)));
        assert_eq!(
            stored("lastSettingsUpdated"),
            Some(json!("2100-01-01T00:00:00+00:00"))
        );
    }
}
