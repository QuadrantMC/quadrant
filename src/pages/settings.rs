//! The Settings page.
//!
//! The update channel shows while the self-updater runs (feature `updater`).
//! The language, UI scale, color theme, icon shape and window decorations
//! are [`Prefs`], which apply to the whole window at once. The proxy and the
//! folder of the games aren't only settings, so their parts of the page change
//! them through the host.

#[cfg(feature = "launcher")]
mod folder;
#[cfg(feature = "launcher")]
mod games;
mod network;

use std::path::PathBuf;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::{
    providers::Provider,
    settings::{self, Setting},
};
use quadrant_host::QuadrantHost;

use crate::{
    assets::MdIcon,
    autostart::Autostart,
    backend::Backend,
    color_theme::{self, ThemeId, Themes},
    events::{HostEvents, SettingsChanged},
    i18n::{Locale, describe, t, t_with},
    launcher,
    loadable::Loadable,
    local_packs::LocalPacks,
    motion::{PART, arriving},
    notifications,
    ops::{self, Ended, InFlight},
    pages::account::TERMS_URL,
    prefs::{self, Prefs},
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Choice, Glow, Picker, Round},
};

const PUBLIC_USAGE_URL: &str = "https://usequadrant.dev/usage";
const PRIVACY_URL: &str = "https://usequadrant.dev/privacy";
const CONTACT_EMAIL: &str = "help@usequadrant.dev";
/// The runtime the version line names, and its version.
const RUNTIME: (&str, &str) = ("GPUI", "0.3.0");

