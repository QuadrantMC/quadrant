//! `--perf <scenario|all>` (feature `perf`): drives the visible, maximized
//! window through fixed scenarios and records how long each frame took and
//! whether it made its refresh. Input is dispatched through gpui, never the
//! OS, and the host runs without credentials, as in screenshot mode.
//!
//! To judge a change, compare a run with one of the same command at its parent
//! commit, on the same sandbox:
//!
//! - The scenarios, durations and the dropped-frame rule stay as they are, since
//!   changing them invalidates every earlier number.
//! - What counts is `draw` and `over`, the frames whose draw exceeded the budget
//!   of `1000 / max(120, Hz)` ms. Off screen, Windows sometimes stalls
//!   `Present`, so `frame`, `dropped` and `missed` count only in a visible run.
//!   On Linux it has a session of 60 Hz, which `dropped` and `missed` go by,
//!   while the budget is that of `--perf-rate`.
//! - Numbers from Linux and from Windows aren't comparable with each other: the
//!   sandboxes' names differ, and so does what the times start and end with.
//! - Build and run nothing else meanwhile. The summary's `load` is the cores
//!   other processes used. A run that warns about load, real input or lost focus
//!   was disturbed: run it again, or compare it only with runs under similar
//!   load.
//! - A visible run is maximized and focused, for a final confirmation only.
//! - A frame counts as drawn when `QuadrantApp` renders, so a `cached()` root
//!   view would hide frames.

mod frames;
#[cfg(feature = "perf-profile")]
mod profile;
mod stats;

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, bail};
use gpui::{App, Pixels, SharedString, Size, Window, WindowBounds, point, px, size};
use gpui_component::WindowExt as _;
use serde_json::json;

use super::stage::{self, BETA_PACK, Stage, move_pointer, navigate};
use crate::{
    app,
    local_packs::LocalPacks,
    pages::Page,
    remote_images,
    route::Route,
    snackbar::{self, SnackbarKind},
};

pub use frames::{frame_drawn, paint_marker};
use stats::RunStats;

/// How long each driven scenario runs, and each page sits in `idle`.
const DURATION: Duration = Duration::from_secs(5);
/// Time for a page's first host calls to answer before it is measured.
const SETTLE: Duration = Duration::from_millis(1500);
/// How often the snackbar scenario shows another one.
const SNACKBAR_EVERY: Duration = Duration::from_millis(300);
/// Scroll speed in px/s, a brisk wheel flick: 20 px a frame at 144 Hz. Motion
/// follows the clock, not the frame count, so a slow build and a fast one
/// pass the same content at the same moments.
const SCROLL_SPEED: f32 = 2880.;
/// Pointer speed in px/s for `hover`.
const HOVER_SPEED: f32 = 3456.;
/// The middle of the page rail's buttons.
const RAIL_X: Pixels = px(30.);
/// A search with a full page of results that have icons.
const SEARCH_QUERY: &str = "sodium";
/// Cores' worth of CPU other processes may use during a run before it is
/// flagged as disturbed. Frame times creep up with load from about here on
/// this 16-core machine.
const OTHER_LOAD_LIMIT: f64 = 2.;
/// The frame budget never asks for less than this rate.
const MIN_RATE: f64 = 120.;

/// A fixed workload, measured `Plan::runs` times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// Every page left alone; ideally no frames at all.
    Idle,
    ScrollModpacks,
    ScrollCurrentModpack,
    ScrollInstalledContent,
    /// A live Modrinth search, scrolled while its icons load and decode.
    Search,
    ScrollSettings,
    /// One page per frame, every page already built.
    SwitchPages,
    /// Every page built afresh once a second, one per frame.
    SwitchPagesCold,
    /// A new snackbar every [`SNACKBAR_EVERY`].
    Snackbar,
    /// The create dialog and the delete confirmation, opened and closed.
    Dialogs,
    /// The pointer swept across the Apply page's buttons.
    Hover,
    /// The window resized every frame.
    Resize,
}

