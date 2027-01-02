//! `--screenshot <dir>` (feature `screenshot`): renders the window's own frames
//! to PNGs and quits. It reads gpui's scene, not the screen, so other windows
//! never end up in the picture. The window stays hidden, so the user's clicks
//! can't land on it while it is driven.
//!
//! A picture belongs to a `Scene`, which starts from the default window on the
//! list of modpacks and makes the rest of its state itself, so it can also be
//! taken alone. Bring a page into a state through its ordinary methods; only
//! what those can't reach goes in the page's `preview.rs`. Only the harness
//! draws the hidden window, so work a view defers until after it renders (a
//! dialog it opens from `render`) needs an extra `Stage::draw` before the
//! picture.

mod account;
mod actions;
mod camera;
#[cfg(feature = "launcher")]
mod entry_tabs;
mod favorites;
mod files;
mod friends;
#[cfg(feature = "launcher")]
mod game_settings;
#[cfg(windows)]
mod hit_test;
mod installed_content;
mod introduction;
#[cfg(feature = "launcher")]
mod launcher_only;
#[cfg(feature = "launcher")]
mod list;
#[cfg(feature = "launcher")]
mod log_tab;
#[cfg(feature = "launcher")]
mod log_text;
#[cfg(feature = "launcher")]
mod log_window;
mod manage;
#[cfg(feature = "launcher")]
mod minecraft;
#[cfg(feature = "launcher")]
mod mod_search;
mod modpacks;
mod mods;
mod mods_tab;
mod motion;
mod moves;
mod notes;
mod pack_content;
mod pack_history;
#[cfg(feature = "launcher")]
mod pack_server;
#[cfg(feature = "launcher")]
mod play;
mod samples;
mod settings;
#[cfg(feature = "launcher")]
mod sign_in;
#[cfg(feature = "launcher")]
mod start;
mod store;
mod title_bar;

use std::{path::PathBuf, time::Duration};

use anyhow::{Context as _, Result, ensure};
use gpui::{App, Pixels, Size, px, size};

use super::stage::Stage;
use crate::{app, launcher};
use camera::Camera;

pub use title_bar::watched;

/// Long enough for the first host calls to answer and the page to redraw.
const SETTLE: Duration = Duration::from_secs(3);

/// Long enough for an install page's own requests and its pictures to arrive.
const NETWORK_SETTLE: Duration = Duration::from_secs(8);

/// As narrow as the window gets, and a little higher than it has to be.
const SMALLEST: Size<Pixels> = size(px(800.), px(600.));

/// The window most pictures show, the size a run opens it at.
const WINDOW: Size<Pixels> = size(px(1150.), px(720.));

