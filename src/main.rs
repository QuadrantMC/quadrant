// No console window on Windows; `console` explains where output goes.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod args;
mod assets;
mod autostart;
mod backend;
mod color_theme;
mod console;
mod crash;
mod deep_link;
mod dialog;
mod events;
mod fonts;
#[cfg(any(feature = "screenshot", feature = "perf"))]
mod harness;
mod i18n;
mod installs;
#[cfg(feature = "launcher")]
mod instances;
mod launcher;
mod loadable;
mod local_packs;
mod minecraft_versions;
mod mod_catalog;
mod motion;
mod notifications;
mod ops;
mod pages;
mod platform;
mod prefs;
mod remote_images;
mod report;
mod route;
mod session;
mod sign_in;
mod snackbar;
mod startup;
mod taskbar;
#[cfg(test)]
mod test_app;
mod theme;
mod tray;
#[cfg(feature = "updater")]
mod updater;
mod web;
mod widgets;

use std::{ffi::OsString, path::PathBuf, process::ExitCode};

use anyhow::Result;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use gpui::{App, Application, WindowHandle};
use gpui_component::Root;
use quadrant_host::{
    app_paths::Launch,
    single_instance::{self, Claim, Serving},
};

use crate::{
    args::{Args, Mode, Relaunch},
    console::Console,
    route::Route,
    startup::Services,
};

/// The Tauri app's identifier, whose data folder this app shares.
const APP_IDENTIFIER: &str = "dev.mrquantumoff.mcmodpackmanager";
/// Quadrant's identity, which this app takes over from the Tauri app: its
/// installers, Start menu entry, taskbar group and login item replace the
/// Tauri app's, and its updates install over it.
const PRODUCT_NAME: &str = "Quadrant";
const BUNDLE_IDENTIFIER: &str = APP_IDENTIFIER;

/// The Wayland app id. Desktops match it to the desktop file of that name for
/// the window's name and icon. Packages call theirs `quadrant_next.desktop`,
/// after the binary; Flatpak renames it to the app's Flatpak id.
fn desktop_id() -> String {
    std::env::var("FLATPAK_ID").unwrap_or_else(|_| "quadrant_next".into())
}

/// This instance's hold on the single instance socket, which the updater
/// releases before it starts the installed app.
#[cfg_attr(
    not(feature = "updater"),
    expect(dead_code, reason = "only the updater takes the socket back")
)]
pub struct SingleInstance {
    pub serving: Serving,
    data_dir: PathBuf,
    links: UnboundedSender<Vec<String>>,
}

impl gpui::Global for SingleInstance {}

impl SingleInstance {
    fn serve(
        primary: single_instance::Primary,
        data_dir: PathBuf,
        links: UnboundedSender<Vec<String>>,
    ) -> Self {
        let forward = links.clone();
        let serving = primary.serve(move |urls| {
            let _ = forward.unbounded_send(urls);
        });
        Self {
            serving,
            data_dir,
            links,
        }
    }

    /// Listens for later launches again, after an install released the
    /// socket and then failed to start the new app, so this instance keeps
    /// being the one they reach.
    #[cfg(feature = "updater")]
    pub fn reclaim(cx: &mut App) {
        let Some(old) = cx.try_global::<Self>() else {
            return;
        };
        let (data_dir, links) = (old.data_dir.clone(), old.links.clone());
        match single_instance::claim(&data_dir, &[], false) {
            Ok(Claim::Primary(primary)) => cx.set_global(Self::serve(primary, data_dir, links)),
            Ok(Claim::Forwarded) => log::warn!("Another instance took the single-instance socket"),
            Err(error) => {
                log::warn!("Later launches will start instances of their own: {error:#}")
            }
        }
    }
}

/// A run the user drives: one window, which closes into the tray and which
/// links and later launches bring back.
struct UserRun {
    args: Args,
    /// The data folder in use, resolved.
    data_dir: PathBuf,
    start_page: Route,
    console: Console,
    /// A crash started this run.
    recovered: bool,
    /// Where later launches reach this one; `None` when the socket failed.
    primary: Option<single_instance::Primary>,
    /// Links from this launch, from later launches and from macOS's open
    /// events, in the order they come.
    links: UnboundedSender<Vec<String>>,
    inbox: UnboundedReceiver<Vec<String>>,
}