impl Scenario {
    pub const ALL: [Scenario; 12] = [
        Scenario::Idle,
        Scenario::ScrollModpacks,
        Scenario::ScrollCurrentModpack,
        Scenario::ScrollInstalledContent,
        Scenario::Search,
        Scenario::ScrollSettings,
        Scenario::SwitchPages,
        Scenario::SwitchPagesCold,
        Scenario::Snackbar,
        Scenario::Dialogs,
        Scenario::Hover,
        Scenario::Resize,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Scenario::Idle => "idle",
            Scenario::ScrollModpacks => "scroll-modpacks",
            Scenario::ScrollCurrentModpack => "scroll-current-modpack",
            Scenario::ScrollInstalledContent => "scroll-installed-content",
            Scenario::Search => "search",
            Scenario::ScrollSettings => "scroll-settings",
            Scenario::SwitchPages => "switch-pages",
            Scenario::SwitchPagesCold => "switch-pages-cold",
            Scenario::Snackbar => "snackbar",
            Scenario::Dialogs => "dialogs",
            Scenario::Hover => "hover",
            Scenario::Resize => "resize",
        }
    }

    /// The page the scenario runs on.
    fn route(self) -> Route {
        match self {
            Scenario::ScrollCurrentModpack => Route::CurrentModpack,
            Scenario::ScrollInstalledContent => Route::InstalledContent,
            Scenario::Search => Route::Search,
            Scenario::ScrollSettings => Route::Settings,
            Scenario::Idle
            | Scenario::ScrollModpacks
            | Scenario::SwitchPages
            | Scenario::SwitchPagesCold
            | Scenario::Snackbar
            | Scenario::Dialogs
            | Scenario::Hover
            | Scenario::Resize => Route::Modpacks,
        }
    }
}

/// Where perf mode puts its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// The primary display's work-area size, past the right edge of the
    /// virtual desktop, shown without activation: it never takes focus or
    /// appears on screen, and real input can't reach it. On Linux maximized in
    /// the session of `scripts/perf.sh`.
    Offscreen,
    /// Maximized on the primary display and focused, for a final check. Real
    /// input reaches it on Linux.
    Visible,
}

/// What `--perf` and the `--perf-` arguments beside it asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub scenarios: Vec<Scenario>,
    pub out: PathBuf,
    pub runs: usize,
    pub placement: Placement,
    /// The refresh rate to keep up with, in Hz, or that of the display the
    /// window is on. The one of a hidden Linux session is always 60.
    pub rate: Option<f64>,
}

impl Plan {
    pub fn parse(
        scenario: &str,
        out: Option<PathBuf>,
        runs: Option<&str>,
        placement: Option<&str>,
        rate: Option<&str>,
    ) -> Result<Self> {
        let scenarios = match scenario {
            "all" => Scenario::ALL.to_vec(),
            name => vec![
                Scenario::ALL
                    .into_iter()
                    .find(|scenario| scenario.name() == name)
                    .ok_or_else(|| {
                        let names: Vec<_> = Scenario::ALL.map(Scenario::name).to_vec();
                        anyhow!(
                            "unknown perf scenario {name}; pick all or one of {}",
                            names.join(", ")
                        )
                    })?,
            ],
        };
        let runs = match runs {
            Some(runs) => runs
                .parse::<usize>()
                .ok()
                .filter(|runs| *runs > 0)
                .ok_or_else(|| anyhow!("--perf-runs needs a positive number, not {runs}"))?,
            None => 5,
        };
        let placement = match placement {
            None | Some("offscreen") => Placement::Offscreen,
            Some("visible") => Placement::Visible,
            Some(other) => bail!("--perf-placement is offscreen or visible, not {other}"),
        };
        let rate = rate
            .map(|rate| {
                rate.parse::<f64>()
                    .ok()
                    .filter(|rate| rate.is_finite() && *rate > 0.)
                    .ok_or_else(|| anyhow!("--perf-rate needs a rate in Hz, not {rate}"))
            })
            .transpose()?;
        Ok(Self {
            scenarios,
            out: out.context("--perf needs --perf-out <dir> for its results")?,
            runs,
            placement,
            rate,
        })
    }
}

/// The display and window a run measures, read once at the start.
struct Setup {
    hz: f64,
    period: Duration,
    budget_ms: f64,
    placement: Placement,
}

/// Opens the window and measures `plan` in it.
pub fn run(plan: Plan, cx: &mut App) {
    let mut options = app::window_options(cx);
    // Times the real swap chain at the display's own resolution: maximized
    // when visible; off screen, `place_offscreen` puts the window there once
    // it exists and shows it without activating it.
    match plan.placement {
        Placement::Visible => {
            options.window_bounds = options
                .window_bounds
                .map(|bounds| WindowBounds::Maximized(bounds.get_bounds()));
        }
        // A Wayland window can't be shown later.
        Placement::Offscreen if !cfg!(windows) => {}
        Placement::Offscreen => {
            options.show = false;
            options.focus = false;
        }
    }
    // gpui caps an unfocused window's animations at 30 fps; the window the
    // user works in has focus, and a measured one can't count on it.
    options.inactive_frame_interval = None;
    Stage::open("perf run", options, cx, async move |stage| {
        run_plan(stage, &plan).await
    });
}

