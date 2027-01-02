//! The settings in `config.json`. Each is declared once, here: its key, its
//! type, its default and what settings sync does with it. The config a first
//! start writes, the cloud copy and every read follow from the declaration.

#[cfg(feature = "launcher")]
use crate::models::{EnvVar, GameWindow, GraphicsCard, GraphicsChoice, JavaChoice, WhilePlaying};
use crate::{config::get_mc_folder, providers::Provider, proxy::ProxyChoice};
use chrono::{DateTime, Days, Utc};
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value};
use uuid::Uuid;

mod channel;
mod filters;
mod library;

pub use channel::Channel;
pub use filters::SavedFilters;
pub use library::{LibraryOf, WhyOff};

/// The stored values by their keys.
pub type Values = Map<String, Value>;

/// What a setting can hold: anything that JSON can.
pub trait SettingValue: DeserializeOwned + Into<Value> {}

impl<T: DeserializeOwned + Into<Value>> SettingValue for T {}

/// One setting of the type `T`.
pub struct Setting<T: 'static> {
    pub key: &'static str,
    default: fn() -> T,
    initial: Option<fn() -> T>,
    sync: CloudSync,
    accepts: fn(&T) -> bool,
}

/// What settings sync does with a setting.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CloudSync {
    /// It stays on this computer.
    Never,
    /// It is synced, and changing it makes this computer's settings the newest.
    Edited,
    /// It is synced, but follows what the user looks at, which is no edit:
    /// counting it as one would push this computer's settings over another's.
    Followed,
}

impl<T: SettingValue> Setting<T> {
    /// A setting that is `default` while nothing of its type is stored.
    /// [`SettingsStore::initialize`](crate::ports::SettingsStore::initialize)
    /// stores the default, unless it is `None`.
    pub const fn new(key: &'static str, default: fn() -> T) -> Self {
        Self {
            key,
            default,
            initial: Some(default),
            sync: CloudSync::Never,
            accepts: |_| true,
        }
    }

    /// Stores `initial` at the first start instead of the default.
    const fn starting_as(mut self, initial: fn() -> T) -> Self {
        self.initial = Some(initial);
        self
    }

    /// Stores nothing at the first start.
    const fn left_unset(mut self) -> Self {
        self.initial = None;
        self
    }

    const fn synced(mut self) -> Self {
        self.sync = CloudSync::Edited;
        self
    }

    const fn synced_as_followed(mut self) -> Self {
        self.sync = CloudSync::Followed;
        self
    }

    /// Takes only the values that `accepts` says a reader can handle.
    const fn accepting(mut self, accepts: fn(&T) -> bool) -> Self {
        self.accepts = accepts;
        self
    }

    /// What the setting is while `stored` is what the config has for it.
    pub fn parse(&self, stored: Option<&Value>) -> T {
        stored
            .and_then(|value| T::deserialize(value).ok())
            .unwrap_or_else(self.default)
    }

    pub fn read(&self, values: &Values) -> T {
        self.parse(values.get(self.key))
    }

    /// Puts `value` among `values`. `None` takes the setting out.
    pub fn write(&self, values: &mut Values, value: T) {
        match value.into() {
            Value::Null => values.remove(self.key),
            value => values.insert(self.key.to_string(), value),
        };
    }
}

impl Setting<i64> {
    /// Counts `more` on top of what is stored.
    pub fn add(&self, values: &mut Values, more: i64) {
        let count = self.read(values);
        self.write(values, count + more);
    }
}

/// A [`Setting`] of any type.
pub trait AnySetting: Sync {
    fn key(&self) -> &'static str;
    /// Whether `value` has the setting's type.
    fn holds(&self, value: &Value) -> bool;
    /// Whether settings sync carries it.
    fn is_synced(&self) -> bool;
    /// Whether changing it makes this computer's settings the newest.
    fn moves_clock(&self) -> bool;
    /// Whether a reader can handle `value`. One typed by hand, or from a cloud
    /// copy that another client wrote, is stored only then.
    fn accepts(&self, value: &Value) -> bool;
    /// What [`SettingsStore::initialize`](crate::ports::SettingsStore::initialize)
    /// adds to `values`.
    fn missing_from(&self, values: &Values) -> Option<Value>;
}

