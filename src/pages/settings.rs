//! The Settings page.
//!
//! Its sections and the search through them are in [`index`], and what a row
//! looks like in `setting_rows`.
//!
//! The update channel shows while the self-updater runs (feature `updater`).
//! The language, UI scale, color theme, fonts, icon shape and window decorations
//! are [`Prefs`], which apply to the whole window at once. The proxy and the
//! folder of the games aren't only settings, so their parts of the page change
//! them through the host. How games start is the launcher's own form.

mod assistants;
#[cfg(feature = "launcher")]
mod folder;
mod fonts;
mod index;
mod network;

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, accesskit::Role, div, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{
    events::HostEvent,
    providers::Provider,
    settings::{self, Setting, WhyOff},
};
use quadrant_host::{LibraryState, QuadrantHost};

use crate::social;
use crate::{
    assets::MdIcon,
    autostart::Autostart,
    backend::{Backend, then},
    color_theme::{self, ThemeId, Themes},
    dialog::{self, Ask},
    events::{HostEvents, SettingsChanged},
    i18n::{Locale, describe, t, t_count, t_with},
    launcher,
    loadable::Loadable,
    local_packs::LocalPacks,
    motion::{PART, arriving},
    notifications, oobe,
    ops::{self, Ended, InFlight},
    pages::{
        account::TERMS_URL,
        setting_rows::{self, Row},
    },
    prefs::{self, Prefs},
    snackbar::{self, SnackbarKind},
    theme::{self, Colors, Tone},
    widgets::{self, Choice, Glow, Picker},
};
use index::{Index, Section};

const PUBLIC_USAGE_URL: &str = "https://usequadrant.dev/usage";
const PRIVACY_URL: &str = "https://usequadrant.dev/privacy";
const TRANSLATE_URL: &str = "https://translate.usequadrant.dev";
const CONTACT_EMAIL: &str = "help@usequadrant.dev";
/// The runtime the version line names, and its version.
const RUNTIME: (&str, &str) = ("GPUI", "0.3.0");