async fn run_plan(stage: &Stage, plan: &Plan) -> Result<()> {
    std::fs::create_dir_all(&plan.out)?;
    frames::run_at_full_speed();
    stage.update(|window, _| {
        if plan.placement == Placement::Visible {
            window.activate_window();
        }
        frames::install(window)
    })??;
    if plan.placement == Placement::Offscreen {
        frames::place_offscreen(stage)?;
    }
    stage.timer(SETTLE * 2).await;
    let (scale, viewport) =
        stage.update(|window, _| (window.scale_factor(), window.viewport_size()))?;
    let hz = stage.update(|window, cx| frames::refresh_rate(window, cx))??;
    let display = Setup {
        hz,
        period: Duration::from_secs_f64(1. / hz),
        budget_ms: 1000. / plan.rate.unwrap_or(hz).max(MIN_RATE),
        placement: plan.placement,
    };
    let header = format!(
        "refresh {:.2} Hz, budget {:.2} ms, scale {scale}, viewport {}x{} px ({}x{} device), {:?} window",
        display.hz,
        display.budget_ms,
        f32::from(viewport.width),
        f32::from(viewport.height),
        (f32::from(viewport.width) * scale).round(),
        (f32::from(viewport.height) * scale).round(),
        plan.placement,
    );
    println!("{header}");
    let mut summary = format!("{header}\n");
    let mut search_icons = Vec::new();
    for &scenario in &plan.scenarios {
        let mut runs = Vec::new();
        let mut raw = Vec::new();
        let mut loads = Vec::new();
        for index in 0..plan.runs {
            let measured = measure(scenario, stage, &display, viewport, &mut search_icons).await?;
            let stats = stats::summarize(
                &measured.recording.ticks,
                display.period,
                Duration::from_secs_f64(display.budget_ms / 1000.),
            );
            eprintln!(
                "  {} run {}: {}{}",
                scenario.name(),
                index + 1,
                stats.line(display.budget_ms),
                measured.warnings(display.placement)
            );
            raw.push(measured.to_json(&stats));
            loads.push(measured.recording.other_load);
            runs.push(stats);
        }
        let median = stats::median_of(&runs);
        let load = stats::median(loads.into_iter());
        let line = format!(
            "{:<26}{}  load {load:.1}",
            scenario.name(),
            median.line(display.budget_ms)
        );
        println!("{line}");
        writeln!(summary, "{line}")?;
        let report = json!({
            "scenario": scenario.name(),
            "refresh_hz": display.hz,
            "budget_ms": display.budget_ms,
            "placement": format!("{:?}", display.placement),
            "scale_factor": scale,
            "viewport": [f32::from(viewport.width), f32::from(viewport.height)],
            "median": median.to_json(),
            "median_other_load_cores": load,
            "runs": raw,
        });
        write_json(&plan.out.join(format!("{}.json", scenario.name())), &report)?;
    }
    std::fs::write(plan.out.join("summary.txt"), summary)?;
    Ok(())
}

fn write_json(path: &Path, value: &serde_json::Value) -> Result<()> {
    std::fs::write(path, serde_json::to_string_pretty(value)?)
        .with_context(|| format!("writing {}", path.display()))
}

/// One run's recording and what else the harness noticed during it.
struct Measured {
    recording: frames::Recording,
    /// Frames the window spent unfocused. Perf mode turns off gpui's 30 fps
    /// cap for unfocused windows, so this only notes interference.
    inactive_frames: u32,
    /// `idle` only: frames drawn on each page.
    idle_frames: Vec<(Route, usize)>,
    /// Where the time went, with feature `perf-profile`.
    profile: serde_json::Value,
}