/// Every on/off setting, in the order the page lists them, and what the page
/// calls it.
macro_rules! toggles {
    ($($toggle:ident { setting: $setting:ident, label: $label:expr },)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Toggle {
            $($toggle,)*
        }

        impl Toggle {
            pub const ALL: [Toggle; [$(stringify!($toggle)),*].len()] = [$(Toggle::$toggle),*];

            pub fn setting(self) -> &'static Setting<bool> {
                match self {
                    $(Toggle::$toggle => &settings::$setting,)*
                }
            }

            fn label(self) -> SharedString {
                match self {
                    $(Toggle::$toggle => $label,)*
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
    StreamerMode { setting: STREAMER_MODE, label: t("streamerMode") },
    ShowUnupgradeableMods { setting: SHOW_UNUPGRADEABLE_MODS, label: t("showUnupgradeableMods") },
    ModPrereleases { setting: MOD_PRERELEASES, label: t("modPrereleases") },
    LauncherOnly { setting: LAUNCHER_ONLY, label: t("launcherOnly") },
    PrismLauncher { setting: PRISM_LAUNCHER, label: t("prismLauncher") },
    ExperimentalFeatures { setting: EXPERIMENTAL_FEATURES, label: t("experimentalFeatures") },
    DevMode { setting: DEV_MODE, label: t("devMode") },
}

/// What the page shows, read from the host's config.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub mc_folder: String,
    /// `None` while Quadrant finds the Prism Launcher folder itself.
    pub prism_folder: Option<String>,
    pub preferred_provider: Provider,
    /// By `toggle as usize`.
    pub toggles: [bool; Toggle::ALL.len()],
    #[cfg(feature = "launcher")]
    pub games: games::Games,
}

impl Settings {
    pub fn read(host: &QuadrantHost) -> anyhow::Result<Self> {
        let values = host.config_values()?;
        Ok(Self {
            mc_folder: settings::MC_FOLDER.read(&values),
            prism_folder: settings::PRISM_LAUNCHER_FOLDER.read(&values),
            preferred_provider: settings::PREFERRED_PROVIDER.read(&values),
            toggles: Toggle::ALL.map(|toggle| toggle.setting().read(&values)),
            #[cfg(feature = "launcher")]
            games: games::Games::read(&values),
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
            #[cfg(feature = "launcher")]
            Op::Games(change) => self.games.show(change),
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
    #[cfg(feature = "launcher")]
    Games(games::Change),
}

impl Op {
    /// The setting it changes.
    fn key(&self) -> &'static str {
        match self {
            Op::Set(toggle, _) => toggle.setting().key,
            Op::Prefer(_) => settings::PREFERRED_PROVIDER.key,
            Op::MinecraftFolder(_) => settings::MC_FOLDER.key,
            Op::PrismFolder(_) => settings::PRISM_LAUNCHER_FOLDER.key,
            #[cfg(feature = "launcher")]
            Op::Games(change) => change.key(),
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
            #[cfg(feature = "launcher")]
            Op::Games(change) => host.change_settings(|values| change.write(values)),
        }
    }

    fn ended(&self, result: &Result<(), SharedString>, cx: &mut App) {
        if let Err(error) = result {
            snackbar::show(cx, SnackbarKind::Error, error.clone());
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
    preferred_provider: Picker<Provider>,
    network: Entity<network::Network>,
    #[cfg(feature = "launcher")]
    launcher: Entity<super::instances::defaults::LauncherDefaults>,
    #[cfg(feature = "launcher")]
    prism_import: Entity<super::instances::prism_import::PrismImport>,
    #[cfg(feature = "launcher")]
    games: games::Controls,
    #[cfg(feature = "launcher")]
    folder: Entity<folder::Folder>,
}

/// The system's language first, which it says in the language in use.
fn listed_languages() -> Vec<Choice<Option<Locale>>> {
    let system = Locale::parse(None).native_name();
    let system = Choice::new(t_with("systemLanguage", &[("language", system)]), None);
    let named = Locale::ALL.map(|locale| Choice::new(locale.native_name(), Some(locale)));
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
    let id = Prefs::global(cx).color_theme.clone();
    prefs::show_color_theme(&id, cx);
}

impl SettingsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Settings sync can change keys behind the page's back.
        cx.subscribe(
            &HostEvents::global(cx),
            |this, _, _: &SettingsChanged, cx| {
                this.reload(false, cx);
                #[cfg(feature = "launcher")]
                this.prism_import
                    .update(cx, |import, cx| import.refresh(cx));
            },
        )
        .detach();
        #[cfg(feature = "launcher")]
        launcher::observe(cx, |this: &mut Self, cx| {
            // Whether there are any to import may depend on that.
            this.prism_import
                .update(cx, |import, cx| import.refresh(cx));
            cx.notify();
        });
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
                this.prism_import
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
        let mut page = Self {
            settings: Loadable::Idle,
            reads: 0,
            ops,
            waiting: Vec::new(),
            autostart: Autostart::global(cx).map(Autostart::is_enabled),
            language,
            color_theme,
            preferred_provider,
            network: cx.new(|cx| network::Network::new(window, cx)),
            #[cfg(feature = "launcher")]
            launcher: cx.new(|_| Default::default()),
            #[cfg(feature = "launcher")]
            games: games::Controls::new(window, cx),
            #[cfg(feature = "launcher")]
            prism_import: {
                let import = cx.new(super::instances::prism_import::PrismImport::new);
                cx.observe(&import, |_, _, cx| cx.notify()).detach();
                import
            },
            #[cfg(feature = "launcher")]
            folder: cx.new(folder::Folder::new),
        };
        page.reload(true, cx);
        page
    }

    /// Reads the settings again, now that the page is shown again, and the
    /// user's themes, which may have changed in their folder meanwhile.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.reload(true, cx);
        self.network.update(cx, |network, cx| network.reload(cx));
        #[cfg(feature = "launcher")]
        self.prism_import
            .update(cx, |import, cx| import.refresh(cx));
        #[cfg(feature = "launcher")]
        self.folder.update(cx, |folder, cx| folder.reload(cx));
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
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |_, cx| match result {
                Ok((themes, folder)) => {
                    rescanned(themes, cx);
                    cx.open_with_system(&folder);
                    cx.notify();
                }
                Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
            });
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
        self.pick_path(options, pick, cx);
    }

    fn pick_path(
        &mut self,
        options: PathPromptOptions,
        pick: impl Fn(PathBuf) -> Op + 'static,
        cx: &mut Context<Self>,
    ) {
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

    /// The color theme picker, with the button to the user's themes beside it
    /// and their broken files under it.
    fn render_color_theme(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let broken: Vec<_> = Themes::global(cx)
            .broken
            .iter()
            .map(|broken| {
                widgets::note(t_with(
                    "brokenColorTheme",
                    &[("file", &broken.file), ("error", &broken.error)],
                ))
            })
            .collect();
        let picker = h_flex()
            .gap_4()
            .flex_wrap()
            .child(self.color_theme.field())
            .child(
                widgets::pill_button(
                    "open-themes-folder",
                    Tone::Control,
                    t("openThemesFolder"),
                    Some(MdIcon::Folder),
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_themes_folder(cx))),
            );
        setting(t("colorTheme"), picker).when(!broken.is_empty(), |this| {
            this.child(v_flex().gap_2().max_w(rems(40.)).children(broken))
        })
    }

    /// The UI scale: minus, the percent and plus.
    fn render_ui_scale(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = i64::from(Prefs::global(cx).ui_scale);
        let step = i64::from(prefs::UI_SCALE_STEP);
        let buttons = h_flex()
            .flex_wrap()
            .gap_2()
            .child(
                widgets::round_button(
                    "ui-scale-down",
                    Tone::Control,
                    MdIcon::Remove,
                    Round::Step,
                    cx,
                )
                .on_click(move |_, _, cx| Prefs::set_ui_scale(scale - step, cx)),
            )
            .child(
                div()
                    .w_20()
                    .px_4()
                    .py_2()
                    .bg(theme::palette().surface)
                    .rounded(theme::radius_card())
                    .text_center()
                    .child(format!("{scale}%")),
            )
            .child(
                widgets::round_button("ui-scale-up", Tone::Control, MdIcon::Add, Round::Step, cx)
                    .on_click(move |_, _, cx| Prefs::set_ui_scale(scale + step, cx)),
            );
        setting(t("uiScale"), buttons)
    }

    /// Whether the page has `toggle`. The one for the only launcher is there
    /// while it has an effect, and Prism Launcher's while that is a launcher.
    fn offers(toggle: Toggle, cx: &App) -> bool {
        match toggle {
            Toggle::LauncherOnly => launcher::can_play(cx),
            Toggle::PrismLauncher => !launcher::is_only(cx),
            _ => true,
        }
    }

    /// `toggle`'s switch, then whatever else belongs to it.
    fn render_toggle(
        &self,
        toggle: Toggle,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> impl IntoIterator<Item = AnyElement> + use<> {
        let on = settings.get(toggle);
        let switch = widgets::setting_switch(toggle.setting().key, on)
            .debug_selector(move || toggle.setting().key.into())
            .on_click(cx.listener(move |this, _, _, cx| this.run(Op::Set(toggle, !on), cx)));
        let more = match toggle {
            Toggle::CollectData => Some(self.render_usage(cx).into_any_element()),
            // With one of them off there is nothing to prefer.
            Toggle::Modrinth if on && settings.get(Toggle::CurseForge) => {
                (Provider::available().len() > 1).then(|| {
                    let field = v_flex()
                        .gap_2()
                        .child(self.preferred_provider.field())
                        .child(hint(t("preferredProviderHint")));
                    setting(t("preferredProvider"), field).into_any_element()
                })
            }
            Toggle::LauncherOnly => {
                let import = launcher::is_only(cx).then(|| self.prism_import(true, cx));
                let parts = v_flex()
                    .child(hint(t("launcherOnlyHint")))
                    .children(import.flatten());
                Some(parts.into_any_element())
            }
            Toggle::PrismLauncher => {
                let folder = on.then(|| self.render_prism_folder(settings, cx).into_any_element());
                let parts = folder.into_iter().chain(self.prism_import(on, cx));
                Some(div().children(parts).into_any_element())
            }
            Toggle::ExperimentalFeatures => self.autostart.map(|on| {
                let switch = widgets::setting_switch("launchAtLogin", on)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_autostart(!on, cx)));
                switch_row(switch, t("launchAtLogin")).into_any_element()
            }),
            _ => None,
        };
        std::iter::once(switch_row(switch, toggle.label()).into_any_element()).chain(more)
    }

    /// What the user can do about their usage data.
    fn render_usage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .items_start()
            .child(
                link_button("collect-data", Tone::Neutral, t("collectData")).on_click(
                    cx.listener(|this, _, _, cx| this.run(Op::Set(Toggle::CollectData, true), cx)),
                ),
            )
            .child(
                link_button(
                    "public-usage",
                    Tone::Neutral,
                    t_with("viewPublicUsage", &[("productName", &t("productName"))]),
                )
                .on_click(|_, _, cx| cx.open_url(PUBLIC_USAGE_URL)),
            )
            .child(
                link_button("own-usage", Tone::Neutral, t("viewYourUsageData"))
                    .on_click(cx.listener(|this, _, _, cx| this.open_own_usage(cx))),
            )
            .child(
                link_button("delete-usage", Tone::Destructive, t("deleteYourUsageData")).on_click(
                    cx.listener(|this, _, _, cx| this.run(Op::Set(Toggle::CollectData, false), cx)),
                ),
            )
    }

    fn render_settings(
        &self,
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        v_flex()
            .debug_selector(|| "settings".into())
            .child(panel(t_with(
                "currentVersion",
                &[
                    ("version", env!("CARGO_PKG_VERSION")),
                    ("runtimeName", RUNTIME.0),
                    ("runtimeVersion", RUNTIME.1),
                ],
            )))
            // Minecraft's usage guidelines ask for this, and for whom to contact.
            .child(
                div()
                    .mt_2()
                    .text_center()
                    .text_sm()
                    .text_color(theme::palette().text_muted)
                    .child(t_with("minecraftNotice", &[("email", CONTACT_EMAIL)])),
            )
            .children(update_channel(window, cx).map(|field| setting(t("updateChannel"), field)))
            .child(setting(t("language"), self.language.field()))
            .child(self.render_color_theme(cx))
            .child(self.render_ui_scale(cx))
            .child(
                panel(settings.mc_folder.clone()).mt_4().child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap_4()
                        .child(
                            widgets::block_button(
                                "reset-mc-folder",
                                Tone::Control,
                                t("resetMinecraftFolder"),
                                None,
                            )
                            .flex_1()
                            .min_w(rems(14.))
                            .min_h_10()
                            .px_4()
                            .on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.run(Op::MinecraftFolder(None), cx)
                                }),
                            ),
                        )
                        .child(
                            widgets::block_button(
                                "override-mc-folder",
                                Tone::Control,
                                t("overrideMinecraftFolder"),
                                None,
                            )
                            .flex_1()
                            .min_w(rems(14.))
                            .min_h_10()
                            .px_4()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick_folder(
                                    t("overrideMinecraftFolder"),
                                    |folder| Op::MinecraftFolder(Some(folder)),
                                    cx,
                                )
                            })),
                        ),
                ),
            )
            .children(
                Toggle::ALL
                    .into_iter()
                    .flat_map(|toggle| match Self::offers(toggle, cx) {
                        true => Some(self.render_toggle(toggle, settings, cx)),
                        false => None,
                    })
                    .flatten(),
            )
            .child(self.network.clone())
            .children(self.launcher_defaults(settings, cx))
            .child(
                v_flex()
                    .items_start()
                    .child(
                        link_button("terms", Tone::Neutral, t("termsOfService"))
                            .on_click(|_, _, cx| cx.open_url(TERMS_URL)),
                    )
                    .child(
                        link_button("privacy", Tone::Neutral, t("privacyPolicy"))
                            .on_click(|_, _, cx| cx.open_url(PRIVACY_URL)),
                    ),
            )
    }

    /// Folds the launcher's defaults out, or back in.
    #[cfg(all(feature = "launcher", feature = "screenshot"))]
    pub fn preview_launcher_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.launcher
            .update(cx, |defaults, cx| defaults.toggle(window, cx));
    }

    #[cfg(all(feature = "launcher", feature = "screenshot"))]
    pub fn prism_import_view(&self) -> Entity<super::instances::prism_import::PrismImport> {
        self.prism_import.clone()
    }

    /// How Quadrant's own instances start, while the launcher is shown.
    fn launcher_defaults(&self, settings: &Settings, cx: &mut Context<Self>) -> Option<AnyElement> {
        #[cfg(feature = "launcher")]
        return launcher::is_shown(cx).then(|| {
            v_flex()
                .child(self.folder.clone())
                .child(self.launcher.clone())
                .child(self.render_games(&settings.games, cx))
                .into_any_element()
        });
        #[cfg(not(feature = "launcher"))]
        {
            let _ = (settings, cx);
            None
        }
    }

    /// The way to copy Prism Launcher's instances, while the launcher can make
    /// some. Of a copy that runs, the way out stays when it no longer can and
    /// when Prism Launcher is turned `on` no longer.
    fn prism_import(&self, on: bool, cx: &mut App) -> Option<AnyElement> {
        #[cfg(feature = "launcher")]
        return if !launcher::is_shown(cx) {
            None
        } else if on && launcher::can_play(cx) {
            Some(self.prism_import.clone().into_any_element())
        } else {
            self.prism_import
                .update(cx, |import, cx| import.render_progress(cx))
        };
        #[cfg(not(feature = "launcher"))]
        {
            let _ = (on, cx);
            None
        }
    }

    fn render_prism_folder(&self, settings: &Settings, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .flex_wrap()
            .items_center()
            .gap_4()
            .w_full()
            .p_4()
            .my_4()
            .bg(theme::palette().surface)
            .rounded(theme::radius_card())
            .child(
                div()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .child(t("prismLauncherFolder")),
            )
            .child(
                div()
                    .flex_1()
                    .flex_basis(rems(15.))
                    .min_w_0()
                    .px_4()
                    .py_2()
                    .bg(theme::palette().control)
                    .rounded(theme::radius_card())
                    .overflow_hidden()
                    .truncate()
                    .child(
                        settings
                            .prism_folder
                            .clone()
                            .map(SharedString::from)
                            .unwrap_or_else(|| t("prismLauncherFolderAuto")),
                    ),
            )
            .child(
                widgets::pill_button(
                    "choose-prism-folder",
                    Tone::Control,
                    t("choosePrismLauncherFolder"),
                    None,
                    cx,
                )
                .px_2()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pick_folder(
                        t("prismLauncherFolder"),
                        |folder| Op::PrismFolder(Some(folder)),
                        cx,
                    )
                })),
            )
            .child(
                widgets::pill_button(
                    "reset-prism-folder",
                    Tone::Control,
                    t("resetPrismLauncherFolder"),
                    None,
                    cx,
                )
                .px_2()
                .on_click(cx.listener(|this, _, _, cx| this.run(Op::PrismFolder(None), cx))),
            )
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