/// A set of pictures. Each starts from the window as a run opens it, on the
/// list of modpacks, and makes whatever else it needs, so that
/// `QUADRANT_NATIVE_SCREENSHOT_ONLY=<name>` can take it alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scene {
    /// The title bar and the notification panel.
    TitleBar,
    /// The list of modpacks, its menus and dialogs, and a pack's Details.
    Modpacks,
    /// Every kind of snackbar.
    Snackbars,
    /// Search, an install page and the update check of Current modpack.
    Mods,
    /// The mods of a modpack with everything that is done to them.
    ModsTab,
    PackContent,
    /// What was changed in a modpack, and the question before it goes back.
    PackHistory,
    /// Search for modpacks, the page of one, and the files only the player can
    /// download.
    Packs,
    /// The grids that follow the window's width.
    Widths,
    /// A card at work beside idle ones.
    Busy,
    /// A pack's Details scrolled, and the list on the way back.
    Details,
    /// The last row of a long list, at several widths.
    Reach,
    /// The "Install to" picker for resource packs.
    InstallTo,
    /// The favorites in Search, and several of them for a modpack.
    Favorites,
    /// The Manage tab of a modpack, with the launcher or without.
    Manage,
    /// Notes and tags wherever they are shown, and the dialog for them.
    Notes,
    Settings,
    /// The settings that change the whole window.
    Prefs,
    Themes,
    /// The fonts to choose from and what they do to the pages.
    Fonts,
    InstalledContent,
    /// Files dropped on the window, what they are, and the export dialog.
    Files,
    /// A modpack taken to another version, and compared with another one.
    Moves,
    Account,
    /// The Friends page, the dialogs about playing together, and friends
    /// wherever else they are.
    Friends,
    /// The introduction on a first start, and the one about friends.
    Introduction,
    /// The Play page and what it opens, with games made for it.
    #[cfg(feature = "launcher")]
    Play,
    /// What there is to choose for a game, in its entry and in the settings.
    #[cfg(feature = "launcher")]
    GameSettings,
    /// The menu of the arrow beside Play.
    #[cfg(feature = "launcher")]
    Start,
    /// The order, the groups and the icons of the list, with the launcher or
    /// without.
    #[cfg(feature = "launcher")]
    List,
    /// The lines of a log, searched and selected.
    #[cfg(feature = "launcher")]
    Log,
    /// The Log tab, its dialogs, and a crash wherever it is told of.
    #[cfg(feature = "launcher")]
    LogTab,
    /// The search for a broken mod.
    #[cfg(feature = "launcher")]
    ModSearch,
    /// The log in a window of its own.
    #[cfg(feature = "launcher")]
    LogWindow,
    /// The worlds, servers and data packs of a game.
    #[cfg(feature = "launcher")]
    Worlds,
    /// A modpack that is for a server, and the server that is made of one.
    #[cfg(feature = "launcher")]
    PackServer,
    /// The pictures taken in a game.
    #[cfg(feature = "launcher")]
    Screenshots,
    /// What asks the signed-out for a Quadrant ID, once everybody has the
    /// launcher.
    #[cfg(feature = "launcher")]
    SignIn,
    /// The pages without the other launchers, and the switch for it.
    #[cfg(feature = "launcher")]
    LauncherOnly,
    /// Quadrant Sync and Quadrant Share on the list of modpacks.
    Cloud,
    /// Frames from the page transitions.
    Motion,
    /// Frames of a button as the pointer comes, presses it and goes.
    Buttons,
    /// Frames of the snackbar, the notifications panel and the ringing bell.
    Panels,
    /// Frames of the pages and of what comes in on them, slowed down.
    Pages,
    /// Frames of the tabs of a modpack's page and of what they show, slowed down.
    #[cfg(feature = "launcher")]
    Tabs,
    /// Frames of the mod cards, an install page and the filters, slowed down.
    Cards,
    /// Frames of one install page over another in a see-through window.
    Glass,
    /// The title bar's update button.
    #[cfg(feature = "updater")]
    Updater,
    /// The list of modpacks shown again after a setting changed.
    Revalidate,
}

impl Scene {
    const ALL: &[Scene] = &[
        Scene::TitleBar,
        Scene::Modpacks,
        Scene::Snackbars,
        Scene::Mods,
        Scene::ModsTab,
        Scene::PackContent,
        Scene::PackHistory,
        Scene::Packs,
        Scene::Widths,
        Scene::Busy,
        Scene::Details,
        Scene::Reach,
        Scene::InstallTo,
        Scene::Favorites,
        Scene::Manage,
        Scene::Notes,
        Scene::Settings,
        Scene::Prefs,
        Scene::Themes,
        Scene::Fonts,
        Scene::InstalledContent,
        Scene::Files,
        Scene::Moves,
        Scene::Account,
        Scene::Friends,
        Scene::Introduction,
        #[cfg(feature = "launcher")]
        Scene::Play,
        #[cfg(feature = "launcher")]
        Scene::GameSettings,
        #[cfg(feature = "launcher")]
        Scene::Start,
        #[cfg(feature = "launcher")]
        Scene::List,
        #[cfg(feature = "launcher")]
        Scene::Log,
        #[cfg(feature = "launcher")]
        Scene::LogTab,
        #[cfg(feature = "launcher")]
        Scene::ModSearch,
        #[cfg(feature = "launcher")]
        Scene::LogWindow,
        #[cfg(feature = "launcher")]
        Scene::Worlds,
        #[cfg(feature = "launcher")]
        Scene::PackServer,
        #[cfg(feature = "launcher")]
        Scene::Screenshots,
        #[cfg(feature = "launcher")]
        Scene::SignIn,
        #[cfg(feature = "launcher")]
        Scene::LauncherOnly,
        Scene::Cloud,
        Scene::Motion,
        Scene::Buttons,
        Scene::Panels,
        Scene::Pages,
        #[cfg(feature = "launcher")]
        Scene::Tabs,
        Scene::Cards,
        Scene::Glass,
        #[cfg(feature = "updater")]
        Scene::Updater,
        Scene::Revalidate,
    ];