impl Measured {
    fn warnings(&self, placement: Placement) -> String {
        let mut warnings = String::new();
        if self.recording.input_messages > 0 {
            let _ = write!(
                warnings,
                "  [{} real input messages: something touched the window]",
                self.recording.input_messages
            );
        }
        if self.recording.other_load > OTHER_LOAD_LIMIT {
            let _ = write!(
                warnings,
                "  [other processes used {:.1} cores: the machine was busy]",
                self.recording.other_load
            );
        }
        // An off-screen window is never focused.
        if self.inactive_frames > 0 && placement == Placement::Visible {
            let _ = write!(
                warnings,
                "  [{} frames unfocused: something took focus]",
                self.inactive_frames
            );
        }
        warnings
    }

    fn to_json(&self, stats: &RunStats) -> serde_json::Value {
        let ticks = &self.recording.ticks;
        let origin = ticks.first().map(|tick| tick.start);
        let frames: Vec<_> = ticks
            .iter()
            .map(|tick| {
                let since = |at: Instant| origin.map_or(0., |origin| stats::ms(at - origin));
                json!([
                    since(tick.start),
                    tick.painted.map(|painted| stats::ms(painted - tick.start)),
                    stats::ms(tick.end - tick.start),
                    tick.drew
                ])
            })
            .collect();
        let idle: serde_json::Map<_, _> = self
            .idle_frames
            .iter()
            .map(|(route, count)| (format!("{route:?}"), json!(count)))
            .collect();
        json!({
            "stats": stats.to_json(),
            "off_tick_draws": self.recording.off_tick_draws,
            "input_messages": self.recording.input_messages,
            "other_load_cores": self.recording.other_load,
            "inactive_frames": self.inactive_frames,
            "idle_frames_per_page": idle,
            "profile": self.profile,
            "ticks": { "columns": ["start_ms", "draw_ms", "frame_ms", "drew"], "rows": frames },
        })
    }
}

async fn measure(
    scenario: Scenario,
    stage: &Stage,
    display: &Setup,
    viewport: Size<Pixels>,
    search_icons: &mut Vec<SharedString>,
) -> Result<Measured> {
    if scenario == Scenario::Idle {
        return measure_idle(stage).await;
    }
    prepare(scenario, stage, viewport, display.placement, search_icons).await?;
    let profiling = start_profile(stage)?;
    frames::start();
    let inactive_frames = drive(scenario, stage, viewport, display).await?;
    let recording = frames::stop();
    let profile = finish_profile(profiling);
    match scenario {
        Scenario::Dialogs => stage.update(|window, cx| window.close_all_dialogs(cx))?,
        Scenario::Resize => {
            match display.placement {
                Placement::Visible => frames::maximize(stage)?,
                Placement::Offscreen => frames::place_offscreen(stage)?,
            }
            stage.timer(SETTLE).await;
        }
        Scenario::Snackbar => stage.timer(snackbar::TIMEOUT).await,
        Scenario::Search => {
            *search_icons = stage.search(|page, _, cx| {
                let results = page.answer(cx).unwrap_or_default();
                results
                    .iter()
                    .map(|item| item.project.mod_icon_url.clone().into())
                    .collect()
            })?;
        }
        _ => {}
    }
    Ok(Measured {
        recording,
        inactive_frames,
        idle_frames: Vec::new(),
        profile,
    })
}

#[cfg(feature = "perf-profile")]
fn start_profile(stage: &Stage) -> Result<profile::Profile> {
    stage.update(|_, cx| profile::start(cx))
}

#[cfg(feature = "perf-profile")]
fn finish_profile(profile: profile::Profile) -> serde_json::Value {
    profile.finish()
}

/// Stands in for the profile without feature `perf-profile`.
#[cfg(not(feature = "perf-profile"))]
struct NoProfile;

#[cfg(not(feature = "perf-profile"))]
fn start_profile(_: &Stage) -> Result<NoProfile> {
    Ok(NoProfile)
}

#[cfg(not(feature = "perf-profile"))]
fn finish_profile(_: NoProfile) -> serde_json::Value {
    serde_json::Value::Null
}

/// Every page in turn, untouched: anything drawn is a timer or a poll.
async fn measure_idle(stage: &Stage) -> Result<Measured> {
    let mut recording = frames::Recording::default();
    let mut idle_frames = Vec::new();
    let mut profiles = serde_json::Map::new();
    for route in Route::ALL.iter().copied() {
        stage.show(route)?;
        stage.timer(SETTLE).await;
        let profiling = start_profile(stage)?;
        frames::start();
        stage.timer(DURATION).await;
        let page = frames::stop();
        profiles.insert(format!("{route:?}"), finish_profile(profiling));
        idle_frames.push((route, page.ticks.iter().filter(|tick| tick.drew).count()));
        recording.ticks.extend(page.ticks);
        recording.off_tick_draws += page.off_tick_draws;
        recording.input_messages += page.input_messages;
        recording.other_load = recording.other_load.max(page.other_load);
    }
    Ok(Measured {
        recording,
        inactive_frames: 0,
        idle_frames,
        profile: profiles.into(),
    })
}