/// Every on/off setting and what the page calls it.
macro_rules! toggles {
    ($($(#[$attribute:meta])* $toggle:ident { setting: $setting:ident, label: $label:expr },)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Toggle {
            $($(#[$attribute])* $toggle,)*
        }

        impl Toggle {
            pub const ALL: [Toggle; [$($(#[$attribute])* ()),*].len()] =
                [$($(#[$attribute])* Toggle::$toggle),*];

            pub fn setting(self) -> &'static Setting<bool> {
                match self {
                    $($(#[$attribute])* Toggle::$toggle => &settings::$setting,)*
                }
            }

            fn label(self) -> SharedString {
                match self {
                    $($(#[$attribute])* Toggle::$toggle => $label,)*
                }
            }
        }
    };
}

toggles! {
    CollectData { setting: COLLECT_USER_DATA, label: t("collectData") },
    ClipIcons { setting: CLIP_ICONS, label: t("clipIcons") },
    CurseForge { setting: CURSEFORGE, label: "CurseForge".into() },
    Modrinth { setting: MODRINTH, label: "Modrinth".into() },
    NativeDecorations { setting: NATIVE_DECORATIONS, label: t("nativeDecorations") },
    AutoQuadrantSync { setting: AUTO_QUADRANT_SYNC, label: t("autoQuadrantSync") },
    ModpackUpdateNotifications {
        setting: SHOW_MODPACK_UPDATE_NOTIFICATIONS,
        label: t("showModpackUpdateNotifications")
    },
    SyncSettings { setting: SYNC_SETTINGS, label: t("quadrantSettingsSync") },
    SyncLibrary { setting: SYNC_LIBRARY, label: t("syncLibrary") },
    StreamerMode { setting: STREAMER_MODE, label: t("streamerMode") },
    ShowUnupgradeableMods { setting: SHOW_UNUPGRADEABLE_MODS, label: t("showUnupgradeableMods") },
    ModPrereleases { setting: MOD_PRERELEASES, label: t("modPrereleases") },
    Launcher { setting: LAUNCHER, label: t("launcher") },
    LauncherOnly { setting: LAUNCHER_ONLY, label: t("launcherOnly") },
    Discord { setting: DISCORD, label: t("discord") },
    PrismLauncher { setting: PRISM_LAUNCHER, label: t("prismLauncher") },
    #[cfg(feature = "launcher")]
    PlayDirectly { setting: PLAY_DIRECTLY, label: t("playDirectly") },
    ExperimentalFeatures { setting: EXPERIMENTAL_FEATURES, label: t("experimentalFeatures") },
    DevMode { setting: DEV_MODE, label: t("devMode") },
}

impl Toggle {
    /// What its name leaves open.
    fn hint(self) -> Option<SharedString> {
        match self {
            Self::StreamerMode => Some(t("streamerModeHint")),
            Self::Launcher => Some(t("launcherHint")),
            Self::LauncherOnly => Some(t("launcherOnlyHint")),
            Self::Discord => Some(t("discordHint")),
            #[cfg(feature = "launcher")]
            Self::PlayDirectly => Some(t("playDirectlyHint")),
            // Linux changes the open window.
            Self::NativeDecorations if !cfg!(target_os = "linux") => Some(t("afterRelaunch")),
            _ => None,
        }
    }
}

/// What the page shows, read from the host's config.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub mc_folder: String,
    /// Whether that is where the platform has it.
    pub is_default_mc_folder: bool,
    /// `None` while Quadrant finds the Prism Launcher folder itself.
    pub prism_folder: Option<String>,
    pub preferred_provider: Provider,
    /// What the last sync of favorites and notes found.
    pub library: LibraryState,
    pub is_signed_in: bool,
    /// By `toggle as usize`.
    pub toggles: [bool; Toggle::ALL.len()],
}

impl Settings {
    pub fn read(host: &QuadrantHost) -> anyhow::Result<Self> {
        let values = host.config_values()?;
        let mc_folder: String = settings::MC_FOLDER.read(&values);
        let default = quadrant_core::config::get_mc_folder()?;
        Ok(Self {
            is_default_mc_folder: default.is_some_and(|folder| folder == Path::new(&mc_folder)),
            mc_folder,
            prism_folder: settings::PRISM_LAUNCHER_FOLDER.read(&values),
            preferred_provider: settings::PREFERRED_PROVIDER.read(&values),
            library: host.library_state(),
            is_signed_in: host.account().is_signed_in().unwrap_or(false),
            toggles: Toggle::ALL.map(|toggle| toggle.setting().read(&values)),
        })
    }

    pub fn get(&self, toggle: Toggle) -> bool {
        self.toggles[toggle as usize]
    }

    /// Shows what isn't a folder as `op` leaves it.
    fn show(&mut self, op: &Op) {
        match op {
            Op::Set(toggle, on) => self.toggles[*toggle as usize] = *on,
            Op::Prefer(provider) => self.preferred_provider = *provider,
            Op::DeleteLibrary => self.toggles[Toggle::SyncLibrary as usize] = false,
            Op::MinecraftFolder(_) | Op::PrismFolder(_) => {}
        }
    }
}

/// A change to the settings.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Set(Toggle, bool),
    /// Where to install a mod from that both providers have.
    Prefer(Provider),
    /// A folder to use, or `None` for the platform's `.minecraft`.
    MinecraftFolder(Option<PathBuf>),
    /// A folder to use, or `None` to find it automatically.
    PrismFolder(Option<PathBuf>),
    /// Deletes favorites, notes and tags from the Quadrant ID, which turns
    /// syncing them off.
    DeleteLibrary,
}

impl Op {
    /// The setting it changes.
    fn key(&self) -> &'static str {
        match self {
            Op::Set(toggle, _) => toggle.setting().key,
            Op::Prefer(_) => settings::PREFERRED_PROVIDER.key,
            Op::MinecraftFolder(_) => settings::MC_FOLDER.key,
            Op::PrismFolder(_) => settings::PRISM_LAUNCHER_FOLDER.key,
            Op::DeleteLibrary => Toggle::SyncLibrary.setting().key,
        }
    }
}

impl ops::Op for Op {
    type Done = ();

    /// Changes to different settings run side by side.
    fn waits_for(&self, running: &Self) -> bool {
        self.key() == running.key()
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<()> {
        match self {
            Op::Set(toggle, on) => {
                host.change_settings(|values| toggle.setting().write(values, on))?;
                // The choice is kept even when the telemetry server can't be
                // reached, and the failure reported.
                match (toggle, on) {
                    (Toggle::CollectData, true) => host.send_telemetry().await,
                    (Toggle::CollectData, false) => host.remove_telemetry().await,
                    _ => Ok(()),
                }
            }
            Op::Prefer(provider) => host.change_settings(|values| {
                settings::PREFERRED_PROVIDER.write(values, provider);
            }),
            Op::MinecraftFolder(folder) => {
                let folder = match folder {
                    Some(folder) => folder,
                    None => quadrant_core::config::get_mc_folder()?.ok_or(anyhow::Error::from(
                        quadrant_host::ErrorCode::NoMinecraftFolder,
                    ))?,
                };
                let folder = folder.to_string_lossy().into_owned();
                host.change_settings(|values| settings::MC_FOLDER.write(values, folder))
            }
            Op::PrismFolder(folder) => {
                let folder = folder.map(|folder| folder.to_string_lossy().into_owned());
                host.change_settings(|values| settings::PRISM_LAUNCHER_FOLDER.write(values, folder))
            }
            Op::DeleteLibrary => host.clear_library().await,
        }
    }

    fn ended(&self, result: &Result<(), SharedString>, cx: &mut App) {
        match result {
            Err(error) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
            Ok(()) if *self == Op::DeleteLibrary => {
                snackbar::show(cx, SnackbarKind::Success, t("libraryDeleted"));
            }
            Ok(()) => {}
        }
        // Some settings change more than this page.
        Prefs::reload(cx);
        notifications::reload(cx);
        if let Op::MinecraftFolder(_) = self {
            LocalPacks::changed(cx);
        }
    }
}

pub struct SettingsPage {
    index: Index,
    settings: Loadable<Settings>,
    /// Counts the reads of the settings, so only the newest one's answer shows.
    reads: usize,
    ops: Entity<InFlight<Op>>,
    /// The last change asked for to each setting that a running op still
    /// changes.
    waiting: Vec<Op>,
    /// Whether the login item is registered, read from the OS; `None`
    /// where this platform has none.
    autostart: Option<bool>,
    language: Picker<Option<Locale>>,
    color_theme: Picker<ThemeId>,
    fonts: Entity<fonts::Fonts>,
    preferred_provider: Picker<Provider>,
    network: Entity<network::Network>,
    assistants: Entity<assistants::AssistantSwitches>,
    #[cfg(feature = "launcher")]
    launcher: Entity<super::instances::defaults::LauncherDefaults>,
    #[cfg(feature = "launcher")]
    games_import: Entity<super::instances::games_import::GamesImport>,
    #[cfg(feature = "launcher")]
    folder: Entity<folder::Folder>,
}

/// The system's language first, which it says in the language in use.
fn listed_languages() -> Vec<Choice<Option<Locale>>> {
    let system = Locale::parse(None).native_name();
    let system = Choice::new(t_with("systemLanguage", &[("language", system)]), None);
    let named = Locale::all()
        .iter()
        .copied()
        .map(|locale| Choice::new(locale.native_name(), Some(locale)));
    std::iter::once(system).chain(named).collect()
}

fn listed_themes(cx: &App) -> Vec<Choice<ThemeId>> {
    Themes::global(cx)
        .all()
        .map(|theme| Choice::new(theme.name.clone(), theme.id.clone()))
        .collect()
}

/// The theme in use, which isn't the chosen one when that is missing here.
fn shown_theme(cx: &App) -> ThemeId {
    let chosen = &Prefs::global(cx).color_theme;
    Themes::global(cx).resolve(chosen).id.clone()
}

/// Puts a fresh scan of the user's themes in place and shows the chosen
/// theme as it now reads.
fn rescanned(themes: Themes, cx: &mut App) {
    cx.set_global(themes);
    Prefs::global(cx).clone().show_look(cx);
}

fn ask_to_delete_library(window: &mut Window, cx: &mut Context<SettingsPage>) {
    let page = cx.weak_entity();
    Ask::destructive(t("deleteLibraryTitle"), t("delete")).open(
        dialog::text(t("deleteLibraryText")),
        move |_, cx| {
            let _ = page.update(cx, |page, cx| page.run(Op::DeleteLibrary, cx));
        },
        window,
        cx,
    );
}

impl SettingsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Settings sync can change keys behind the page's back.
        cx.subscribe(
            &HostEvents::global(cx),
            |this, _, _: &SettingsChanged, cx| {
                this.reload(false, cx);
                #[cfg(feature = "launcher")]
                this.games_import
                    .update(cx, |import, cx| import.refresh(cx));
            },
        )
        .detach();
        cx.subscribe(
            &HostEvents::global(cx),
            |this: &mut Self, _, event: &HostEvent, cx| {
                if matches!(event, HostEvent::AccountChanged | HostEvent::LibraryChanged) {
                    this.reload(false, cx);
                }
            },
        )
        .detach();
        #[cfg(feature = "launcher")]
        launcher::observe(cx, |this: &mut Self, cx| {
            // Another process may have changed `launcherOnly`.
            this.reload(false, cx);
            // Whether there are any to import may depend on that.
            this.games_import
                .update(cx, |import, cx| import.refresh(cx));
        });
        social::observe(cx, |_: &mut Self, cx| cx.notify());
        let ops = InFlight::follow(cx);
        cx.subscribe(&ops, |this: &mut Self, _, ended: &Ended<Op>, cx| {
            let key = ended.op.key();
            if let Some(place) = this.waiting.iter().position(|op| op.key() == key) {
                InFlight::start(this.waiting.remove(place), cx);
            }
            // It lists what is in that folder.
            #[cfg(feature = "launcher")]
            if [
                Toggle::PrismLauncher.setting().key,
                settings::PRISM_LAUNCHER_FOLDER.key,
            ]
            .contains(&key)
            {
                this.games_import
                    .update(cx, |import, cx| import.start_over(cx));
            }
            this.reload(false, cx);
        })
        .detach();
        // Settings sync and the zoom shortcuts change these too.
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            let chosen = Prefs::global(cx).chosen_locale;
            this.language.offer(listed_languages(), &chosen, window, cx);
            this.color_theme.select(&shown_theme(cx), window, cx);
            cx.notify();
        })
        .detach();
        cx.observe_global_in::<Themes>(window, |this, window, cx| {
            this.color_theme
                .offer(listed_themes(cx), &shown_theme(cx), window, cx);
            cx.notify();
        })
        .detach();
        let chosen_locale = Prefs::global(cx).chosen_locale;
        let language = Picker::new(
            listed_languages(),
            &chosen_locale,
            Prefs::set_locale,
            window,
            cx,
        );
        let color_theme = Picker::new(
            listed_themes(cx),
            &shown_theme(cx),
            Prefs::set_color_theme,
            window,
            cx,
        );
        let this = cx.weak_entity();
        let preferred_provider = Picker::new(
            Provider::available()
                .iter()
                .map(|provider| Choice::new(provider.label(), *provider))
                .collect(),
            &Provider::Modrinth,
            move |provider, cx| {
                let _ = this.update(cx, |this, cx| this.run(Op::Prefer(provider), cx));
            },
            window,
            cx,
        );
        let fonts = cx.new(|cx| fonts::Fonts::new(window, cx));
        cx.observe(&fonts, |_, _, cx| cx.notify()).detach();
        let assistants = cx.new(assistants::AssistantSwitches::new);
        cx.observe(&assistants, |_, _, cx| cx.notify()).detach();
        #[cfg(feature = "launcher")]
        let launcher = cx.new(super::instances::defaults::LauncherDefaults::new);
        #[cfg(feature = "launcher")]
        cx.observe(&launcher, |_, _, cx| cx.notify()).detach();
        let mut page = Self {
            index: Index::new(window, cx),
            settings: Loadable::Idle,
            reads: 0,
            ops,
            waiting: Vec::new(),
            autostart: Autostart::global(cx).map(Autostart::is_enabled),
            language,
            color_theme,
            fonts,
            preferred_provider,
            network: cx.new(|cx| network::Network::new(window, cx)),
            assistants,
            #[cfg(feature = "launcher")]
            launcher,
            #[cfg(feature = "launcher")]
            games_import: {
                let import = cx.new(super::instances::games_import::GamesImport::new);
                cx.observe(&import, |_, _, cx| cx.notify()).detach();
                import
            },
            #[cfg(feature = "launcher")]
            folder: cx.new(folder::Folder::new),
        };
        page.reload(true, cx);
        page
    }

    /// Whether a change waits for another one, or the games' folder moves.
    #[cfg_attr(not(feature = "launcher"), expect(unused_variables))]
    pub fn is_working(&self, cx: &App) -> bool {
        #[cfg(feature = "launcher")]
        if self.folder.read(cx).is_working() {
            return true;
        }
        !self.waiting.is_empty()
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.index.focus_search(window, cx);
    }

    /// Shows what a search for `text` finds.
    #[cfg(all(feature = "screenshot", feature = "launcher"))]
    pub fn preview_search(&self, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.index.preview_search(text, window, cx);
    }

    /// Reads the settings again, now that the page is shown again, and the
    /// user's themes, which may have changed in their folder meanwhile.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.reload(true, cx);
        self.network.update(cx, |network, cx| network.reload(cx));
        self.assistants.update(cx, |it, cx| it.reload(cx));
        #[cfg(feature = "launcher")]
        self.games_import
            .update(cx, |import, cx| import.refresh(cx));
        #[cfg(feature = "launcher")]
        self.folder.update(cx, |folder, cx| folder.reload(cx));
        #[cfg(feature = "launcher")]
        self.launcher
            .update(cx, |launcher, cx| launcher.revalidate(cx));
    }

    /// Reads the settings, and with `rescan` the themes folder. Config
    /// changes don't rescan: no theme file is in the config.
    fn reload(&mut self, rescan: bool, cx: &mut Context<Self>) {
        self.settings.reload();
        self.reads += 1;
        let read = self.reads;
        let task = Backend::global(cx).run(cx, move |host| async move {
            let themes =
                rescan.then(|| Themes::scan(&color_theme::folder(&host.options().data_dir)));
            Ok((Settings::read(&host), themes))
        });
        cx.spawn(async move |this, cx| {
            let Ok((result, themes)) = task.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(themes) = themes {
                    rescanned(themes, cx);
                }
                if read == this.reads {
                    this.settings = Loadable::from_result(result);
                    // The config may not have these yet.
                    if let Loadable::Ready(settings) = &mut this.settings {
                        for op in this.ops.read(cx).iter().chain(&this.waiting) {
                            settings.show(op);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Makes the themes folder, with an example in it while it has no theme,
    /// reads it again and opens it in the file manager.
    fn open_themes_folder(&mut self, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move {
            let folder = color_theme::folder(&host.options().data_dir);
            color_theme::prepare_folder(&folder)?;
            Ok((Themes::scan(&folder), folder))
        });
        then(task, cx, |_, result, cx| match result {
            Ok((themes, folder)) => {
                rescanned(themes, cx);
                cx.open_with_system(&folder);
                cx.notify();
            }
            Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
        })
        .detach();
    }

    /// Makes the change `op` asks for, once a running change to the same
    /// setting ends. Of several asked for meanwhile, only the last is made.
    fn run(&mut self, op: Op, cx: &mut Context<Self>) {
        // Shown at once: the switches flip before saving.
        if let Loadable::Ready(settings) = &mut self.settings {
            settings.show(&op);
        }
        cx.notify();
        self.waiting.retain(|waiting| waiting.key() != op.key());
        let ops = self.ops.read(cx);
        if !ops.waits(&op) {
            InFlight::start(op, cx);
        } else if !ops.any(|running| *running == op) {
            self.waiting.push(op);
        }
    }

    /// Has one change wait for another to the same setting.
    #[cfg(test)]
    pub fn change_twice(&mut self, cx: &mut Context<Self>) {
        self.run(Op::Set(Toggle::DevMode, true), cx);
        self.run(Op::Set(Toggle::DevMode, false), cx);
    }

    /// Asks for a folder, then runs the op `pick` makes of it.
    fn pick_folder(
        &mut self,
        title: SharedString,
        pick: fn(PathBuf) -> Op,
        cx: &mut Context<Self>,
    ) {
        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(title),
        };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn(
            async move |this, cx| match super::dialog_choice(chosen.await) {
                Ok(Some(paths)) => {
                    if let Some(folder) = paths.into_iter().next() {
                        let _ = this.update(cx, |this, cx| this.run(pick(folder), cx));
                    }
                }
                Ok(None) => {}
                Err(error) => cx.update(|cx| {
                    snackbar::show(cx, SnackbarKind::Error, describe(error));
                }),
            },
        )
        .detach();
    }

    fn open_own_usage(&mut self, cx: &mut Context<Self>) {
        let task =
            Backend::global(cx).run(
                cx,
                |host| async move { host.setting(&settings::HARDWARE_ID) },
            );
        cx.spawn(async move |_, cx| {
            if let Ok(id) = task.await {
                let url = if id.is_empty() {
                    PUBLIC_USAGE_URL.to_string()
                } else {
                    format!("{PUBLIC_USAGE_URL}/{id}")
                };
                cx.update(|cx| cx.open_url(&url));
            }
        })
        .detach();
    }

    /// Registers or removes the login item, then shows what the OS says.
    fn set_autostart(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(autostart) = Autostart::global(cx) else {
            return;
        };
        let result = autostart.set(on);
        self.autostart = Some(autostart.is_enabled());
        if let Err(error) = result {
            snackbar::show(cx, SnackbarKind::Error, describe(error));
        }
        cx.notify();
    }

    /// What `section` has, which is nothing while that is hidden.
    fn rows(
        &self,
        section: Section,
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Row> {
        let toggle = |toggle, cx: &mut Context<Self>| self.render_toggle(toggle, settings, cx);
        match section {
            Section::Appearance => {
                let mut rows = vec![self.render_language(cx), self.render_color_theme(cx)];
                rows.extend(self.fonts.read(cx).rows(cx));
                rows.extend([
                    self.render_ui_scale(cx),
                    toggle(Toggle::ClipIcons, cx),
                    toggle(Toggle::NativeDecorations, cx),
                ]);
                rows
            }
            Section::Mods => {
                let mut rows = vec![toggle(Toggle::CurseForge, cx), toggle(Toggle::Modrinth, cx)];
                // With one of them off there is nothing to prefer.
                let has_both = settings.get(Toggle::CurseForge) && settings.get(Toggle::Modrinth);
                if has_both && Provider::available().len() > 1 {
                    let picker = setting_rows::picker("preferred-source", &self.preferred_provider);
                    let hint = Some(t("preferredProviderHint"));
                    rows.push(row(t("preferredProvider"), hint, picker));
                }
                rows.push(toggle(Toggle::ModPrereleases, cx));
                rows.push(toggle(Toggle::ShowUnupgradeableMods, cx));
                rows
            }
            Section::QuadrantId => {
                let mut rows = vec![
                    toggle(Toggle::AutoQuadrantSync, cx),
                    toggle(Toggle::SyncSettings, cx),
                ];
                rows.extend(self.render_library(settings, cx));
                rows.extend([
                    toggle(Toggle::ModpackUpdateNotifications, cx),
                    toggle(Toggle::StreamerMode, cx),
                ]);
                rows
            }
            Section::Launchers => self.render_launchers(settings, cx),
            Section::Start => {
                let mut rows = self.launcher_defaults(window, cx);
                if Self::offers(Toggle::Discord, cx) {
                    rows.push(toggle(Toggle::Discord, cx));
                }
                rows
            }
            Section::Assistants => self.assistants.update(cx, |it, cx| it.rows(cx)),
            Section::System => {
                let mut rows = Vec::new();
                if let Some(on) = self.autostart {
                    let label = t("launchAtLogin");
                    let switch = setting_rows::switch("launchAtLogin", label.clone(), on)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_autostart(!on, cx)));
                    rows.push(row(label, None, switch));
                }
                if let Some(channel) = update_channel(window, cx) {
                    rows.push(row(t("updateChannel"), None, setting_rows::wide(channel)));
                }
                let words = [
                    "proxy",
                    "proxyHint",
                    "proxyAddress",
                    "proxyUser",
                    "proxyPassword",
                ];
                let words = words.map(t);
                rows.push(Row::new(words, self.network.clone()));
                #[cfg(feature = "launcher")]
                if Self::offers(Toggle::PlayDirectly, cx) {
                    rows.push(toggle(Toggle::PlayDirectly, cx));
                }
                rows.push(toggle(Toggle::ExperimentalFeatures, cx));
                rows.push(toggle(Toggle::DevMode, cx));
                rows.push(introduction_row(cx));
                if social::is_shown(cx) {
                    rows.push(friends_introduction_row(cx));
                }
                rows
            }
            Section::Usage => self.render_usage(settings, cx),
        }
    }

    /// The language picker, with the button to help translate Quadrant beside
    /// it.
    fn render_language(&self, cx: &mut Context<Self>) -> Row {
        let (label, help) = (t("language"), t("helpTranslate"));
        let translate =
            setting_rows::icon_button("help-translate", MdIcon::Public, help.clone(), cx)
                .on_click(|_, _, cx| cx.open_url(TRANSLATE_URL));
        let control = h_flex()
            .max_w_full()
            .gap_2()
            .child(translate)
            .child(setting_rows::picker("language", &self.language));
        Row::new(
            [label.clone(), help],
            setting_rows::row(label, None, control),
        )
    }

    /// The color theme picker, with the button to the user's themes beside it
    /// and their broken files under it.
    fn render_color_theme(&self, cx: &mut Context<Self>) -> Row {
        let broken = Themes::global(cx).broken.iter().map(|broken| {
            widgets::note(t_with(
                "brokenColorTheme",
                &[("file", &broken.file), ("error", &broken.error)],
            ))
            .pb_2()
        });
        let broken: Vec<_> = broken.collect();
        let (label, open) = (t("colorTheme"), t("openThemesFolder"));
        let folder =
            setting_rows::icon_button("open-themes-folder", MdIcon::Folder, open.clone(), cx)
                .on_click(cx.listener(|this, _, _, cx| this.open_themes_folder(cx)));
        let control = h_flex()
            .max_w_full()
            .gap_2()
            .child(folder)
            .child(setting_rows::picker("color-theme", &self.color_theme));
        let row = setting_rows::row(label.clone(), None, control);
        Row::new([label, open], v_flex().child(row).children(broken))
    }

    /// The UI scale: minus, the percent and plus.
    fn render_ui_scale(&self, cx: &mut Context<Self>) -> Row {
        let label = t("uiScale");
        let scale = i64::from(Prefs::global(cx).ui_scale);
        let step = i64::from(prefs::UI_SCALE_STEP);
        let to = |scale: i64| SharedString::from(format!("{label}: {scale}%"));
        let button = |id, icon, scale| {
            setting_rows::icon_button(id, icon, to(scale), cx)
                .on_click(move |_, _, cx| Prefs::set_ui_scale(scale, cx))
        };
        let buttons = h_flex()
            .gap_1()
            .child(button("ui-scale-down", MdIcon::Remove, scale - step))
            .child(div().w_12().text_center().child(format!("{scale}%")))
            .child(button("ui-scale-up", MdIcon::Add, scale + step));
        row(label, None, buttons)
    }

    /// Whether the page has `toggle`. The one for the launcher is there for
    /// whoever has that, also while it is off, the one for the only launcher
    /// while it has an effect, Prism Launcher's while that is a launcher,
    /// Discord's with the launcher, whose games it is about, and the one for
    /// direct connections while the user can play with friends.
    fn offers(toggle: Toggle, cx: &App) -> bool {
        match toggle {
            Toggle::Launcher => launcher::has_switch(cx),
            Toggle::LauncherOnly => launcher::can_play(cx),
            Toggle::PrismLauncher => !launcher::is_only(cx),
            Toggle::Discord => launcher::is_shown(cx),
            #[cfg(feature = "launcher")]
            Toggle::PlayDirectly => social::can_play_together(cx),
            _ => true,
        }
    }

    fn render_toggle(&self, toggle: Toggle, settings: &Settings, cx: &mut Context<Self>) -> Row {
        row(
            toggle.label(),
            toggle.hint(),
            self.render_switch(toggle, settings, cx),
        )
    }

    fn render_switch(
        &self,
        toggle: Toggle,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let on = settings.get(toggle);
        setting_rows::switch(toggle.setting().key, toggle.label(), on)
            .on_click(cx.listener(move |this, _, _, cx| this.run(Op::Set(toggle, !on), cx)))
    }

    /// Whether favorites and notes are synced, and what was. Nothing at an API
    /// from before that.
    fn render_library(&self, settings: &Settings, cx: &mut Context<Self>) -> Vec<Row> {
        let LibraryState {
            is_there,
            unsent,
            why_off,
        } = settings.library;
        if is_there != Some(true) || !settings.is_signed_in {
            return Vec::new();
        }
        let why_off = why_off.filter(|_| !settings.get(Toggle::SyncLibrary));
        let hint = if let Some(why) = why_off {
            Some(t(match why {
                WhyOff::OtherAccount => "libraryOffOtherAccount",
                WhyOff::Cleared => "libraryOffCleared",
            }))
        } else if unsent.is_full {
            Some(t("libraryFull"))
        } else {
            let too_long = unsent.too_long;
            (too_long > 0).then(|| t_count("notesTooLongToSync", too_long, &[]))
        };
        let toggle = Toggle::SyncLibrary;
        let switch = self.render_switch(toggle, settings, cx);
        let delete =
            setting_rows::button("delete-library", Tone::DestructiveControl, t("delete"), cx)
                .debug_selector(|| "delete-library".into())
                .on_click(cx.listener(|_, _, window, cx| ask_to_delete_library(window, cx)));
        vec![
            row(toggle.label(), hint, switch),
            row(t("deleteLibrary"), None, delete),
        ]
    }

    /// The folders of the launchers and which of those there are.
    fn render_launchers(&self, settings: &Settings, cx: &mut Context<Self>) -> Vec<Row> {
        let mut rows = vec![self.render_minecraft_folder(settings, cx)];
        if Self::offers(Toggle::Launcher, cx) {
            rows.push(self.render_toggle(Toggle::Launcher, settings, cx));
        }
        rows.extend(self.games_folder(cx));
        if Self::offers(Toggle::LauncherOnly, cx) {
            rows.push(self.render_toggle(Toggle::LauncherOnly, settings, cx));
        }
        if Self::offers(Toggle::PrismLauncher, cx) {
            let on = settings.get(Toggle::PrismLauncher);
            rows.push(self.render_toggle(Toggle::PrismLauncher, settings, cx));
            rows.extend(on.then(|| self.render_prism_folder(settings, cx)));
        }
        let words = [t("gamesImport"), t("gamesImportHint")];
        rows.extend(self.games_import(cx).map(|import| Row::new(words, import)));
        rows
    }

    fn render_minecraft_folder(&self, settings: &Settings, cx: &mut Context<Self>) -> Row {
        let label = t("minecraftFolder");
        let reset = (!settings.is_default_mc_folder).then(|| {
            reset_button("reset-mc-folder", cx)
                .on_click(cx.listener(|this, _, _, cx| this.run(Op::MinecraftFolder(None), cx)))
        });
        let browse = setting_rows::icon_button("choose-mc-folder", MdIcon::Folder, t("browse"), cx)
            .on_click(cx.listener(|this, _, _, cx| {
                this.pick_folder(
                    t("minecraftFolder"),
                    |folder| Op::MinecraftFolder(Some(folder)),
                    cx,
                )
            }));
        let path = settings.mc_folder.clone().into();
        let buttons = reset.into_iter().chain([browse]);
        let folder = setting_rows::folder("mc-folder", path, buttons);
        row(label, None, folder)
    }

    fn render_prism_folder(&self, settings: &Settings, cx: &mut Context<Self>) -> Row {
        let reset = settings.prism_folder.is_some().then(|| {
            reset_button("reset-prism-folder", cx)
                .on_click(cx.listener(|this, _, _, cx| this.run(Op::PrismFolder(None), cx)))
        });
        let browse =
            setting_rows::icon_button("choose-prism-folder", MdIcon::Folder, t("browse"), cx)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pick_folder(
                        t("prismLauncherFolder"),
                        |folder| Op::PrismFolder(Some(folder)),
                        cx,
                    )
                }));
        let path = settings.prism_folder.clone().map(SharedString::from);
        let path = path.unwrap_or_else(|| t("prismLauncherFolderAuto"));
        let buttons = reset.into_iter().chain([browse]);
        let folder = setting_rows::folder("prism-folder", path, buttons);
        row(t("prismLauncherFolder"), None, folder)
    }

    /// Whether usage data is collected, and what the user can do about it.
    fn render_usage(&self, settings: &Settings, cx: &mut Context<Self>) -> Vec<Row> {
        let view = setting_rows::button("own-usage", Tone::Control, t("viewUsage"), cx)
            .on_click(cx.listener(|this, _, _, cx| this.open_own_usage(cx)));
        let delete =
            setting_rows::button("delete-usage", Tone::DestructiveControl, t("delete"), cx)
                .on_click(
                    cx.listener(|this, _, _, cx| this.run(Op::Set(Toggle::CollectData, false), cx)),
                );
        let own = h_flex().gap_2().child(view).child(delete);
        let public = setting_rows::button("public-usage", Tone::Control, t("viewUsage"), cx)
            .on_click(|_, _, cx| cx.open_url(PUBLIC_USAGE_URL));
        vec![
            self.render_toggle(Toggle::CollectData, settings, cx),
            row(t("ownUsage"), None, own).also([t("delete")]),
            row(t("publicUsage"), None, public),
        ]
    }

    fn render_settings(
        &self,
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let sections =
            Section::ALL.map(|section| (section, self.rows(section, settings, window, cx)));
        let about = [
            t("termsOfService"),
            t("privacyPolicy"),
            t("helpTranslate"),
            CONTACT_EMAIL.into(),
        ];
        let about = Row::new(about, render_about());
        self.index
            .render(sections.into(), about, window, cx)
            .debug_selector(|| "settings".into())
    }

    #[cfg(feature = "screenshot")]
    pub fn fonts_view(&self) -> Entity<fonts::Fonts> {
        self.fonts.clone()
    }

    /// Shows `library` as if a Quadrant ID were signed in.
    #[cfg(feature = "screenshot")]
    pub fn preview_library(&mut self, library: LibraryState, cx: &mut Context<Self>) {
        if let Loadable::Ready(settings) = &mut self.settings {
            settings.toggles[Toggle::SyncLibrary as usize] = library.why_off.is_none();
            settings.library = library;
            settings.is_signed_in = true;
        }
        cx.notify();
    }

    /// Asks whether to delete what the Quadrant ID has of it.
    #[cfg(feature = "screenshot")]
    pub fn preview_delete_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ask_to_delete_library(window, cx);
    }

    /// Folds the launcher's defaults out, or back in.
    #[cfg(all(feature = "launcher", feature = "screenshot"))]
    pub fn preview_launcher_defaults(&mut self, cx: &mut Context<Self>) {
        self.launcher
            .update(cx, |defaults, cx| defaults.preview(cx));
    }

    #[cfg(all(feature = "launcher", feature = "screenshot"))]
    pub fn games_import_view(&self) -> Entity<super::instances::games_import::GamesImport> {
        self.games_import.clone()
    }

    /// How Quadrant's own instances start, while the launcher is shown.
    fn launcher_defaults(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Row> {
        #[cfg(feature = "launcher")]
        if launcher::is_shown(cx) {
            let launcher = self.launcher.clone();
            return launcher.update(cx, |launcher, cx| launcher.rows(window, cx));
        }
        let _ = (window, cx);
        Vec::new()
    }

    /// Where those are.
    fn games_folder(&self, cx: &App) -> Option<Row> {
        #[cfg(feature = "launcher")]
        if launcher::is_shown(cx) {
            return Some(Row::new([t("gamesFolder")], self.folder.clone()));
        }
        let _ = cx;
        None
    }

    /// The way to copy the games of other launchers, while the launcher can make
    /// instances. Of a copy that runs, the way out stays when it no longer can.
    fn games_import(&self, cx: &mut App) -> Option<AnyElement> {
        #[cfg(feature = "launcher")]
        return if !launcher::is_shown(cx) {
            None
        } else if launcher::can_play(cx) {
            Some(self.games_import.clone().into_any_element())
        } else {
            self.games_import
                .update(cx, |import, cx| import.render_progress(cx))
        };
        #[cfg(not(feature = "launcher"))]
        {
            let _ = cx;
            None
        }
    }
}

/// The self-updater's channel picker, while it runs.
fn update_channel(window: &mut Window, cx: &mut App) -> Option<Div> {
    #[cfg(feature = "updater")]
    return crate::updater::channel_field(window, cx);
    #[cfg(not(feature = "updater"))]
    {
        let _ = (window, cx);
        None
    }
}

/// A row that is found by its `label` and its `hint`.
fn row(label: SharedString, hint: Option<SharedString>, control: impl IntoElement) -> Row {
    let words = [label.clone()].into_iter().chain(hint.clone());
    let hint = hint.map(setting_rows::hint);
    Row::new(words, setting_rows::row(label, hint, control))
}

fn introduction_row(cx: &App) -> Row {
    let button = setting_rows::button(
        "show-introduction",
        Tone::Control,
        t("showIntroduction"),
        cx,
    )
    .debug_selector(|| "show-introduction".into())
    .on_click(|_, _, cx| oobe::show_first_run(cx));
    row(
        t("showIntroduction"),
        Some(t("showIntroductionHint")),
        button,
    )
}

fn friends_introduction_row(cx: &App) -> Row {
    let button = setting_rows::button("how-friends-work", Tone::Control, t("howFriendsWork"), cx)
        .debug_selector(|| "how-friends-work".into())
        .on_click(|_, _, cx| oobe::show_friends(cx));
    row(t("howFriendsWork"), Some(t("howFriendsWorkHint")), button)
}

/// Puts a folder back to where it is by default.
fn reset_button(id: &'static str, cx: &App) -> widgets::Button {
    let label = t("resetPrismLauncherFolder");
    setting_rows::button(id, Tone::Control, label, cx).debug_selector(move || id.into())
}

/// The version and what has to be said about Quadrant.
fn render_about() -> Div {
    let version = t_with(
        "currentVersion",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("runtimeName", RUNTIME.0),
            ("runtimeVersion", RUNTIME.1),
        ],
    );
    let links = h_flex()
        .flex_wrap()
        .gap_x_1()
        // Their words line up with the rest.
        .mx(rems(-0.5))
        .child(link("terms", t("termsOfService")).on_click(|_, _, cx| cx.open_url(TERMS_URL)))
        .child(link("privacy", t("privacyPolicy")).on_click(|_, _, cx| cx.open_url(PRIVACY_URL)))
        .child(
            link("translate", t("helpTranslate")).on_click(|_, _, cx| cx.open_url(TRANSLATE_URL)),
        );
    v_flex()
        .debug_selector(|| "about".into())
        .px_5()
        .pb_5()
        .gap_1()
        .text_xs()
        .text_color(theme::palette().text_muted)
        .child(version)
        .child(links)
        // Minecraft's usage guidelines ask for this, and for whom to contact.
        .child(t_with("minecraftNotice", &[("email", CONTACT_EMAIL)]))
}

fn link(id: &'static str, label: SharedString) -> Glow {
    let p = theme::palette();
    let link = div()
        .id(id)
        .role(Role::Link)
        .aria_label(label.clone())
        .tab_index(0)
        .focus_visible(|this| this.bg(p.control))
        .px_2()
        .py_0p5()
        .rounded(theme::radius_pill())
        .cursor_pointer()
        .underline();
    widgets::glow(
        link,
        Colors::new(p.surface.alpha(0.), p.surface, p.text_soft),
    )
    .child(label)
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loading = matches!(self.settings, Loadable::Idle | Loadable::Loading);
        let body = match &self.settings {
            Loadable::Idle | Loadable::Loading => h_flex()
                .p_8()
                .justify_center()
                .child(widgets::circular_progress("progress")),
            Loadable::Failed(error) => h_flex()
                .p_8()
                .justify_center()
                .text_color(theme::palette().text_muted)
                .child(error.clone()),
            Loadable::Ready(settings) => {
                let settings = settings.clone();
                self.preferred_provider
                    .select(&settings.preferred_provider, window, cx);
                self.render_settings(&settings, window, cx)
            }
        };
        div()
            .id("settings")
            .size_full()
            .child(arriving(body, "body", !loading, PART))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Entity;
    use quadrant_host::QuadrantHostOptions;
    use serde_json::Value;

    #[test]
    fn runtime_names_the_locked_gpui() {
        let lock = include_str!("../../Cargo.lock");
        let version = lock
            .split("[[package]]")
            .find(|entry| {
                entry
                    .lines()
                    .any(|line| line.trim_end() == r#"name = "gpui""#)
            })
            .and_then(|entry| {
                entry
                    .lines()
                    .find_map(|line| line.strip_prefix("version = "))
            })
            .expect("gpui in Cargo.lock");
        assert_eq!(version.trim_matches('"'), RUNTIME.1);
    }

    fn sandbox_host(root: &std::path::Path) -> QuadrantHost {
        let mut options = QuadrantHostOptions::new(root.join("data"), "", "", "");
        options.mc_folder = Some(root.join("mc"));
        options.keyring_service_name = "quadrant-gpui-tests".into();
        QuadrantHost::new(options).unwrap()
    }

    #[test]
    fn every_toggle_has_its_own_key_and_a_desktop_label() {
        let mut keys: Vec<_> = Toggle::ALL.map(|toggle| toggle.setting().key).to_vec();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), Toggle::ALL.len());
        for toggle in Toggle::ALL {
            let label = toggle.label();
            assert!(
                label != toggle.setting().key && label != "collectData",
                "{toggle:?} has no English label"
            );
        }
    }

    /// As after `quadrantmc settings unset`. The host then syncs and asks both
    /// providers but sends no usage data, so the switches have to say so.
    #[test]
    fn an_unset_switch_shows_what_the_host_does() {
        let temp = tempfile::tempdir().unwrap();
        let host = sandbox_host(temp.path());
        for toggle in Toggle::ALL {
            host.remove_config_value(toggle.setting().key).unwrap();
        }
        let settings = Settings::read(&host).unwrap();
        let on = Toggle::ALL.into_iter().filter(|each| settings.get(*each));
        assert_eq!(
            on.collect::<Vec<_>>(),
            [
                Toggle::ClipIcons,
                Toggle::CurseForge,
                Toggle::Modrinth,
                Toggle::AutoQuadrantSync,
                Toggle::ModpackUpdateNotifications,
                Toggle::SyncSettings,
                Toggle::SyncLibrary,
                Toggle::Launcher,
                Toggle::PrismLauncher
            ]
        );
    }

    /// An open page that has read the settings.
    fn open(
        dir: &std::path::Path,
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<SettingsPage>, gpui::VisualTestContext) {
        open_showing(&[], dir, cx)
    }

    /// [`open`] with these features shown.
    fn open_showing(
        features: &[&str],
        dir: &std::path::Path,
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<SettingsPage>, gpui::VisualTestContext) {
        let (page, mut cx) = crate::test_app::open_showing(features, dir, cx, SettingsPage::new);
        crate::test_app::wait_for(&mut cx, "the settings", |cx| {
            page.read_with(cx, |page, _| matches!(page.settings, Loadable::Ready(_)))
        });
        (page, cx)
    }

    fn shown(page: &SettingsPage, toggle: Toggle) -> bool {
        matches!(&page.settings, Loadable::Ready(settings) if settings.get(toggle))
    }

    fn wait_until_saved(
        page: &Entity<SettingsPage>,
        dir: &std::path::Path,
        expected: &[(&str, Value)],
        cx: &mut gpui::VisualTestContext,
    ) {
        crate::test_app::wait_for(cx, "the changes", |cx| {
            let config = std::fs::read_to_string(dir.join("data/config.json")).unwrap();
            let config: Value = serde_json::from_str(&config).unwrap();
            expected.iter().all(|(key, value)| &config[*key] == value)
                && page.read_with(cx, |page, cx| !page.ops.read(cx).any(|_| true))
        });
    }

    #[cfg(feature = "launcher")]
    #[gpui::test]
    fn a_hidden_launcher_leaves_only_the_proxy(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = open(dir.path(), cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("network").is_some());
        for hidden in ["games-folder", "launcher-defaults", "performance"] {
            assert!(cx.debug_bounds(hidden).is_none(), "{hidden}");
        }
    }

    #[gpui::test]
    fn the_settings_come_in_once_read(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        crate::test_app::at_rest(&mut cx);
        let read = page.update(&mut cx, |page, cx| {
            cx.notify();
            std::mem::replace(&mut page.settings, Loadable::Loading)
        });
        page.update(&mut cx, |page, cx| {
            page.settings = read;
            cx.notify();
        });
        let from = crate::test_app::comes_in("settings", &mut cx);
        assert!((from - 8.).abs() < 1., "{from}");
    }

    fn type_in_search(text: &str, page: &Entity<SettingsPage>, cx: &mut gpui::VisualTestContext) {
        page.update_in(cx, |page, window, cx| page.focus_search(window, cx));
        cx.simulate_keystrokes("secondary-a backspace");
        cx.simulate_input(text);
        crate::test_app::at_rest(cx);
    }

    #[gpui::test]
    fn the_page_has_every_switch(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = open(dir.path(), cx);
        crate::test_app::at_rest(&mut cx);
        for toggle in Toggle::ALL {
            // These are only there for those who can play or are signed in.
            let is_shown = !matches!(
                toggle,
                Toggle::Launcher | Toggle::LauncherOnly | Toggle::Discord | Toggle::SyncLibrary
            );
            let key = toggle.setting().key;
            let is_shown = is_shown && key != "playDirectly";
            assert_eq!(cx.debug_bounds(key).is_some(), is_shown, "{key}");
        }
    }

    #[cfg(feature = "launcher")]
    #[gpui::test]
    fn discord_is_offered_with_the_launcher(cx: &mut gpui::TestAppContext) {
        for (feature, is_shown) in [("launcher", true), ("none", false)] {
            let dir = tempfile::tempdir().unwrap();
            let (page, mut cx) = open_showing(&[feature], dir.path(), cx);
            type_in_search("discord", &page, &mut cx);
            assert_eq!(cx.debug_bounds("discord").is_some(), is_shown);
            if is_shown {
                assert!(!page.read_with(&cx, |page, _| shown(page, Toggle::Discord)));
                crate::test_app::click(&mut cx, "discord");
                wait_until_saved(&page, dir.path(), &[("discord", true.into())], &mut cx);
            }
        }
    }

    #[cfg(feature = "launcher")]
    #[gpui::test]
    fn who_can_play_together_chooses_how_to_connect(cx: &mut gpui::TestAppContext) {
        for (features, is_shown) in [
            (&["launcher", "social", "p2p"][..], true),
            (&["launcher", "social"], false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (page, mut cx) = open_showing(features, dir.path(), cx);
            cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(5000.)));
            crate::test_app::at_rest(&mut cx);
            assert_eq!(cx.debug_bounds("playDirectly").is_some(), is_shown);
            if !is_shown {
                continue;
            }
            assert!(!page.read_with(&cx, |page, _| shown(page, Toggle::PlayDirectly)));
            for on in [true, false] {
                crate::test_app::click(&mut cx, "playDirectly");
                let saved = [("playDirectly", on.into())];
                wait_until_saved(&page, dir.path(), &saved, &mut cx);
            }
        }
    }

    #[gpui::test]
    fn a_switch_on_the_page_changes_its_setting(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        crate::test_app::click(&mut cx, "clipIcons");
        wait_until_saved(&page, dir.path(), &[("clipIcons", false.into())], &mut cx);
    }

    #[gpui::test]
    fn the_search_leaves_what_it_finds(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        let shows = |part, cx: &mut gpui::VisualTestContext| cx.debug_bounds(part).is_some();
        type_in_search("proxy", &page, &mut cx);
        assert!(shows("network", &mut cx) && shows("go-system", &mut cx));
        assert!(!shows("devMode", &mut cx) && !shows("go-mods", &mut cx));
        assert!(!shows("about", &mut cx));
        // A section's name finds all of it.
        type_in_search("system", &page, &mut cx);
        assert!(shows("network", &mut cx) && shows("devMode", &mut cx));
        type_in_search("no such thing", &page, &mut cx);
        assert!(shows("settings-not-found", &mut cx) && !shows("network", &mut cx));
        type_in_search("", &page, &mut cx);
        assert!(shows("about", &mut cx) && shows("clipIcons", &mut cx));
        type_in_search("privacy", &page, &mut cx);
        assert!(shows("about", &mut cx) && !shows("clipIcons", &mut cx));
    }

    /// Its fields are folded in, so the search is how they are found.
    #[cfg(feature = "launcher")]
    #[gpui::test]
    fn the_search_finds_what_is_folded_in(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open_showing(&["launcher"], dir.path(), cx);
        for text in ["java arguments", "wrapper", "before the game"] {
            type_in_search(text, &page, &mut cx);
            assert!(cx.debug_bounds("launcher-defaults").is_some(), "{text}");
            assert!(cx.debug_bounds("java-choice").is_none(), "{text}");
        }
    }

    #[cfg(feature = "launcher")]
    #[gpui::test]
    fn the_only_launcher_leaves_prism_launcher_out(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = open_showing(&["launcher"], dir.path(), cx);
        cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(3000.)));
        crate::test_app::at_rest(&mut cx);
        assert!(cx.debug_bounds("prismLauncher").is_some());
        crate::test_app::click(&mut cx, "launcherOnly");
        crate::test_app::wait_for(&mut cx, "Prism Launcher to go", |cx| {
            cx.debug_bounds("prismLauncher").is_none()
        });
        assert!(cx.debug_bounds("launcherOnly").is_some());
    }

    #[gpui::test]
    fn favorites_and_notes_are_deleted_from_the_quadrant_id(cx: &mut gpui::TestAppContext) {
        use crate::{events, test_app};
        quadrant_host::test_support::use_memory_keyring();
        let of_this = "Bearer settings-library";
        let deleted = test_app::stand_in().mock(|when, then| {
            when.method(httpmock::Method::DELETE)
                .path("/quadrant/library")
                .header("authorization", of_this);
            then.status(204);
        });
        let mut library = test_app::stand_in().mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/quadrant/library")
                .header("authorization", of_this);
            then.status(200).json_body(serde_json::json!({
                "account_id": "1", "revision": 0, "cleared": null, "left": {}, "items": [],
            }));
        });
        test_app::stand_in().mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/account/info/get")
                .header("authorization", of_this);
            then.status(200).json_body(serde_json::json!({
                "id": "1", "name": "Alex", "email": "", "login": "alex",
                "quadrant_sync_limit": 1, "quadrant_share_limit": 1, "features": [],
            }));
        });
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(3000.)));
        test_app::at_rest(cx);
        assert!(cx.debug_bounds("syncLibrary").is_none(), "signed out");

        let host = cx.update(|_, cx| Backend::global(cx).host());
        quadrant_host::test_support::sign_in(&host, "settings-library").unwrap();
        events::report(HostEvent::AccountChanged, cx);
        test_app::wait_for(cx, "the button", |cx| {
            cx.debug_bounds("delete-library").is_some()
        });
        test_app::click(cx, "delete-library");
        assert_eq!(deleted.calls(), 0, "it asks first");
        test_app::click(cx, "confirm");
        wait_until_saved(&page, dir.path(), &[("syncLibrary", false.into())], cx);
        deleted.assert();

        // A server from before that has nothing to say about it.
        library.delete();
        cx.update(|_, cx| {
            Backend::global(cx).run_logged(cx, "sync", |host| async move {
                host.change_settings(|values| settings::SYNC_LIBRARY.write(values, true))?;
                host.sync_library().await
            });
        });
        test_app::wait_for(cx, "the switch to go", |cx| {
            cx.debug_bounds("syncLibrary").is_none() && cx.debug_bounds("delete-library").is_none()
        });
    }

    #[gpui::test]
    fn a_search_forgets_the_section_gone_to(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(500.)));
        type_in_search("proxy", &page, &mut cx);
        crate::test_app::click(&mut cx, "go-system");
        type_in_search("", &page, &mut cx);
        let at = page.update_in(&mut cx, |page, window, _| {
            page.index.current(&Section::ALL, window)
        });
        assert_eq!(at, Some(Section::Appearance));
    }

    #[gpui::test]
    fn the_index_goes_to_a_section(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(500.)));
        crate::test_app::at_rest(&mut cx);
        let at = |cx: &mut gpui::VisualTestContext| {
            page.update_in(cx, |page, window, _| {
                page.index.current(&Section::ALL, window)
            })
        };
        assert_eq!(at(&mut cx), Some(Section::Appearance));
        let before = cx.debug_bounds("curseforge").unwrap().top();
        crate::test_app::click(&mut cx, "go-mods");
        crate::test_app::at_rest(&mut cx);
        assert_eq!(at(&mut cx), Some(Section::Mods));
        assert!(cx.debug_bounds("curseforge").unwrap().top() < before);
        // The last one is too short to reach the top.
        crate::test_app::click(&mut cx, "go-usage");
        crate::test_app::at_rest(&mut cx);
        assert_eq!(at(&mut cx), Some(Section::Usage));
        let bottom = cx.debug_bounds("collectUserData").unwrap().bottom();
        assert!(bottom < gpui::px(500.), "{bottom}");
    }

    #[gpui::test]
    fn the_page_glides_to_a_section_until_it_is_scrolled(cx: &mut gpui::TestAppContext) {
        use crate::test_app::{at_rest, frame, press_at};
        let ms = std::time::Duration::from_millis(1);
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(500.)));
        at_rest(&mut cx);
        let top = |of: &'static str, cx: &mut gpui::VisualTestContext| {
            cx.debug_bounds(of).expect(of).top()
        };
        let press = |cx: &mut gpui::VisualTestContext, place: &'static str| {
            press_at(cx.debug_bounds(place).expect(place).center(), cx)
        };
        let at = |cx: &mut gpui::VisualTestContext| {
            page.update_in(cx, |page, window, _| {
                page.index.current(&Section::ALL, window)
            })
        };
        let start = top("curseforge", &mut cx);
        press(&mut cx, "go-usage");
        frame(&mut cx, 80 * ms);
        let midway = top("curseforge", &mut cx);
        assert!(midway < start, "{midway} {start}");
        assert_eq!(at(&mut cx), Some(Section::Usage), "the index says where to");
        let tile = top("settings-place", &mut cx);
        assert!(tile > top("go-appearance", &mut cx) && tile < top("go-usage", &mut cx));

        // It turns around from where it is.
        press(&mut cx, "go-appearance");
        let turned = top("curseforge", &mut cx);
        assert!(
            (turned - midway).abs() < gpui::px(1.),
            "{turned} {midway} {start}"
        );
        at_rest(&mut cx);
        let first = top("curseforge", &mut cx);
        assert!(first > midway);
        assert!(!frame(&mut cx, 40 * ms), "nothing asks for frames");

        // The wheel takes over.
        press(&mut cx, "go-usage");
        frame(&mut cx, 80 * ms);
        let over = cx.debug_bounds("curseforge").unwrap().center().x;
        cx.simulate_event(gpui::ScrollEvent {
            position: gpui::point(over, gpui::px(250.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(30.))),
            ..Default::default()
        });
        let scrolled = top("curseforge", &mut cx);
        at_rest(&mut cx);
        assert_eq!(top("curseforge", &mut cx), scrolled);

        cx.update(|_, cx| cx.set_reduce_motion(true));
        press(&mut cx, "go-appearance");
        assert_eq!(top("curseforge", &mut cx), first);
    }

    #[gpui::test]
    fn a_folder_can_be_reset_while_it_is_another(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        assert!(cx.debug_bounds("reset-prism-folder").is_none());
        let folder = dir.path().join("prism");
        page.update(&mut cx, |page, cx| {
            page.run(Op::PrismFolder(Some(folder)), cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(3000.)));
        crate::test_app::click(&mut cx, "reset-prism-folder");
        crate::test_app::wait_for(&mut cx, "the button to go", |cx| {
            cx.debug_bounds("reset-prism-folder").is_none()
        });
    }

    /// In every language no control leaves the page, also with the launcher.
    #[cfg(all(target_os = "linux", feature = "launcher"))]
    #[test]
    fn every_row_fits_the_page() {
        crate::test_app::at_every_size(|locale, width| {
            let mut cx = crate::test_app::with_real_text();
            let dir = tempfile::tempdir().unwrap();
            let (_, mut cx) = crate::test_app::open_showing(
                &["launcher", "social", "p2p"],
                dir.path(),
                &mut cx,
                SettingsPage::new,
            );
            cx.simulate_resize(gpui::size(width, gpui::px(5000.)));
            crate::test_app::click(&mut cx, "launcher-defaults");
            crate::test_app::click(&mut cx, "performance");
            let card = cx.debug_bounds("language").unwrap().right();
            for part in [
                "color-theme",
                "font",
                "log-font",
                "ui-scale-up",
                "nativeDecorations",
                "choose-mc-folder",
                "change-games-folder",
                "java-choice",
                "memory-about",
                "memory-max",
                "zink",
                "while-playing",
                "window-kind",
                "wrapperCommand",
                "choose-JProfiler",
                "proxy",
                "playDirectly",
                "streamerMode",
                "showUnupgradeableMods",
                "launcher-defaults",
            ] {
                let bounds = cx.debug_bounds(part).expect(part);
                let slack = gpui::px(if part == "launcher-defaults" { 14. } else { 4. });
                let inside = bounds.left() > gpui::px(0.) && bounds.right() <= card + slack;
                assert!(
                    inside,
                    "{locale:?} {width}: {part} is at {bounds:?}, the card ends at {card}"
                );
            }
        });
    }

    #[gpui::test]
    fn settings_change_side_by_side(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        let folder = dir.path().join("prism");
        page.update(&mut cx, |page, cx| {
            page.run(Op::Set(Toggle::DevMode, true), cx);
            page.run(Op::Set(Toggle::Modrinth, false), cx);
            page.run(Op::PrismFolder(Some(folder.clone())), cx);
            assert!(shown(page, Toggle::DevMode) && !shown(page, Toggle::Modrinth));
        });
        let expected = [
            ("devMode", true.into()),
            ("modrinth", false.into()),
            ("prismLauncherFolder", folder.to_string_lossy().into()),
        ];
        wait_until_saved(&page, dir.path(), &expected, &mut cx);
    }

    #[gpui::test]
    fn the_preferred_provider_is_saved_and_shown(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        page.update(&mut cx, |page, cx| {
            page.run(Op::Prefer(Provider::CurseForge), cx)
        });
        let expected = [("preferredProvider", "curseforge".into())];
        wait_until_saved(&page, dir.path(), &expected, &mut cx);
        cx.run_until_parked();
        if Provider::CurseForge.is_available() {
            let shown = page.read_with(&cx, |page, cx| {
                page.preferred_provider.selected(cx).copied()
            });
            assert_eq!(shown, Some(Provider::CurseForge));
        }
    }

    #[gpui::test]
    fn another_minecraft_folder_brings_its_own_modpacks(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        let elsewhere = dir.path().join("elsewhere");
        let pack = elsewhere.join("modpacks/Alpha");
        std::fs::create_dir_all(&pack).unwrap();
        let manifest = r#"{"name":"Alpha","version":"1.21.1","modLoader":"Fabric","mods":[]}"#;
        std::fs::write(pack.join("modConfig.json"), manifest).unwrap();
        let packs = cx.update(|_, cx| LocalPacks::global(cx));
        crate::test_app::wait_for(&mut cx, "this folder's modpacks", |cx| {
            packs.read_with(cx, |packs, _| matches!(packs.packs(), Loadable::Ready(_)))
        });
        page.update(&mut cx, |page, cx| {
            page.run(Op::MinecraftFolder(Some(elsewhere)), cx)
        });
        crate::test_app::wait_for(&mut cx, "the other folder's modpacks", |cx| {
            packs.read_with(cx, |packs, _| packs.named("Alpha").is_some())
        });
    }

    #[gpui::test]
    fn a_switch_pressed_again_while_it_saves_ends_as_last_pressed(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        page.update(&mut cx, |page, cx| {
            page.run(Op::Set(Toggle::DevMode, true), cx);
            page.run(Op::Set(Toggle::DevMode, false), cx);
            assert!(!shown(page, Toggle::DevMode));
            cx.observe_self(|page, _| assert!(!shown(page, Toggle::DevMode), "flipped back"))
                .detach();
        });
        wait_until_saved(&page, dir.path(), &[("devMode", false.into())], &mut cx);
        assert!(page.read_with(&cx, |page, _| !shown(page, Toggle::DevMode)));
    }

    #[gpui::test]
    fn the_pickers_follow_a_choice_made_elsewhere(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        let shown = |cx: &mut gpui::VisualTestContext| {
            page.read_with(cx, |page, cx| {
                let theme = page.color_theme.selected(cx).cloned();
                (page.language.selected(cx).copied(), theme)
            })
        };
        let quadrant = ThemeId::default();
        assert_eq!(
            shown(&mut cx),
            (Some(None), Some(quadrant.clone())),
            "nobody chose a language"
        );

        let mine = ThemeId::new("custom:mine");
        let tr = Locale::named("tr");
        let prefs = Prefs {
            locale: tr,
            chosen_locale: Some(tr),
            color_theme: mine.clone(),
            ..Prefs::default()
        };
        // Not `apply`, which would change the language of every test.
        cx.update(|_, cx| cx.set_global(prefs));
        let turkish = Some(Some(tr));
        assert_eq!(
            shown(&mut cx),
            (turkish, Some(quadrant)),
            "there is no such theme yet"
        );

        let themes = dir.path().join("data/themes");
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(themes.join("mine.json"), color_theme::example_json("Mine")).unwrap();
        page.update(&mut cx, |page, cx| page.revalidate(cx));
        crate::test_app::wait_for(&mut cx, "the new theme", |cx| {
            shown(cx) == (turkish, Some(mine.clone()))
        });
    }

    #[gpui::test]
    fn the_bell_follows_the_modpack_update_switch(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx);
        let bell = cx.update(|_, cx| notifications::Notifications::global(cx));
        for on in [false, true] {
            page.update(&mut cx, |page, cx| {
                page.run(Op::Set(Toggle::ModpackUpdateNotifications, on), cx)
            });
            crate::test_app::wait_for(&mut cx, "the bell to follow", |cx| {
                bell.read_with(cx, |bell, _| bell.shows_updates()) == on
            });
        }
    }

    #[test]
    fn ops_persist_through_the_host_config() {
        let temp = tempfile::tempdir().unwrap();
        let host = sandbox_host(temp.path());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let run = |op: Op| runtime.block_on(ops::Op::perform(op, host.clone()));
        let read = || Settings::read(&host).unwrap();

        let before = read();
        assert!(before.get(Toggle::ClipIcons));
        assert!(!before.get(Toggle::ExperimentalFeatures));
        assert!(before.get(Toggle::PrismLauncher));
        assert_eq!(before.prism_folder, None);

        run(Op::Set(Toggle::ExperimentalFeatures, true)).unwrap();
        run(Op::Set(Toggle::ClipIcons, false)).unwrap();
        run(Op::Set(Toggle::PrismLauncher, false)).unwrap();
        assert!(read().get(Toggle::ExperimentalFeatures));
        assert!(!read().get(Toggle::ClipIcons));
        assert!(!read().get(Toggle::PrismLauncher));

        let elsewhere = temp.path().join("other-mc");
        run(Op::MinecraftFolder(Some(elsewhere.clone()))).unwrap();
        assert_eq!(read().mc_folder, elsewhere.to_string_lossy());
        assert_eq!(host.get_minecraft_folder().unwrap(), elsewhere);

        let prism = temp.path().join("prism");
        run(Op::PrismFolder(Some(prism.clone()))).unwrap();
        assert_eq!(read().prism_folder, Some(prism.to_string_lossy().into()));
        run(Op::PrismFolder(None)).unwrap();
        assert_eq!(read().prism_folder, None);

        let config = std::fs::read_to_string(temp.path().join("data/config.json")).unwrap();
        assert!(
            config.contains("\"experimentalFeatures\": true"),
            "{config}"
        );
    }
}