impl<T: SettingValue> AnySetting for Setting<T> {
    fn key(&self) -> &'static str {
        self.key
    }

    fn holds(&self, value: &Value) -> bool {
        T::deserialize(value).is_ok()
    }

    fn is_synced(&self) -> bool {
        self.sync != CloudSync::Never
    }

    fn moves_clock(&self) -> bool {
        self.sync == CloudSync::Edited
    }

    fn accepts(&self, value: &Value) -> bool {
        T::deserialize(value).is_ok_and(|value| (self.accepts)(&value))
    }

    fn missing_from(&self, values: &Values) -> Option<Value> {
        if values.get(self.key).is_some_and(|value| self.holds(value)) {
            return None;
        }
        let initial = self.initial?().into();
        (!initial.is_null()).then_some(initial)
    }
}

macro_rules! settings {
    ($(
        $(#[doc = $doc:literal])* $(#[cfg($when:meta)])?
        $name:ident: $kind:ty = $setting:expr;
    )*) => {
        $(
            $(#[doc = $doc])* $(#[cfg($when)])?
            pub const $name: Setting<$kind> = $setting;
        )*

        static ALL: &[&dyn AnySetting] = &[$($(#[cfg($when)])? &$name),*];
    };
}

settings! {
    /// Whether mod icons are round rather than rounded squares.
    CLIP_ICONS: bool = Setting::new("clipIcons", || true).synced();
    /// When the news were last fetched, as RFC 3339.
    LAST_RSS_FETCHED: String = Setting::new("lastRSSfetched", || {
        let two_weeks_ago = Utc::now() - Days::new(14);
        two_weeks_ago.to_rfc3339()
    });
    CURSEFORGE: bool = Setting::new("curseforge", || true).synced();
    MODRINTH: bool = Setting::new("modrinth", || true).synced();
    /// Where a mod that both providers have is installed from, while both are
    /// on.
    PREFERRED_PROVIDER: Provider =
        Setting::new("preferredProvider", || Provider::Modrinth).synced();
    /// How many files CurseForge served, for the usage report.
    CURSEFORGE_USAGE: i64 = Setting::new("curseforgeUsage", || 0);
    /// How many files Modrinth served, for the usage report.
    MODRINTH_USAGE: i64 = Setting::new("modrinthUsage", || 0);
    DEV_MODE: bool = Setting::new("devMode", || false);
    /// Whether the names, usernames and email addresses of Quadrant IDs are
    /// kept off the screen. Only for this computer, which may be the one that
    /// streams.
    STREAMER_MODE: bool = Setting::new("streamerMode", || false);
    /// Names this installation in the usage report and to Quadrant Share.
    HARDWARE_ID: String = Setting::new("hardwareId", String::new)
        .starting_as(|| Uuid::now_v7().to_string());
    RSS_FEEDS: bool = Setting::new("rssFeeds", || true).synced();
    SILENT_NEWS: bool = Setting::new("silentNews", || false).synced();
    /// Whether a change to a synced modpack is pushed and a newer cloud copy
    /// installed without asking.
    AUTO_QUADRANT_SYNC: bool = Setting::new("autoQuadrantSync", || true).synced();
    SHOW_MODPACK_UPDATE_NOTIFICATIONS: bool =
        Setting::new("showModpackUpdateNotifications", || true);
    /// Whether the update check also lists the mods it finds nothing for.
    SHOW_UNUPGRADEABLE_MODS: bool = Setting::new("showUnupgradeableMods", || false).synced();
    /// Whether betas and alphas are offered like releases. What a pack's
    /// [`rules`](crate::rules) say about one mod counts first.
    MOD_PRERELEASES: bool = Setting::new("modPrereleases", || false).synced();
    /// The page of the Tauri app's older versions, by its place in the rail.
    LAST_PAGE: i64 = Setting::new("lastPage", || 0)
        .synced_as_followed()
        .accepting(|page| (0..=1000).contains(page));
    /// The page last picked in the rail.
    LAST_PAGE_NAME: Option<String> = Setting::new("lastPageName", || None)
        .synced_as_followed()
        .accepting(is_short);
    /// The language's code, or `None` for the system's, as
    /// [`language`](crate::language) finds it.
    LOCALE: Option<String> = Setting::new("locale", || None);
    /// Whether the system draws the title bar. Left unset at first, because the
    /// Tauri app takes that for yes on macOS.
    NATIVE_DECORATIONS: bool = Setting::new("nativeDecorations", || false).left_unset();
    /// In percent. A number as it was written, since a synced one may have a
    /// fraction.
    UI_SCALE: Number = Setting::new("uiScale", || 100.into())
        .synced()
        .accepting(|scale| {
            scale
                .as_f64()
                .is_some_and(|scale| (50.0..=200.0).contains(&scale))
        });
    /// The app's color theme. The Tauri app keeps the key without reading it.
    COLOR_THEME: Option<String> = Setting::new("colorTheme", || None)
        .synced()
        .accepting(is_short);
    /// The family everything is written in instead of the color theme's fonts.
    /// Only for this computer: another may not have it.
    FONT: Option<String> = Setting::new("font", || None);
    /// The family logs are written in instead of the system's monospace one.
    #[cfg(feature = "launcher")]
    LOG_FONT: Option<String> = Setting::new("logFont", || None);
    EXPERIMENTAL_FEATURES: bool = Setting::new("experimentalFeatures", || false).synced();
    /// Whether Prism Launcher's instances are listed and can be changed.
    PRISM_LAUNCHER: bool = Setting::new("prismLauncher", || true).synced();
    /// Where Prism Launcher keeps its data, when Quadrant doesn't find it.
    PRISM_LAUNCHER_FOLDER: Option<String> = Setting::new("prismLauncherFolder", || None);
    DONT_SHOW_USER_DATA_RECOMMENDATION: bool =
        Setting::new("dontShowUserDataRecommendation", || false);
    /// How many days a downloaded mod stays in the cache.
    CACHE_KEEP_ALIVE: i64 = Setting::new("cacheKeepAlive", || 30)
        .synced()
        .accepting(|days| (1..=3650).contains(days));
    SYNC_SETTINGS: bool = Setting::new("syncSettings", || true);
    /// Whether favorites, notes and tags are kept with the Quadrant ID. Synced, it
    /// would turn that on again on a computer where the user doesn't want it.
    SYNC_LIBRARY: bool = Setting::new("syncLibrary", || true);
    /// When a person last changed a synced setting here, as RFC 3339. A new
    /// installation has nothing to push, so an account's cloud copy is newer.
    LAST_SETTINGS_UPDATED: String =
        Setting::new("lastSettingsUpdated", || "1970-01-01T00:00:00+00:00".to_string())
            .accepting(|date| DateTime::parse_from_rfc3339(date).is_ok());
    MC_FOLDER: String = Setting::new("mcFolder", || {
        get_mc_folder()
            .ok()
            .flatten()
            .and_then(|path| path.into_os_string().into_string().ok())
            .unwrap_or_else(|| ".minecraft".to_string())
    });
    /// Left unset at first, because an old Quadrant kept it in a file of its
    /// own, which the app reads while this is unset.
    CHANNEL: Channel = Setting::new("channel", Channel::default).left_unset();
    /// The version that the updater last installed without being asked. It
    /// does that once for each, or one that fails would be tried at every start.
    UPDATE_TRIED: Option<String> = Setting::new("updateTried", || None);
    /// Where Quadrant is installed on this computer, under `quadrant`.
    APP_PATHS: Values = Setting::new("appPaths", Values::new).left_unset();
    /// Whether usage may be reported and modpacks shared. Off unless something
    /// says otherwise, because nobody agreed to it then.
    COLLECT_USER_DATA: bool = Setting::new("collectUserData", || false)
        .starting_as(|| true)
        .synced();
    /// The Minecraft version of the last install, for the next one to start
    /// from. An empty text is no choice, here and in the two below.
    LAST_USED_VERSION: Option<String> = Setting::new("lastUsedVersion", || None);
    LAST_USED_LOADER: Option<String> = Setting::new("lastUsedAPI", || None);
    LAST_USED_MODPACK: Option<String> = Setting::new("lastUsedModpack", || None);
    /// Whether the Minecraft password is asked for at each new session, rather
    /// than its key kept in this computer's keyring. quadrant-host's
    /// `minecraft` changes it, since turning it on forgets that key.
    #[cfg(feature = "launcher")]
    ASK_MINECRAFT_PASSWORD: bool =
        Setting::new("askMinecraftPassword", || false).left_unset();
    // How instances start that don't say otherwise. They are about this
    // computer, and some run programs, so none may ever be synced.
    #[cfg(feature = "launcher")]
    LAUNCHER_JAVA: JavaChoice =
        Setting::new("launcherJava", JavaChoice::default).left_unset();
    /// Folders in which the user has Javas, for `launcher::java::in_folder`.
    #[cfg(feature = "launcher")]
    JAVA_FOLDERS: Vec<String> = Setting::new("javaFolders", Vec::new).left_unset();
    /// In MB. Unset, the game or Java picks.
    #[cfg(feature = "launcher")]
    LAUNCHER_MIN_MEMORY: Option<u64> =
        Setting::new("launcherMinMemory", || None).accepting(is_memory);
    /// In MB. Unset, Quadrant or the game picks one that suits the computer.
    #[cfg(feature = "launcher")]
    LAUNCHER_MAX_MEMORY: Option<u64> =
        Setting::new("launcherMaxMemory", || None).accepting(is_memory);
    /// As typed: `launcher::options::split_arguments` reads it.
    #[cfg(feature = "launcher")]
    LAUNCHER_JVM_ARGS: String = Setting::new("launcherJvmArgs", String::new).left_unset();
    #[cfg(feature = "launcher")]
    LAUNCHER_GAME_ARGS: String = Setting::new("launcherGameArgs", String::new).left_unset();
    #[cfg(feature = "launcher")]
    LAUNCHER_ENV: Vec<EnvVar> = Setting::new("launcherEnv", Vec::new)
        .left_unset()
        .accepting(|env| env.iter().all(EnvVar::is_usable));
    /// What the game's own command is handed to, such as `gamemoderun`.
    #[cfg(feature = "launcher")]
    LAUNCHER_WRAPPER: String = Setting::new("launcherWrapper", String::new).left_unset();
    #[cfg(feature = "launcher")]
    LAUNCHER_PRE_LAUNCH: String = Setting::new("launcherPreLaunch", String::new).left_unset();
    #[cfg(feature = "launcher")]
    LAUNCHER_POST_EXIT: String = Setting::new("launcherPostExit", String::new).left_unset();
    #[cfg(feature = "launcher")]
    LAUNCHER_WINDOW: GameWindow = Setting::new("launcherWindow", GameWindow::default)
        .left_unset()
        .accepting(GameWindow::is_usable);
    #[cfg(feature = "launcher")]
    LAUNCHER_GRAPHICS: GraphicsChoice =
        Setting::new("launcherGraphics", GraphicsChoice::default).left_unset();
    #[cfg(feature = "launcher")]
    LAUNCHER_GRAPHICS_CARD: GraphicsCard =
        Setting::new("launcherGraphicsCard", GraphicsCard::default).left_unset();
    #[cfg(feature = "launcher")]
    LAUNCHER_WHILE_PLAYING: WhilePlaying =
        Setting::new("launcherWhilePlaying", WhilePlaying::default).left_unset();
    /// Whether the log shows as soon as a game starts.
    #[cfg(feature = "launcher")]
    LAUNCHER_OPEN_LOG: bool = Setting::new("launcherOpenLog", || false).left_unset();
    /// Whether a world is backed up before a game starts with other mods than it
    /// was last played with.
    #[cfg(feature = "launcher")]
    LAUNCHER_BACK_UP_WORLDS: bool = Setting::new("launcherBackUpWorlds", || true).left_unset();
    /// Whether Discord shows the game that runs. See quadrant-host's `discord`.
    DISCORD: bool = Setting::new("discord", || false).left_unset();
    /// The program of VisualVM on this computer.
    #[cfg(feature = "launcher")]
    LAUNCHER_VISUALVM: Option<String> = Setting::new("launcherVisualvm", || None);
    /// The folder of JProfiler on this computer.
    #[cfg(feature = "launcher")]
    LAUNCHER_JPROFILER: Option<String> = Setting::new("launcherJprofiler", || None);
    /// The folder that instances are in. Unset, it is the one in the data
    /// folder. quadrant-host's `move_instances` changes it with what is in it.
    #[cfg(feature = "launcher")]
    INSTANCES_FOLDER: Option<String> = Setting::new("instancesFolder", || None);
    /// How this computer reaches the network. quadrant-host's `set_proxy`
    /// changes it, since the password is in the keyring.
    PROXY: ProxyChoice = Setting::new("proxy", ProxyChoice::default)
        .left_unset()
        .accepting(|choice| match choice {
            ProxyChoice::Own(own) => own.is_usable(),
            ProxyChoice::System | ProxyChoice::None => true,
        });
    /// Whether Quadrant's own launcher is there for whoever has it: see
    /// quadrant-host's `launcher::gate`. Never synced, as the next one.
    LAUNCHER: bool = Setting::new("launcher", || true).left_unset();
    /// Whether modpacks are only played in Quadrant: see quadrant-host's `places`.
    LAUNCHER_ONLY: bool = Setting::new("launcherOnly", || false).left_unset();
    /// Whether the user was asked for that.
    #[cfg(feature = "launcher")]
    LAUNCHER_ONLY_OFFERED: bool = Setting::new("launcherOnlyOffered", || false).left_unset();
    /// Whether the user agreed to connect directly to those they play with, who
    /// see this computer's IP address then. Unset until they answered, which
    /// counts as no, and again after each sign-in, which can be somebody else's.
    /// It is about this computer's network, so it may never be synced.
    #[cfg(feature = "launcher")]
    PLAY_DIRECTLY: bool = Setting::new("playDirectly", || false).left_unset();
    /// What the list of modpacks is ordered by, which `entries::order` reads.
    ENTRY_ORDER: Option<String> = Setting::new("entryOrder", || None);
    /// The groups in that list and what is in them, for `entries::groups`. This
    /// and the next name what is on this computer, so they may never be synced.
    ENTRY_GROUPS: Values = Setting::new("entryGroups", Values::new).left_unset();
    /// The folders of the kinds of content that are folded on a modpack's page.
    FOLDED_CONTENT: Vec<String> = Setting::new("foldedContent", Vec::new).left_unset();
    /// The icons chosen for what is in the list, for `entries::icons`.
    ENTRY_ICONS: Values = Setting::new("entryIcons", Values::new).left_unset();
    /// Where each modpack goes, which `launcher::places` reads. It names what is
    /// on this computer, so it may never be synced.
    #[cfg(feature = "launcher")]
    PACK_PLACES: Values = Setting::new("packPlaces", Values::new).left_unset();
    /// What the user likes, for `favorites`, which says why settings sync leaves
    /// it out.
    FAVORITES: Vec<Value> = Setting::new("favorites", Vec::new).left_unset();
    /// Which of `FAVORITES` the account had after the last sync, for
    /// `account::library`.
    FAVORITES_SYNCED: String = Setting::new("favoritesSynced", String::new).left_unset();
    LIBRARY_OF: LibraryOf = Setting::new("libraryOf", LibraryOf::default).left_unset();
    SEARCH_FILTERS: SavedFilters =
        Setting::new("searchFilters", SavedFilters::default).left_unset();
    /// Whether the introduction to Quadrant was shown or skipped. Unset until
    /// the host decides it: a new data folder has it to come, one that was
    /// already in use does not. Only for this computer.
    INTRODUCTION_DONE: bool = Setting::new("introductionDone", || false).left_unset();
    /// Whether the introduction to friends and how they connect was shown or
    /// skipped. Shown the first time friends are, including on a computer that
    /// already had Quadrant. Only for this computer.
    FRIENDS_INTRODUCTION_DONE: bool =
        Setting::new("friendsIntroductionDone", || false).left_unset();
}

/// From what Java starts with to the 2 TB no computer has.
#[cfg(feature = "launcher")]
pub(crate) fn is_memory(megabytes: &Option<u64>) -> bool {
    megabytes.is_none_or(|megabytes| (16..=2 * 1024 * 1024).contains(&megabytes))
}

fn is_short(text: &Option<String>) -> bool {
    text.as_ref().is_some_and(|text| text.len() <= 256)
}

/// The setting declared for `key`.
pub fn find(key: &str) -> Option<&'static dyn AnySetting> {
    ALL.iter().copied().find(|setting| setting.key() == key)
}

/// Whether settings sync has to take `after` for newer than `before`.
pub fn is_edit(before: &Values, after: &Values) -> bool {
    ALL.iter()
        .filter(|setting| setting.moves_clock())
        .any(|setting| before.get(setting.key()) != after.get(setting.key()))
}

/// The first value of every setting that has none in `values`, or one of
/// another type. A setting whose being unset means something isn't among them.
pub(crate) fn missing_from(values: &Values) -> Values {
    ALL.iter()
        .filter_map(|setting| Some((setting.key().to_string(), setting.missing_from(values)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ports::SettingsStore as _, test_support::MemorySettings};
    use serde_json::json;

    #[test]
    fn every_key_is_declared_once() {
        let mut keys: Vec<_> = ALL.iter().map(|setting| setting.key()).collect();
        keys.sort();
        let count = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), count);
    }

    #[test]
    fn a_first_start_stores_every_default_in_one_write() {
        let store = MemorySettings::default();
        store.initialize().unwrap();

        assert_eq!(store.writes(), 1);
        let mut stored = store.entries().unwrap();
        // These differ between computers and starts.
        let id = stored.remove("hardwareId").unwrap();
        assert!(Uuid::parse_str(id.as_str().unwrap()).is_ok());
        assert!(stored.remove("lastRSSfetched").unwrap().is_string());
        let mc_folder = stored.remove("mcFolder").unwrap();
        #[cfg(target_os = "macos")]
        assert!(
            mc_folder
                .as_str()
                .unwrap()
                .ends_with("/Library/Application Support/minecraft")
        );
        #[cfg(not(target_os = "macos"))]
        assert!(mc_folder.as_str().unwrap().ends_with(".minecraft"));
        assert_eq!(
            Value::Object(stored),
            json!({
                "clipIcons": true,
                "curseforge": true,
                "modrinth": true,
                "preferredProvider": "modrinth",
                "curseforgeUsage": 0,
                "modrinthUsage": 0,
                "devMode": false,
                "streamerMode": false,
                "rssFeeds": true,
                "silentNews": false,
                "autoQuadrantSync": true,
                "showModpackUpdateNotifications": true,
                "showUnupgradeableMods": false,
                "modPrereleases": false,
                "lastPage": 0,
                "uiScale": 100,
                "experimentalFeatures": false,
                "prismLauncher": true,
                "dontShowUserDataRecommendation": false,
                "cacheKeepAlive": 30,
                "syncSettings": true,
                "syncLibrary": true,
                "lastSettingsUpdated": "1970-01-01T00:00:00+00:00",
                "collectUserData": true,
            })
        );
    }

    #[test]
    fn a_later_start_writes_nothing() {
        let store = MemorySettings::default();
        store.initialize().unwrap();
        let first = store.entries().unwrap();

        store.initialize().unwrap();

        assert_eq!(store.entries().unwrap(), first);
        assert_eq!(store.writes(), 1);
    }

    #[test]
    fn a_start_keeps_what_is_stored_and_replaces_what_has_another_type() {
        let kept = json!({
            "clipIcons": false,
            "uiScale": 114.6,
            "hardwareId": "fixed-id",
            "mcFolder": "/custom/minecraft",
            "collectUserData": false,
            "colorTheme": 3,
            "custom": { "of": "another version" },
        });
        let store = MemorySettings::with(kept.clone());
        store
            .edit(|values| {
                values.insert("curseforge".to_string(), json!("yes"));
                values.insert("cacheKeepAlive".to_string(), json!(null));
            })
            .unwrap();

        store.initialize().unwrap();

        let stored = store.entries().unwrap();
        for (key, value) in kept.as_object().unwrap() {
            assert_eq!(&stored[key], value, "{key}");
        }
        assert_eq!(stored["curseforge"], true);
        assert_eq!(stored["cacheKeepAlive"], 30);
    }

    #[test]
    fn a_setting_reads_as_its_default_while_nothing_of_its_type_is_stored() {
        for stored in [
            json!({}),
            json!({
                "curseforge": "yes",
                "autoQuadrantSync": null,
                "collectUserData": 1,
                "cacheKeepAlive": 1.5,
                "prismLauncherFolder": null,
                "colorTheme": 3,
                "hardwareId": false,
            }),
        ] {
            let store = MemorySettings::with(stored);
            assert!(store.get(&CURSEFORGE).unwrap());
            assert!(store.get(&AUTO_QUADRANT_SYNC).unwrap());
            assert!(!store.get(&COLLECT_USER_DATA).unwrap());
            assert_eq!(store.get(&CACHE_KEEP_ALIVE).unwrap(), 30);
            assert_eq!(store.get(&PRISM_LAUNCHER_FOLDER).unwrap(), None);
            assert_eq!(store.get(&COLOR_THEME).unwrap(), None);
            assert_eq!(store.get(&HARDWARE_ID).unwrap(), "");
        }
    }

    #[test]
    fn a_channel_is_read_by_its_old_names_and_any_other_text_is_stable() {
        for channel in Channel::ALL {
            assert_eq!(CHANNEL.parse(Some(&channel.into())), channel);
        }
        for (stored, channel) in [
            (Some(json!("gpui-preview")), Channel::Preview),
            (Some(json!("gpui-experimental")), Channel::Preview),
            (Some(json!("alpha")), Channel::Stable),
            (Some(json!("Preview")), Channel::Stable),
            (Some(json!(null)), Channel::Stable),
            (None, Channel::Stable),
        ] {
            assert_eq!(CHANNEL.parse(stored.as_ref()), channel, "{stored:?}");
        }
    }

    #[test]
    fn only_preferences_are_synced() {
        let synced = |key| find(key).is_some_and(|setting| setting.is_synced());
        for key in ["colorTheme", "uiScale", "collectUserData", "lastPageName"] {
            assert!(synced(key), "{key}");
        }
        for key in [
            "hardwareId",
            "curseforgeUsage",
            "modrinthUsage",
            "mcFolder",
            "prismLauncherFolder",
            "lastSettingsUpdated",
            "syncSettings",
            "channel",
            "updateTried",
            "appPaths",
            "searchFilters",
            "oauthState",
            "streamerMode",
            "proxy",
            "locale",
            "packPlaces",
            "launcherOnly",
            "javaFolders",
            "launcherOnlyOffered",
            "launcherBackUpWorlds",
            "discord",
        ] {
            assert!(!synced(key), "{key}");
        }
    }

    #[test]
    fn a_value_must_fit_what_the_readers_expect() {
        let accepts =
            |key: &str, value: &Value| find(key).is_some_and(|setting| setting.accepts(value));
        for (key, value) in [
            ("modrinth", json!(false)),
            ("uiScale", json!(100)),
            ("uiScale", json!(150.0)),
            ("uiScale", json!(50.5)),
            ("cacheKeepAlive", json!(30)),
            ("lastPage", json!(2)),
            ("lastPageName", json!("search")),
            ("colorTheme", json!("custom:mine")),
            ("collectUserData", json!(false)),
            ("mcFolder", json!("/elsewhere")),
            ("channel", json!("preview")),
            ("searchFilters", json!({ "openSource": true })),
        ] {
            assert!(accepts(key, &value), "{key} {value}");
        }
        for (key, value) in [
            ("modrinth", json!("yes")),
            ("clipIcons", json!(1)),
            ("uiScale", json!(10)),
            ("uiScale", json!(1e9)),
            ("uiScale", json!("100")),
            ("cacheKeepAlive", json!(0)),
            ("cacheKeepAlive", json!(-5)),
            ("cacheKeepAlive", json!(1.5)),
            ("lastPage", json!("1")),
            ("lastPage", json!(1001)),
            ("lastPageName", json!("x".repeat(257))),
            ("colorTheme", json!(null)),
            ("collectUserData", json!("true")),
            ("hardwareId", json!(7)),
            ("mcFolder", json!(null)),
            ("channel", json!("nightly")),
            ("searchFilters", json!({ "openSource": "yes" })),
            ("unheardOf", json!(true)),
        ] {
            assert!(!accepts(key, &value), "{key} {value}");
        }
    }
}