    fn name(self) -> &'static str {
        match self {
            Scene::TitleBar => "title-bar",
            Scene::Modpacks => "modpacks",
            Scene::Snackbars => "snackbars",
            Scene::Mods => "mods",
            Scene::ModsTab => "mods-tab",
            Scene::PackContent => "pack-content",
            Scene::PackHistory => "pack-history",
            Scene::Packs => "packs",
            Scene::Widths => "widths",
            Scene::Busy => "busy",
            Scene::Details => "details",
            Scene::Reach => "reach",
            Scene::InstallTo => "install-to",
            Scene::Favorites => "favorites",
            Scene::Manage => "manage",
            Scene::Notes => "notes",
            Scene::Settings => "settings",
            Scene::Prefs => "prefs",
            Scene::Themes => "themes",
            Scene::Fonts => "fonts",
            Scene::InstalledContent => "installed-content",
            Scene::Files => "files",
            Scene::Moves => "moves",
            Scene::Account => "account",
            Scene::Friends => "friends",
            Scene::Introduction => "introduction",
            #[cfg(feature = "launcher")]
            Scene::Play => "play",
            #[cfg(feature = "launcher")]
            Scene::GameSettings => "game-settings",
            #[cfg(feature = "launcher")]
            Scene::Start => "start",
            #[cfg(feature = "launcher")]
            Scene::List => "list",
            #[cfg(feature = "launcher")]
            Scene::Log => "log",
            #[cfg(feature = "launcher")]
            Scene::LogTab => "log-tab",
            #[cfg(feature = "launcher")]
            Scene::ModSearch => "mod-search",
            #[cfg(feature = "launcher")]
            Scene::LogWindow => "log-window",
            #[cfg(feature = "launcher")]
            Scene::Worlds => "worlds",
            #[cfg(feature = "launcher")]
            Scene::PackServer => "pack-server",
            #[cfg(feature = "launcher")]
            Scene::Screenshots => "screenshots",
            #[cfg(feature = "launcher")]
            Scene::SignIn => "sign-in",
            #[cfg(feature = "launcher")]
            Scene::LauncherOnly => "launcher-only",
            Scene::Cloud => "cloud",
            Scene::Motion => "motion",
            Scene::Buttons => "buttons",
            Scene::Panels => "panels",
            Scene::Pages => "pages",
            #[cfg(feature = "launcher")]
            Scene::Tabs => "tabs",
            Scene::Cards => "cards",
            Scene::Glass => "glass",
            #[cfg(feature = "updater")]
            Scene::Updater => "updater",
            Scene::Revalidate => "revalidate",
        }
    }

    fn needs_launcher(self) -> bool {
        #[cfg(feature = "launcher")]
        return matches!(
            self,
            Scene::Play
                | Scene::Tabs
                | Scene::GameSettings
                | Scene::Start
                | Scene::Log
                | Scene::LogTab
                | Scene::ModSearch
                | Scene::LogWindow
                | Scene::Worlds
                | Scene::PackServer
                | Scene::Screenshots
                | Scene::SignIn
                | Scene::LauncherOnly
        );
        #[cfg(not(feature = "launcher"))]
        false
    }

    /// The scenes to take: all there are with or without the launcher shown, or
    /// the one `only` names.
    fn picked(only: Option<&str>, launcher: bool) -> Result<Vec<Scene>> {
        let scenes: Vec<_> = Self::ALL
            .iter()
            .copied()
            .filter(|scene| launcher || !scene.needs_launcher())
            .collect();
        let Some(only) = only else {
            return Ok(scenes);
        };
        let scene = scenes.iter().find(|scene| scene.name() == only);
        let scene = scene.with_context(|| {
            let names: Vec<_> = scenes.iter().map(|scene| scene.name()).collect();
            format!("no scene {only}; pick one of {}", names.join(", "))
        })?;
        Ok(vec![*scene])
    }

    async fn shoot(self, stage: &Stage, camera: &Camera) -> Result<()> {
        match self {
            Scene::TitleBar => title_bar::title_bar(stage, camera).await,
            Scene::Modpacks => modpacks::list(stage, camera).await,
            Scene::Snackbars => title_bar::snackbars(stage, camera).await,
            Scene::Mods => mods::pages(stage, camera).await,
            Scene::ModsTab => mods_tab::tab(stage, camera).await,
            Scene::PackContent => pack_content::pages(stage, camera).await,
            Scene::PackHistory => pack_history::dialogs(stage, camera).await,
            Scene::Packs => mods::packs(stage, camera).await,
            Scene::Widths => mods::widths(stage, camera).await,
            Scene::Busy => mods::busy(stage, camera).await,
            Scene::Details => modpacks::details(stage, camera).await,
            Scene::Reach => modpacks::reach(stage, camera).await,
            Scene::InstallTo => mods::install_to(stage, camera).await,
            Scene::Favorites => favorites::pages(stage, camera).await,
            Scene::Manage => manage::pages(stage, camera).await,
            Scene::Notes => notes::pages(stage, camera).await,
            Scene::Settings => settings::page(stage, camera).await,
            Scene::Prefs => settings::prefs(stage, camera).await,
            Scene::Themes => settings::themes(stage, camera).await,
            Scene::Fonts => settings::fonts(stage, camera).await,
            Scene::InstalledContent => installed_content::page(stage, camera).await,
            Scene::Files => files::page(stage, camera).await,
            Scene::Moves => moves::dialogs(stage, camera).await,
            Scene::Account => account::page(stage, camera).await,
            Scene::Friends => friends::page(stage, camera).await,
            Scene::Introduction => introduction::pages(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::Play => play::page(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::GameSettings => game_settings::page(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::Start => start::menus(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::List => list::arranged(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::Log => log_text::log(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::LogTab => log_tab::tab(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::ModSearch => mod_search::dialog(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::LogWindow => log_window::window(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::Worlds => entry_tabs::worlds(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::PackServer => pack_server::page(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::Screenshots => entry_tabs::screenshots(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::SignIn => sign_in::to_play(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::LauncherOnly => launcher_only::pages(stage, camera).await,
            Scene::Cloud => account::cloud(stage, camera).await,
            Scene::Motion => motion::transitions(stage, camera).await,
            Scene::Buttons => motion::buttons(stage, camera).await,
            Scene::Panels => motion::panels(stage, camera).await,
            Scene::Pages => motion::pages(stage, camera).await,
            #[cfg(feature = "launcher")]
            Scene::Tabs => play::tabs(stage, camera).await,
            Scene::Cards => motion::cards(stage, camera).await,
            Scene::Glass => motion::see_through(stage, camera).await,
            #[cfg(feature = "updater")]
            Scene::Updater => title_bar::updater(stage, camera).await,
            Scene::Revalidate => modpacks::revalidate(stage, camera).await,
        }
    }
}

/// Whether this runs in the compositor `scripts/store-screenshots.sh` starts,
/// which shows nothing but this window. The window is visible there and only
/// the published pictures are taken, or every picture when
/// `QUADRANT_NATIVE_SCREENSHOT_ALL` is set (`scripts/screenshots-linux.sh`).
fn in_private_session() -> bool {
    cfg!(target_os = "linux")
        && std::env::var("WAYLAND_DISPLAY")
            .is_ok_and(|display| display.starts_with("quadrant-shots-"))
}

/// Opens the window and renders everything into `dir`. Outside a private
/// session the window never shows or takes focus, so the user's clicks can't
/// reach it. There `QUADRANT_NATIVE_SCREENSHOT_ONLY=store` takes the published
/// pictures (`scripts\store-screenshots.ps1`).
pub fn run(dir: PathBuf, cx: &mut App) {
    #[cfg(feature = "launcher")]
    crate::fonts::find_log_font(cx);
    let mut options = app::window_options(cx);
    options.show = in_private_session();
    options.focus = options.show;
    Stage::open("screenshot", options, cx, async move |stage| {
        let camera = Camera::new(dir)?;
        let only = std::env::var("QUADRANT_NATIVE_SCREENSHOT_ONLY").ok();
        let published =
            in_private_session() && std::env::var_os("QUADRANT_NATIVE_SCREENSHOT_ALL").is_none();
        if published || only.as_deref() == Some("store") {
            return store::published(stage, &camera).await;
        }
        let mut failed = Vec::new();
        let launcher = stage.update(|_, cx| launcher::is_shown(cx))?;
        for scene in Scene::picked(only.as_deref(), launcher)? {
            stage.reset().await?;
            if let Err(error) = scene.shoot(stage, &camera).await {
                failed.push(format!("{}: {error:#}", scene.name()));
            }
        }
        ensure!(failed.is_empty(), "{}", failed.join("; "));
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scene_is_picked_by_its_name() {
        assert_eq!(Scene::picked(None, true).unwrap(), Scene::ALL);
        for scene in Scene::ALL {
            let picked = Scene::picked(Some(scene.name()), true);
            assert_eq!(picked.unwrap(), [*scene]);
        }
        assert!(Scene::picked(Some("title"), true).is_err());
        assert!(Scene::picked(Some("play"), false).is_err());
    }
}