async fn prepare(
    scenario: Scenario,
    stage: &Stage,
    viewport: Size<Pixels>,
    placement: Placement,
    search_icons: &[SharedString],
) -> Result<()> {
    stage.show(scenario.route())?;
    stage.update(|window, cx| {
        if placement == Placement::Visible {
            window.activate_window();
        }
        move_pointer(pointer(scenario, viewport), window, cx);
    })?;
    match scenario {
        Scenario::SwitchPages => {
            for route in Route::ALL.iter().copied() {
                stage.show(route)?;
            }
            stage.show(Route::Modpacks)?;
        }
        // Only on Windows is a window off screen that isn't maximized.
        Scenario::Resize if placement == Placement::Visible || !cfg!(windows) => {
            frames::restore(stage)?;
        }
        Scenario::Search => return prepare_search(stage, search_icons).await,
        _ => {}
    }
    stage.timer(SETTLE).await;
    Ok(())
}

/// Waits for the page to boot, drops the icons the last run loaded so they
/// download and decode again, and searches. Measuring starts as the results
/// arrive, while their icons are still loading.
async fn prepare_search(stage: &Stage, icons: &[SharedString]) -> Result<()> {
    stage.settle_search().await?;
    stage.search(|page, window, cx| {
        page.set_query(SEARCH_QUERY, window, cx);
        remote_images::cache(cx).update(cx, |images, cx| images.forget(icons, window, cx));
    })?;
    stage.settle_search().await
}

/// Where the pointer sits while a scenario runs: over the content it scrolls.
fn pointer(scenario: Scenario, viewport: Size<Pixels>) -> gpui::Point<Pixels> {
    let (x, y) = match scenario {
        Scenario::Search => (0.65, 0.55),
        Scenario::Hover => (0., 0.),
        _ => (0.5, 0.5),
    };
    point(viewport.width * x, viewport.height * y)
}

/// Steps `scenario` once per frame for `DURATION` and returns how many frames
/// the window was unfocused. Each step runs as a next-frame callback, inside
/// the frame it changes. A step invalidates only what its change would: a
/// scroll step notifies the page, as a moving scroll does, so the page redraws
/// every refresh even where its content can't move; a snackbar, a dialog or
/// the pointer redraw what they touch, so a page that skips work it doesn't
/// need to redo shows up as a cheaper frame.
async fn drive(
    scenario: Scenario,
    stage: &Stage,
    viewport: Size<Pixels>,
    display: &Setup,
) -> Result<u32> {
    let (done, finished) = tokio::sync::oneshot::channel();
    let driver = Driver {
        scenario,
        viewport,
        started: Instant::now(),
        frame: 0,
        slot: None,
        slot_frame: 0,
        scrolled: 0.,
        inactive_frames: 0,
        done,
    };
    stage.update(|window, _| driver.schedule(window))?;
    within(finished, stage.timer(DURATION * 3))
        .await
        .ok_or_else(|| {
            anyhow!(
                "{} stopped getting frames (refresh {:.0} Hz)",
                scenario.name(),
                display.hz
            )
        })
}

/// The receiver's value, or `None` if `timer` fires first.
async fn within(
    finished: tokio::sync::oneshot::Receiver<u32>,
    timer: gpui::Task<()>,
) -> Option<u32> {
    tokio::select! {
        biased;
        value = finished => value.ok(),
        () = timer => None,
    }
}

struct Driver {
    scenario: Scenario,
    viewport: Size<Pixels>,
    started: Instant,
    frame: u32,
    /// The current period of a scenario that acts every so often.
    slot: Option<u32>,
    /// Frames since `slot` began.
    slot_frame: u32,
    /// How far the scroll steps have moved the content so far.
    scrolled: f32,
    inactive_frames: u32,
    done: tokio::sync::oneshot::Sender<u32>,
}