/// A setting that isn't a switch: its bold label over its `field`.
fn setting(label: SharedString, field: Div) -> Div {
    v_flex()
        .my_4()
        .font_weight(FontWeight::BOLD)
        .child(label)
        .child(field.my_4())
}

/// What there is to know about a setting, under it.
fn hint(text: impl Into<SharedString>) -> Div {
    div()
        .max_w(rems(40.))
        .text_sm()
        .font_weight(FontWeight::NORMAL)
        .text_color(theme::palette().text_muted)
        .child(text.into())
}

/// A setting's `switch` with its bold label.
fn switch_row(switch: impl IntoElement, label: SharedString) -> impl IntoElement {
    h_flex()
        .my_4()
        .font_weight(FontWeight::BOLD)
        .child(switch)
        .child(div().flex_1().min_w_0().ml_4().child(label))
}

fn link_button(id: &'static str, tone: Tone, label: SharedString) -> Glow {
    widgets::block_button(id, tone, label, None)
        .w_auto()
        .max_w_full()
        .min_h_10()
        .px_4()
        .my_2()
}

/// A `bg-slate-800` panel around a `bg-slate-700` line of text.
fn panel(text: impl Into<SharedString>) -> gpui::Div {
    v_flex()
        .w_full()
        .items_center()
        .p_4()
        .bg(theme::palette().surface)
        .rounded(theme::radius_card())
        .child(
            div()
                .my_2()
                .max_w_full()
                .p_4()
                .bg(theme::palette().control)
                .rounded(theme::radius_card())
                .font_weight(FontWeight::EXTRA_BOLD)
                .overflow_hidden()
                .child(text.into()),
        )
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
                #[cfg(feature = "launcher")]
                self.show_games(window, cx);
                self.render_settings(&settings, window, cx)
            }
        };
        div()
            .id("settings")
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .mt_2()
                    .mx_8()
                    .pb_4()
                    .child(
                        div().my_4().flex().child(
                            widgets::heading(t("someSettingsRequireReload"))
                                .min_w_0()
                                .max_w_full()
                                .p_3()
                                .rounded(theme::radius_card())
                                .bg(theme::palette().surface)
                                .text_2xl()
                                .font_weight(FontWeight::EXTRA_BOLD),
                        ),
                    )
                    .child(arriving(body, "body", !loading, PART)),
            )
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
                Toggle::PrismLauncher
            ]
        );
    }

    /// An open page that has read the settings.
    fn open(
        dir: &std::path::Path,
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<SettingsPage>, gpui::VisualTestContext) {
        let (page, mut cx) = crate::test_app::open(dir, cx, SettingsPage::new);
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
        let prefs = Prefs {
            locale: Locale::Turkish,
            chosen_locale: Some(Locale::Turkish),
            color_theme: mine.clone(),
            ..Prefs::default()
        };
        // Not `apply`, which would change the language of every test.
        cx.update(|_, cx| cx.set_global(prefs));
        let turkish = Some(Some(Locale::Turkish));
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