impl UserRun {
    /// Starts what works in the background and opens the window.
    fn start(self, cx: &mut App) {
        if self.recovered {
            let text = i18n::t("errorBoundaryTitle");
            snackbar::show(cx, snackbar::SnackbarKind::Error, text);
        }
        notifications::fetch_news(cx);
        #[cfg(feature = "updater")]
        if !self.args.no_updater {
            updater::Updater::start(self.args.relaunch(Relaunch::Replace), cx);
        }
        startup::start_background_jobs(&self.args, cx);

        let start_page = self.start_page;
        let open = move |cx: &mut App| app::open_window(app::window_options(cx), start_page, cx);
        let Args {
            autostart,
            background,
            ..
        } = self.args;
        // On Linux, `--autostart` starts straight into the tray without
        // creating and immediately closing a window. If no tray is available,
        // fall through and open the window normally so the app stays reachable.
        if cfg!(target_os = "linux") && autostart && !background && tray::install(None, open, cx) {
            self.connect(None, cx);
            return;
        }
        let mut options = app::window_options(cx);
        // Elsewhere the window opens hidden, for the tray to show later.
        options.show = !autostart || cfg!(target_os = "linux");
        options.focus = options.show && !background;
        let window = app::open_window(options, start_page, cx);
        cx.spawn(async move |cx| {
            let window = match window.await {
                Ok(window) => window,
                Err(error) => {
                    self.console
                        .fatal(&format!("failed to open the window: {error:#}"));
                    std::process::exit(1);
                }
            };
            cx.update(|cx| {
                if !background && !autostart {
                    cx.activate(true);
                }
                if !background {
                    tray::install(Some(window), open, cx);
                }
                tray::watch_close(window, cx);
                if autostart {
                    tray::start_hidden(window, cx);
                }
                self.connect(Some(window), cx);
            });
        })
        .detach();
    }

    /// Shows progress on the taskbar and follows links from here on, those of
    /// this launch first.
    fn connect(self, window: Option<WindowHandle<Root>>, cx: &mut App) {
        taskbar::install(window, cx);
        if !self.args.urls.is_empty() {
            let _ = self.links.unbounded_send(self.args.urls);
        }
        if let Some(primary) = self.primary {
            cx.set_global(SingleInstance::serve(primary, self.data_dir, self.links));
        }
        app::open_links(self.inbox, window, cx);
    }
}

/// A launch that runs, rather than handing its links to a running one.
struct Launched {
    args: Args,
    data_dir: PathBuf,
    primary: Option<single_instance::Primary>,
    services: Services,
}

/// `None` when another instance took the launch and this one is done.
fn launch(raw_args: Vec<OsString>, launched: Launch) -> Result<Option<Launched>> {
    let args = Args::parse(raw_args, |key| std::env::var_os(key))?.absolute()?;
    let data_dir = startup::data_folder(args.data_dir.as_deref())?;
    // Before the host starts, so a launch handed on leaves the config alone.
    let claim = args.interactive().then(|| {
        let handoff = launched == Launch::Handoff;
        single_instance::claim(&data_dir, &args.urls, handoff)
    });
    let primary = match claim.transpose() {
        Ok(Some(Claim::Forwarded)) => return Ok(None),
        Ok(Some(Claim::Primary(primary))) => Ok(Some(primary)),
        Ok(None) => Ok(None),
        Err(error) => Err(error),
    };
    let services = Services::start(&args)?;
    // The host has set up logging by now.
    let primary = primary.unwrap_or_else(|error| {
        log::warn!("Later launches will start instances of their own: {error:#}");
        None
    });
    Ok(Some(Launched {
        args,
        data_dir,
        primary,
        services,
    }))
}

/// Runs GPUI with `services` in place and leaves the rest to `drive`.
fn run(app: Application, services: Services, drive: impl FnOnce(&mut App) + 'static) {
    app.run(move |cx| {
        cx.set_app_identity(BUNDLE_IDENTIFIER, PRODUCT_NAME);
        cx.set_http_client(services.backend.http_client());
        services.install(cx);
        drive(cx);
    });
}

fn main() -> ExitCode {
    // Before any thread starts: it edits the environment.
    let launched = Launch::take();
    let restarted_at = crash::take_restart_marker();
    let raw_args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // Before parsing, so a bad argument is reported in the console too.
    let console = Console::setup(raw_args.iter().any(|arg| args::is_debug_flag(arg)));
    let Launched {
        args,
        data_dir,
        primary,
        services,
    } = match launch(raw_args, launched) {
        Ok(Some(launched)) => launched,
        Ok(None) => return ExitCode::SUCCESS,
        Err(error) => {
            console.fatal(&format!("{error:#}"));
            return ExitCode::FAILURE;
        }
    };
    if args.interactive() {
        // Before GPUI's platform, which panics when Windows won't set it up.
        crash::install(
            console,
            data_dir.clone(),
            args.relaunch(Relaunch::Replace),
            restarted_at,
        );
    }
    let app = Application::with_platform(platform::current()).with_assets(assets::Assets);
    match args.mode {
        Mode::Interactive => {
            let (links, inbox) = futures::channel::mpsc::unbounded();
            let opened = links.clone();
            app.on_open_urls(move |urls| {
                let _ = opened.unbounded_send(urls);
            });
            app.on_reopen(tray::reopen_from_os);
            let user_run = UserRun {
                args,
                data_dir,
                start_page: services.last_page,
                console,
                recovered: restarted_at.is_some(),
                primary,
                links,
                inbox,
            };
            run(app, services, |cx| user_run.start(cx));
        }
        #[cfg(feature = "screenshot")]
        Mode::Screenshot(dir) => run(app, services, |cx| harness::screenshot::run(dir, cx)),
        #[cfg(not(feature = "screenshot"))]
        Mode::Screenshot(_) => unreachable!("only screenshot builds take --screenshot"),
        #[cfg(feature = "perf")]
        Mode::Perf(plan) => run(app, services, |cx| harness::perf::run(plan, cx)),
    }
    ExitCode::SUCCESS
}