impl Driver {
    fn schedule(mut self, window: &Window) {
        window.on_next_frame(move |window, cx| {
            let elapsed = self.started.elapsed();
            if elapsed >= DURATION {
                let _ = self.done.send(self.inactive_frames);
                return;
            }
            if !window.is_window_active() {
                self.inactive_frames += 1;
            }
            self.step(elapsed, window, cx);
            self.frame += 1;
            self.schedule(window);
        });
    }

    /// Whether a new `period` began this frame.
    fn enter_slot(&mut self, elapsed: Duration, period: Duration) -> bool {
        let slot = (elapsed.as_micros() / period.as_micros()) as u32;
        if self.slot == Some(slot) {
            self.slot_frame += 1;
            return false;
        }
        self.slot = Some(slot);
        self.slot_frame = 0;
        true
    }

    fn step(&mut self, elapsed: Duration, window: &mut Window, cx: &mut App) {
        let viewport = self.viewport;
        match self.scenario {
            Scenario::Idle => {}
            Scenario::ScrollModpacks
            | Scenario::ScrollCurrentModpack
            | Scenario::ScrollInstalledContent
            | Scenario::ScrollSettings
            | Scenario::Search => {
                // Down for the first half, back up for the second.
                let t = elapsed.as_secs_f32();
                let target = SCROLL_SPEED * t.min(DURATION.as_secs_f32() - t);
                let dy = self.scrolled - target;
                self.scrolled = target;
                stage::scroll(pointer(self.scenario, viewport), dy, window, cx);
                if let Some(page) = stage::page(self.scenario.route(), window, cx) {
                    cx.notify(page.view().entity_id());
                }
            }
            Scenario::SwitchPages => {
                let routes = Route::ALL;
                navigate(routes[(self.frame as usize + 1) % routes.len()], window, cx);
            }
            Scenario::SwitchPagesCold => {
                if self.enter_slot(elapsed, Duration::from_secs(1))
                    && let Some(app) = stage::app(window, cx)
                {
                    app.update(cx, |app, _| app.forget_pages());
                }
                if let Some(&route) = Route::ALL.get(self.slot_frame as usize) {
                    navigate(route, window, cx);
                }
            }
            Scenario::Snackbar => {
                if self.enter_slot(elapsed, SNACKBAR_EVERY) {
                    let (kind, message) = if self.slot.unwrap_or(0).is_multiple_of(2) {
                        (SnackbarKind::Success, "Modpack applied")
                    } else {
                        (SnackbarKind::Error, "Failed to delete: the file is in use")
                    };
                    snackbar::show(cx, kind, message);
                }
            }
            Scenario::Dialogs => {
                if self.enter_slot(elapsed, Duration::from_millis(250))
                    && let Some(Page::Modpacks(modpacks)) = stage::page(Route::Modpacks, window, cx)
                {
                    match self.slot.unwrap_or(0) % 4 {
                        0 => modpacks.update(cx, |page, cx| page.open_create_dialog(window, cx)),
                        2 => modpacks.update(cx, |page, cx| {
                            let packs = LocalPacks::global(cx).read(cx);
                            if let Some(modpack) = packs.named(BETA_PACK).cloned() {
                                page.open_update_dialog(modpack, window, cx);
                            }
                        }),
                        _ => window.close_all_dialogs(cx),
                    }
                }
            }
            Scenario::Hover => move_pointer(sweep(elapsed, viewport), window, cx),
            Scenario::Resize => frames::resize(resized(elapsed), window, cx),
        }
    }
}

/// The pointer's path: down the rail's buttons, then across the window at
/// one of six heights through the toolbar and the first cards' buttons,
/// in turn. Only crossing something hoverable redraws.
fn sweep(elapsed: Duration, viewport: Size<Pixels>) -> gpui::Point<Pixels> {
    let down = f32::from(viewport.height);
    let across = f32::from(viewport.width);
    let travelled = HOVER_SPEED * elapsed.as_secs_f32();
    let pass = (travelled / (down + across)).floor();
    let along = travelled - pass * (down + across);
    if along < down {
        return point(RAIL_X, px(along));
    }
    point(px(along - down), px(90. + 72. * (pass % 6.)))
}

/// A triangle wave between the restored size and about twice it, two
/// seconds per cycle.
fn resized(elapsed: Duration) -> Size<Pixels> {
    let phase = (elapsed.as_secs_f32() / 2.).fract();
    let wave = 1. - (2. * phase - 1.).abs();
    size(px(1150. + 900. * wave), px(720. + 500. * wave))
}
