//! The self-updater (feature `updater`): it downloads the newest release on the
//! `channel` setting's channel (quadrant-host's `updates`), checks it against
//! its minisign signature in the background, and installs it, which starts the
//! installed app and quits this one.
//!
//! It does that by itself only for what it finds as the app starts, within
//! [`STARTING`] or while the app waits in the tray, only when nothing would be
//! interrupted ([`is_busy`]), and once for each version. Otherwise the title
//! bar offers it.
//!
//! The app can sit in the tray for days, so an idle updater asks again every
//! [`updates::RECHECK_EVERY`], and after downloads that failed only once
//! [`updates::recheck_after`] is over. Choosing another channel drops what was
//! found and starts over. The install lets go of the single instance socket
//! before it starts the installed app, which claims it; when that start
//! fails, [`SingleInstance::reclaim`] takes it back.

use std::{
    ffi::OsString,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Context as _;
use gpui::{
    AnyElement, App, AppContext as _, AsyncApp, Context, Div, Entity, Global, IntoElement as _,
    Task, Window,
};
use gpui_component::{Root, WindowExt as _};
use quadrant_core::{
    events::Progress,
    settings::{CHANNEL, Channel, UPDATE_TRIED},
};
use quadrant_host::{
    app_paths::{self, Launch},
    updates::{self, Update},
};
use tokio::sync::{oneshot, watch};

use crate::{
    SingleInstance,
    assets::MdIcon,
    backend::Backend,
    i18n::{describe, t},
    ops,
    snackbar::{self, SnackbarKind},
    taskbar::{self, Job},
    theme::Tone,
    tray,
    widgets::{self, Button, Choice, Picker},
};

const USER_AGENT: &str = concat!("QuadrantMC/quadrant/v", env!("CARGO_PKG_VERSION"));
/// The package name the Linux packages install under: Quadrant's, so a
/// package upgrade replaces the Tauri app's.
const PACKAGE: &str = "quadrant";
/// Debug builds only: an update server to ask instead of Quadrant's, for
/// testing the whole update against a local one. Plain http is allowed then.
const ENDPOINT_OVERRIDE: &str = "QUADRANT_NATIVE_UPDATE_ENDPOINT";

/// How long after its start the app may still quit for an update by itself.
/// Later the user is in the middle of something.
const STARTING: Duration = Duration::from_secs(60);

/// What the title bar shows. Checking and failures show nothing; they are
/// logged.
pub enum Status {
    Idle,
    /// Downloading, `0.0..=1.0` done.
    Downloading(f32),
    Ready(Arc<Update>),
    Installing,
}

impl Status {
    /// Whether the timer should look for a release now: not while one is
    /// downloading, waiting to be installed or installing.
    fn rechecks(&self) -> bool {
        matches!(self, Self::Idle)
    }

    /// Whether a changed channel starts the check over. An install under way
    /// can't be taken back.
    fn restarts_on_channel_change(&self) -> bool {
        !matches!(self, Self::Installing)
    }
}

pub struct Updater {
    check: Arc<updates::Updater>,
    /// What the installed release is started with.
    relaunch_args: Vec<OsString>,
    status: Status,
    /// Until when what the check at the start finds is installed by itself.
    /// `None` once it has answered, or where the user decides.
    starting_until: Option<Instant>,
    work: Task<()>,
    /// Asks for a release again every [`updates::RECHECK_EVERY`], but not
    /// before `retry_at`.
    timer: Task<()>,
    /// Downloads that failed in a row, on this channel.
    failed_downloads: u32,
    /// When the timer may download again after one failed.
    retry_at: Option<Instant>,
    /// The `channel` setting; `None` until read.
    channel: Option<Channel>,
    /// The settings page's picker, made once the channel is read and there is
    /// a window to show it in.
    channel_picker: Option<Picker<Channel>>,
}

struct GlobalUpdater(Entity<Updater>);

impl Global for GlobalUpdater {}

impl Updater {
    /// Starts checking for updates when this copy is an install that can
    /// replace itself, rather than a build in `target/` or a package a
    /// package manager updates, and records where it lives so a
    /// Quadrant-Native left behind can start it. The installed release is
    /// started with `relaunch_args`. `by_itself` is whether what the first
    /// check finds may be installed without asking.
    pub fn start(relaunch_args: Vec<OsString>, by_itself: bool, cx: &mut App) {
        let Some(bundle) = updates::detect(PACKAGE) else {
            log::info!("Not an installed copy; the updater stays off");
            return;
        };
        let override_server = cfg!(debug_assertions)
            .then(|| std::env::var(ENDPOINT_OVERRIDE).ok())
            .flatten();
        let check = updates::Updater {
            allow_http: override_server.is_some(),
            server: override_server.unwrap_or_else(|| updates::API_BASE.to_string()),
            ..check_for(bundle)
        };
        Backend::global(cx).run_logged(cx, "record the running app", |host| async move {
            if let Some(path) = app_paths::current_executable() {
                app_paths::record(&host, &path)?;
            }
            Ok(())
        });
        let updater = cx.new(|cx| {
            let mut updater = Self {
                relaunch_args,
                starting_until: by_itself.then(|| cx.background_executor().now() + STARTING),
                ..Self::new(check, Status::Idle)
            };
            updater.load_channel(cx);
            updater.check(cx);
            updater.recheck_on_a_timer(cx);
            updater
        });
        cx.set_global(GlobalUpdater(updater));
    }

    fn new(check: updates::Updater, status: Status) -> Self {
        Self {
            check: Arc::new(check),
            relaunch_args: Vec::new(),
            status,
            starting_until: None,
            work: Task::ready(()),
            timer: Task::ready(()),
            failed_downloads: 0,
            retry_at: None,
            channel: None,
            channel_picker: None,
        }
    }

    /// The running updater, when there is one.
    pub fn global(cx: &App) -> Option<Entity<Updater>> {
        cx.try_global::<GlobalUpdater>()
            .map(|global| global.0.clone())
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    /// Looks for a release on the channel in the settings and downloads it. Does nothing
    /// while a download or an install is under way.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Downloading(_) | Status::Installing) {
            return;
        }
        self.start_check(cx);
    }

    fn recheck_on_a_timer(&mut self, cx: &mut Context<Self>) {
        self.timer = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(updates::RECHECK_EVERY).await;
                let rechecked = this.update(cx, |this, cx| {
                    let waits = this
                        .retry_at
                        .is_some_and(|at| cx.background_executor().now() < at);
                    if this.status.rechecks() && !waits {
                        this.check(cx);
                    }
                });
                if rechecked.is_err() {
                    break;
                }
            }
        });
    }

    /// Starts a check, dropping the one under way, so its release can't
    /// come back after a newer check has answered.
    fn start_check(&mut self, cx: &mut Context<Self>) {
        let (progress, mut progress_seen) = watch::channel(None::<f32>);
        let check = self.check.clone();
        let job = Backend::global(cx).run(cx, move |host| async move {
            let channel = host.setting(&CHANNEL)?;
            check
                .check(channel, |done| {
                    progress.send_replace(Some(done));
                })
                .await
        });
        self.work = cx.spawn(async move |this, cx| {
            // The job owns the sender, so this ends when the job does.
            while progress_seen.changed().await.is_ok() {
                let Some(done) = *progress_seen.borrow_and_update() else {
                    continue;
                };
                let _ = this.update(cx, |this, cx| {
                    taskbar::progress(cx, Job::Update, Progress::new(done.into()));
                    let shown = match this.status {
                        Status::Downloading(shown) => (shown * 100.).round(),
                        _ => -1.,
                    };
                    this.status = Status::Downloading(done);
                    if (done * 100.).round() != shown {
                        cx.notify();
                    }
                });
            }
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                taskbar::clear(cx, Job::Update);
                let downloaded = matches!(this.status, Status::Downloading(_));
                if result.is_err() && downloaded {
                    this.failed_downloads += 1;
                    let wait = updates::recheck_after(this.failed_downloads);
                    this.retry_at = Some(cx.background_executor().now() + wait);
                } else if result.is_ok() {
                    this.forget_failures();
                }
                this.status = match result {
                    Ok(Some(update)) => return this.downloaded(Arc::new(update), cx),
                    Ok(None) => {
                        this.starting_until = None;
                        Status::Idle
                    }
                    Err(error) => {
                        log::error!("Update failed: {error:#}");
                        Status::Idle
                    }
                };
                cx.notify();
            });
        });
    }

    /// Offers `update`, or installs it when the app has only just started.
    fn downloaded(&mut self, update: Arc<Update>, cx: &mut Context<Self>) {
        let by_itself = self.installs_by_itself(&update, cx);
        self.starting_until = None;
        let version = update.version.clone();
        self.status = Status::Ready(update);
        cx.notify();
        if !by_itself {
            return;
        }
        let is_first = Arc::new(AtomicBool::new(false));
        let noted = Backend::global(cx).change_settings(cx, {
            let is_first = is_first.clone();
            move |values| {
                if UPDATE_TRIED.read(values).as_ref() != Some(&version) {
                    UPDATE_TRIED.write(values, Some(version));
                    is_first.store(true, Ordering::SeqCst);
                }
            }
        });
        cx.spawn(async move |this, cx| match noted.await {
            Ok(()) if is_first.load(Ordering::SeqCst) => {
                let _ = this.update(cx, |this, cx| this.put_in_place(true, cx));
            }
            Ok(()) => log::info!("Not installing the update by itself a second time"),
            Err(error) => log::warn!("Not installing the update by itself: {error:#}"),
        })
        .detach();
    }

    fn installs_by_itself(&self, update: &Update, cx: &mut App) -> bool {
        let Some(until) = self.starting_until else {
            return false;
        };
        let in_time = match tray::is_hidden(cx) {
            // Nobody would know what the password is for.
            true => !update.asks_for_password(),
            false => cx.background_executor().now() < until,
        };
        in_time && updates::is_newer(&self.check.current_version, &update.version) && !is_busy(cx)
    }

    fn forget_failures(&mut self) {
        self.failed_downloads = 0;
        self.retry_at = None;
    }

    fn load_channel(&mut self, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move { host.setting(&CHANNEL) });
        cx.spawn(async move |this, cx| {
            if let Ok(channel) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.channel = Some(channel);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Saves the channel and checks it for a release.
    fn set_channel(&mut self, channel: Channel, cx: &mut Context<Self>) {
        self.channel = Some(channel);
        self.starting_until = None;
        let restarts = self.status.restarts_on_channel_change();
        if restarts {
            // What was found or is downloading belongs to the old channel.
            self.work = Task::ready(());
            self.forget_failures();
            taskbar::clear(cx, Job::Update);
            self.status = Status::Idle;
            cx.notify();
        }
        let task =
            Backend::global(cx).change_settings(cx, move |values| CHANNEL.write(values, channel));
        cx.spawn(async move |this, cx| match task.await {
            Ok(()) if restarts => {
                let _ = this.update(cx, |this, cx| this.start_check(cx));
            }
            Ok(()) => {}
            Err(error) => cx.update(|cx| snackbar::show(cx, SnackbarKind::Error, describe(error))),
        })
        .detach();
    }

    /// Installs the downloaded release and quits; the installed app starts
    /// in this one's place.
    pub fn install(&mut self, cx: &mut Context<Self>) {
        self.put_in_place(false, cx);
    }

    /// Whoever pressed the button knows that the app quits. What installs
    /// `by_itself` waits for what was begun since, such as while the user was
    /// asked for a password.
    fn put_in_place(&mut self, by_itself: bool, cx: &mut Context<Self>) {
        let Status::Ready(update) = &self.status else {
            return;
        };
        let update = update.clone();
        self.status = Status::Installing;
        cx.notify();
        log::info!("Installing Quadrant {}", update.version);
        // The installed app claims the single instance socket as it starts.
        let serving = cx
            .try_global::<SingleInstance>()
            .map(|single| single.serving.clone());
        let released = Arc::new(AtomicBool::new(false));
        let launch = match tray::is_hidden(cx) {
            true => Launch::HandoffToTray,
            false => Launch::Handoff,
        };
        let (placed, is_placed) = oneshot::channel();
        let (go, may_go) = oneshot::channel();
        let job = Backend::global(cx).run(cx, {
            let update = update.clone();
            let released = released.clone();
            let args = self.relaunch_args.clone();
            move |_| async move {
                tokio::task::spawn_blocking(move || {
                    update.install(launch, &args, || {
                        let _ = placed.send(());
                        may_go.blocking_recv().context("Quadrant quits")?;
                        if let Some(serving) = serving {
                            serving.release();
                            released.store(true, Ordering::SeqCst);
                        }
                        Ok(())
                    })
                })
                .await?
            }
        });
        self.work = cx.spawn(async move |this, cx| {
            if is_placed.await.is_ok() {
                if by_itself {
                    until_idle(cx).await;
                }
                let _ = go.send(());
            }
            let Err(error) = job.await else {
                return cx.update(|cx| cx.quit());
            };
            log::error!("Installing the update failed: {error:#}");
            // The install let go of the socket before it failed to
            // start the new app; this one is still the app that runs.
            if released.load(Ordering::SeqCst) {
                cx.update(SingleInstance::reclaim);
            }
            let _ = this.update(cx, |this, cx| {
                this.status = Status::Ready(update);
                snackbar::show(cx, SnackbarKind::Error, describe(error));
                cx.notify();
            });
        });
    }

    /// Shows `status` without asking any server, for screenshots.
    #[cfg(feature = "screenshot")]
    pub fn preview(status: Status, cx: &mut App) {
        let updater = cx.new(|_| Self {
            channel: Some(Channel::Preview),
            ..Self::new(check_for(updates::Bundle::Nsis), status)
        });
        cx.set_global(GlobalUpdater(updater));
    }
}

/// Whether quitting now would break something off: a change, a download, a game,
/// a world with friends, or what a dialog asks.
fn is_busy(cx: &mut App) -> bool {
    #[cfg(feature = "launcher")]
    if crate::while_playing::has_games(cx) || crate::play_together::is_under_way(cx) {
        return true;
    }
    let windows = cx.windows();
    let mut windows = windows
        .iter()
        .filter_map(|window| window.downcast::<Root>());
    taskbar::is_busy(cx)
        || ops::any_runs(cx)
        || windows.any(|window| {
            window
                .update(cx, |_, window, cx| window.has_active_dialog(cx))
                .unwrap_or(false)
        })
}

async fn until_idle(cx: &mut AsyncApp) {
    while cx.update(is_busy) {
        cx.background_executor().timer(Duration::from_secs(1)).await;
    }
}

/// The user opened a link or signs in through the browser, which a restart
/// would lose, so an update waits for a press from here on.
pub fn user_is_busy(cx: &mut App) {
    if let Some(updater) = Updater::global(cx) {
        updater.update(cx, |updater, _| updater.starting_until = None);
    }
}

/// Checks against Quadrant's update server for this copy.
fn check_for(bundle: updates::Bundle) -> updates::Updater {
    updates::Updater {
        current_version: env!("CARGO_PKG_VERSION").to_string(),
        bundle,
        server: updates::API_BASE.to_string(),
        allow_http: false,
        user_agent: USER_AGENT.to_string(),
        pubkey: updates::PUBKEY.to_string(),
    }
}

/// The title bar's update button: the download's progress, then "Install an
/// update" once it is ready.
pub fn title_bar_button(cx: &App) -> Option<AnyElement> {
    let updater = Updater::global(cx)?;
    let button = match updater.read(cx).status() {
        Status::Idle => return None,
        Status::Downloading(done) => widgets::pill_button(
            "app-update",
            Tone::Control,
            format!("{:.0}%", done * 100.),
            None,
            cx,
        ),
        Status::Installing => ready_button(cx).loading(true),
        Status::Ready(_) => ready_button(cx)
            .on_click(move |_, _, cx| updater.update(cx, |updater, cx| updater.install(cx))),
    };
    Some(button.into_any_element())
}

fn ready_button(cx: &App) -> Button {
    let label = t("appUpdate");
    widgets::pill_button(
        "app-update",
        Tone::Positive,
        label.clone(),
        Some(MdIcon::InstallDesktop),
        cx,
    )
    // The label is a child element, so screen readers need the name.
    .accessibility_label(label)
}

/// The settings page's update channel picker, shown only while the updater
/// runs, when the app can update itself.
pub fn channel_field(window: &mut Window, cx: &mut App) -> Option<Div> {
    let updater = Updater::global(cx)?;
    let picked = updater.downgrade();
    updater.update(cx, |updater, cx| {
        let channel = updater.channel?;
        let picker = updater.channel_picker.get_or_insert_with(|| {
            Picker::new(
                Channel::ALL
                    .map(|channel| Choice::translated(channel.as_str(), channel))
                    .to_vec(),
                &channel,
                move |channel, cx| {
                    let _ = picked.update(cx, |updater, cx| updater.set_channel(channel, cx));
                },
                window,
                cx,
            )
        });
        Some(picker.small_field())
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use gpui::InteractiveElement as _;

    use super::*;

    fn update() -> Arc<Update> {
        Arc::new(Update::preview("26.12.0"))
    }

    #[test]
    fn the_timer_only_checks_for_an_idle_updater() {
        assert!(Status::Idle.rechecks());
        assert!(!Status::Downloading(0.5).rechecks());
        assert!(!Status::Ready(update()).rechecks());
        assert!(!Status::Installing.rechecks());
    }

    #[test]
    fn a_new_channel_drops_a_download_or_a_ready_release_but_not_an_install() {
        assert!(Status::Idle.restarts_on_channel_change());
        assert!(Status::Downloading(0.4).restarts_on_channel_change());
        assert!(Status::Ready(update()).restarts_on_channel_change());
        assert!(!Status::Installing.restarts_on_channel_change());
    }

    /// Serves a newer release whose installer breaks off half way, and counts
    /// how often it is downloaded.
    fn broken_release() -> (String, Arc<AtomicUsize>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let downloads = Arc::new(AtomicUsize::new(0));
        let (counted, url) = (downloads.clone(), format!("{server}/installer"));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0; 4096];
                let read = stream.read(&mut request).unwrap_or(0);
                let answer = if request[..read].starts_with(b"GET /installer ") {
                    counted.fetch_add(1, Ordering::SeqCst);
                    "HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nhalf".into()
                } else {
                    let body = format!(r#"{{"version":"99.1.0","url":"{url}","signature":"x"}}"#);
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        (server, downloads)
    }

    struct Blank;

    impl gpui::Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            gpui::div()
        }
    }

    struct ChannelPage;

    impl gpui::Render for ChannelPage {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> impl gpui::IntoElement {
            let field = channel_field(window, cx).expect("the updater runs");
            field.debug_selector(|| "channel".into())
        }
    }

    #[gpui::test]
    fn a_picked_channel_is_saved(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |_, cx| {
            let updater = cx.new(|_| Updater {
                channel: Some(Channel::Stable),
                // Or the new channel would be asked for a release.
                ..Updater::new(check_for(updates::Bundle::Nsis), Status::Installing)
            });
            cx.set_global(GlobalUpdater(updater));
            ChannelPage
        });
        let picker = cx.debug_bounds("channel").unwrap().center();
        cx.simulate_click(picker, gpui::Modifiers::none());
        cx.simulate_keystrokes("down enter");
        let config = dir.path().join("data/config.json");
        crate::test_app::wait_for(&mut cx, "the channel", |_| {
            let config = std::fs::read_to_string(&config).unwrap();
            config.contains(r#""channel": "preview""#)
        });
    }

    fn starting(cx: &mut Context<Updater>) -> Updater {
        Updater {
            starting_until: Some(cx.background_executor().now() + STARTING),
            ..Updater::new(check_for(updates::Bundle::AppImage), Status::Idle)
        }
    }

    #[gpui::test]
    fn an_update_found_at_the_start_is_installed_once(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |_, _| Blank);
        let installs = Arc::new(AtomicUsize::new(0));
        for (version, expected) in [
            ("99.1.0-stable", 1),
            ("99.1.0-stable", 1),
            ("99.1.1-stable", 2),
        ] {
            let updater = cx.update(|_, cx| cx.new(starting));
            cx.update(|_, cx| {
                let installs = installs.clone();
                cx.observe(&updater, move |updater, cx| {
                    if matches!(updater.read(cx).status, Status::Installing) {
                        installs.fetch_add(1, Ordering::SeqCst);
                    }
                })
                .detach();
                updater.update(cx, |updater, cx| {
                    updater.downloaded(Arc::new(Update::preview(version)), cx)
                });
            });
            crate::test_app::wait_for(&mut cx, "the end", |cx| {
                crate::test_app::has_answers(cx)
                    && updater.read_with(cx, |updater, _| {
                        matches!(updater.status, Status::Ready(_)) && updater.work.is_ready()
                    })
            });
            assert_eq!(installs.load(Ordering::SeqCst), expected, "{version}");
        }
    }

    #[gpui::test]
    fn an_update_waits_for_a_press_when_it_would_interrupt(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |_, _| Blank);
        let updater = cx.update(|_, cx| cx.new(starting));
        // Outside the window, which is asked whether it has a dialog.
        let installs_on = |updater: &Entity<Updater>, version, cx: &mut gpui::VisualTestContext| {
            cx.cx.update(|cx| {
                updater.update(cx, |updater, cx| {
                    updater.installs_by_itself(&Update::preview(version), cx)
                })
            })
        };
        let installs = |version, cx: &mut _| installs_on(&updater, version, cx);
        assert!(installs("99.1.0-stable", &mut cx));
        assert!(!installs("26.1.0-stable", &mut cx), "an older one");

        cx.update(|window, cx| {
            crate::dialog::Ask::show("A question", |_, _| gpui::div(), window, cx)
        });
        cx.run_until_parked();
        assert!(!installs("99.1.0-stable", &mut cx), "a dialog is open");
        let restart = cx
            .cx
            .update(|cx| cx.spawn(async move |cx| until_idle(cx).await));
        cx.run_until_parked();
        assert!(!restart.is_ready());
        cx.update(|window, cx| window.close_dialog(cx));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert!(restart.is_ready());
        assert!(installs("99.1.0-stable", &mut cx));

        cx.update(|_, cx| {
            cx.set_global(GlobalUpdater(updater.clone()));
            user_is_busy(cx);
        });
        assert!(!installs("99.1.0-stable", &mut cx), "a link came");
        let updater = cx.update(|_, cx| cx.new(starting));
        cx.executor().advance_clock(STARTING);
        assert!(
            !installs_on(&updater, "99.1.0-stable", &mut cx),
            "the app is in use"
        );
    }

    #[gpui::test]
    fn a_failed_download_waits_longer_than_the_next_check(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |_, _| Blank);
        let (server, downloads) = broken_release();
        let check = updates::Updater {
            server,
            allow_http: true,
            ..check_for(updates::Bundle::Nsis)
        };
        let updater = cx.update(|_, cx| {
            cx.new(|cx| {
                let mut updater = Updater::new(check, Status::Idle);
                updater.check(cx);
                updater.recheck_on_a_timer(cx);
                updater
            })
        });
        let failures = |cx: &mut gpui::VisualTestContext, count| {
            crate::test_app::wait_for(cx, "the failed download", |cx| {
                updater.read_with(cx, |updater, _| {
                    updater.failed_downloads == count && matches!(updater.status, Status::Idle)
                })
            });
        };
        failures(&mut cx, 1);
        assert_eq!(downloads.load(Ordering::SeqCst), 1);

        cx.executor().advance_clock(updates::RECHECK_EVERY);
        cx.run_until_parked();
        assert!(
            updater.read_with(&cx, |updater, _| updater.work.is_ready()),
            "the next check downloads the installer again"
        );

        cx.executor().advance_clock(updates::RECHECK_EVERY);
        failures(&mut cx, 2);
        assert_eq!(downloads.load(Ordering::SeqCst), 2);
    }
}
