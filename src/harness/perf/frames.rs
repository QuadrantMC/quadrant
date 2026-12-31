//! Records every frame request the platform makes of the window. On Windows,
//! gpui's vsync thread invalidates the window each refresh and the frame is
//! drawn and presented inside the resulting `WM_PAINT`, so subclassing the
//! window procedure times the whole frame: next-frame callbacks, render,
//! layout, prepaint, paint and the swap chain's `Present`.
//!
//! The same hook keeps real mouse and keyboard input away from the window,
//! which stays visible while the harness drives it, and counts what it kept.
//!
//! Elsewhere there is no such hook. A next-frame callback that is always there
//! starts each tick, and the frame's end is what gpui does once the update that
//! drew and presented it is over. Presenting hands the frame to the graphics
//! driver there, so what the card does with it isn't in the time.

use std::{cell::RefCell, mem, time::Instant};

use anyhow::Result;
use gpui::{AnyElement, App, IntoElement as _, Pixels, Size, Window, canvas, deferred};

use super::{super::stage::Stage, stats::Tick};

#[derive(Default)]
struct Recorder {
    recording: bool,
    ticks: Vec<Tick>,
    /// Set by `frame_drawn` during the current tick.
    drew: bool,
    /// Set by the paint marker during the current tick.
    painted: Option<Instant>,
    /// Frames drawn outside a tick, such as on opening a window.
    off_tick_draws: u32,
    /// Real mouse and keyboard messages, which the harness never sends.
    input_messages: u32,
    /// Where the last real mouse move put the pointer. Windows repeats a move
    /// at the same spot when the window changes under a still pointer.
    #[cfg_attr(not(windows), expect(dead_code))]
    last_pointer: Option<isize>,
    /// The machine's and this process's CPU time when recording started.
    started: Option<CpuTimes>,
}

/// CPU time used so far, by every process together and by this one.
#[derive(Clone, Copy)]
struct CpuTimes {
    at: Instant,
    busy: f64,
    own: f64,
}

impl CpuTimes {
    fn now() -> Option<Self> {
        let (busy, own) = platform::cpu_seconds()?;
        Some(Self {
            at: Instant::now(),
            busy,
            own,
        })
    }

    /// Cores' worth of CPU other processes used since `self`.
    fn others_since(self) -> f64 {
        let Some(now) = Self::now() else {
            return 0.;
        };
        let wall = (now.at - self.at).as_secs_f64();
        if wall <= 0. {
            return 0.;
        }
        ((now.busy - self.busy) - (now.own - self.own)).max(0.) / wall
    }
}

thread_local! {
    static RECORDER: RefCell<Recorder> = RefCell::default();
}

/// What a recording saw besides its ticks.
#[derive(Default)]
pub struct Recording {
    pub ticks: Vec<Tick>,
    pub off_tick_draws: u32,
    pub input_messages: u32,
    /// Cores' worth of CPU other processes used meanwhile. A build or a busy
    /// app slows the frames down; a quiet machine stays well under one.
    pub other_load: f64,
}

/// Marks the current tick as drawn. `QuadrantApp::render` calls it; with no
/// cached views, every drawn frame renders the app.
pub fn frame_drawn() {
    RECORDER.with_borrow_mut(|recorder| recorder.drew = true);
}

/// The paint marker: an element gpui paints after everything else in the
/// window, so the time it runs ends the app's share of the frame. What follows
/// is gpui rendering the scene and presenting it.
pub fn paint_marker() -> AnyElement {
    deferred(canvas(
        |_, _, _| (),
        |_, _, _, cx| {
            RECORDER.with_borrow_mut(|recorder| recorder.painted = Some(Instant::now()));
            platform::painted(cx);
        },
    ))
    .with_priority(usize::MAX)
    .into_any_element()
}

pub fn start() {
    RECORDER.with_borrow_mut(|recorder| {
        *recorder = Recorder {
            recording: true,
            started: CpuTimes::now(),
            ..Recorder::default()
        }
    });
}

pub fn stop() -> Recording {
    RECORDER.with_borrow_mut(|recorder| {
        let recorder = mem::take(recorder);
        Recording {
            ticks: recorder.ticks,
            off_tick_draws: recorder.off_tick_draws,
            input_messages: recorder.input_messages,
            other_load: recorder.started.map_or(0., CpuTimes::others_since),
        }
    })
}

fn begin_tick() -> Instant {
    RECORDER.with_borrow_mut(|recorder| {
        if mem::take(&mut recorder.drew) && recorder.recording {
            recorder.off_tick_draws += 1;
        }
        recorder.painted = None;
    });
    Instant::now()
}

fn end_tick(start: Instant, end: Instant) {
    RECORDER.with_borrow_mut(|recorder| {
        let drew = mem::take(&mut recorder.drew);
        let painted = recorder.painted.take();
        if recorder.recording {
            recorder.ticks.push(Tick {
                start,
                painted,
                end,
                drew,
            });
        }
    });
}

/// Counts a real input message; `pointer` is a mouse move's position.
#[cfg_attr(not(windows), expect(dead_code))]
fn count_input(pointer: Option<isize>) {
    RECORDER.with_borrow_mut(|recorder| {
        if let Some(pointer) = pointer
            && recorder.last_pointer.replace(pointer) == Some(pointer)
        {
            return;
        }
        if recorder.recording {
            recorder.input_messages += 1;
        }
    });
}

/// The refresh rate in Hz of the display `window` is on.
pub fn refresh_rate(window: &Window, cx: &App) -> Result<f64> {
    platform::refresh_rate(window, cx)
}

/// Starts timing `window`'s frames. Call once.
pub fn install(window: &Window) -> Result<()> {
    platform::install(window)
}

/// Has the window at the size a maximized one gets, where nobody sees it: on
/// Windows past the right edge of the virtual desktop, shown without activating
/// it, and on Linux in the session `scripts/perf.sh` starts.
pub fn place_offscreen(stage: &Stage) -> Result<()> {
    platform::place_offscreen(stage)
}

/// Sets the size of what the window shows, without activating it.
pub fn resize(size: Size<Pixels>, window: &mut Window, cx: &App) {
    platform::resize(size, window, cx);
}

/// Asks Windows to run this process at full speed. Windows slows down
/// processes whose windows aren't in the foreground or on screen (EcoQoS),
/// which would measure an off-screen window, or a visible one the user has
/// clicked away from, on a slower CPU than the app gets in use.
pub fn run_at_full_speed() {
    platform::run_at_full_speed();
}

/// Takes the window out of its maximized state, so it can be resized.
pub fn restore(stage: &Stage) -> Result<()> {
    platform::show(false, stage)
}

pub fn maximize(stage: &Stage) -> Result<()> {
    platform::show(true, stage)
}

#[cfg(windows)]
mod platform {
    use std::{
        sync::atomic::{AtomicIsize, Ordering},
        time::Instant,
    };

    use anyhow::{Context as _, Result, anyhow, bail};
    use gpui::{App, Pixels, Size, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::{FILETIME, RECT},
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo},
        System::Threading::{
            GetCurrentProcess, GetProcessTimes, GetSystemTimes,
            PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
        },
        UI::WindowsAndMessaging::{
            CallWindowProcW, GWL_EXSTYLE, GWLP_WNDPROC, GetClientRect, GetSystemMetrics,
            GetWindowLongPtrW, GetWindowRect, SM_CXVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN, SPI_GETWORKAREA, SW_MAXIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
            SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW, WM_KEYFIRST,
            WM_KEYLAST, WM_MOUSEFIRST, WM_MOUSELAST, WM_MOUSEMOVE, WM_NCMOUSEMOVE,
            WM_NCXBUTTONDBLCLK, WM_PAINT, WNDPROC, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        },
    };

    use super::Stage;

    /// `WM_POINTERUPDATE` through `WM_POINTERROUTEDRELEASED`.
    const WM_POINTERFIRST: u32 = 0x0245;
    const WM_POINTERLAST: u32 = 0x0253;

    /// gpui's window procedure, which ours forwards everything but input to.
    static ORIGINAL: AtomicIsize = AtomicIsize::new(0);
    static HWND_RAW: AtomicIsize = AtomicIsize::new(0);

    pub fn refresh_rate(_: &Window, _: &App) -> Result<f64> {
        let mut info = DWM_TIMING_INFO {
            cbSize: size_of::<DWM_TIMING_INFO>() as u32,
            ..Default::default()
        };
        unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) }
            .context("DwmGetCompositionTimingInfo failed")?;
        let rate = info.rateRefresh;
        if rate.uiDenominator == 0 || rate.uiNumerator == 0 {
            bail!("the compositor reported no refresh rate");
        }
        Ok(rate.uiNumerator as f64 / rate.uiDenominator as f64)
    }

    pub fn install(window: &Window) -> Result<()> {
        let handle = HasWindowHandle::window_handle(window)
            .map_err(|error| anyhow!("no window handle: {error:?}"))?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            bail!("not a Win32 window");
        };
        let hwnd = HWND(handle.hwnd.get() as _);
        HWND_RAW.store(handle.hwnd.get(), Ordering::Relaxed);
        let original =
            unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, procedure as *const () as isize) };
        if original == 0 {
            bail!("could not subclass the window");
        }
        ORIGINAL.store(original, Ordering::Relaxed);
        Ok(())
    }

    /// `WM_PAINT` ends the tick.
    pub fn painted(_: &mut App) {}

    /// Seconds of CPU every core spent busy, and this process's share.
    pub fn cpu_seconds() -> Option<(f64, f64)> {
        let seconds = |time: FILETIME| {
            ((u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)) as f64 / 1e7
        };
        let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
        let [mut created, mut exited, mut own_kernel, mut own_user] = [FILETIME::default(); 4];
        unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut created,
                &mut exited,
                &mut own_kernel,
                &mut own_user,
            )
        }
        .ok()?;
        // System kernel time includes idle time.
        let busy = seconds(kernel) + seconds(user) - seconds(idle);
        Some((busy, seconds(own_kernel) + seconds(own_user)))
    }

    pub fn run_at_full_speed() {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        let _ = unsafe {
            SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                &state as *const _ as *const _,
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        };
    }

    fn hwnd() -> HWND {
        HWND(HWND_RAW.load(Ordering::Relaxed) as _)
    }

    /// Outside any gpui update: the move makes gpui handle WM_SIZE, which
    /// updates the app.
    pub fn place_offscreen(_: &Stage) -> Result<()> {
        let hwnd = hwnd();
        let mut work = RECT::default();
        unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut work as *mut RECT as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .context("reading the work area")?;
        // Not activatable and kept off the taskbar, so showing it takes no
        // focus and puts nothing on screen.
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                style | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as isize,
            );
        }
        let x =
            unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN) }
                + 200;
        let y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let flags = SWP_NOACTIVATE | SWP_NOZORDER;
        unsafe { SetWindowPos(hwnd, None, x, y, 100, 100, flags) }.context("moving the window")?;
        set_client_size(work.right - work.left, work.bottom - work.top);
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        Ok(())
    }

    /// Resizing sends WM_SIZE, which gpui handles by updating the app, so it
    /// can't happen inside a frame's callback. gpui's own `Window::resize`
    /// defers the same way, but activates the window.
    pub fn resize(size: Size<Pixels>, window: &mut Window, cx: &App) {
        let scale = window.scale_factor();
        let device = |length: Pixels| (f32::from(length) * scale).round() as i32;
        let (width, height) = (device(size.width), device(size.height));
        cx.foreground_executor()
            .spawn(async move { set_client_size(width, height) })
            .detach();
    }

    /// Sizes the window so its client area is `width` by `height`.
    fn set_client_size(width: i32, height: i32) {
        let hwnd = hwnd();
        let (mut window, mut client) = (RECT::default(), RECT::default());
        if unsafe { GetWindowRect(hwnd, &mut window).and(GetClientRect(hwnd, &mut client)) }
            .is_err()
        {
            return;
        }
        let frame_w = (window.right - window.left) - (client.right - client.left);
        let frame_h = (window.bottom - window.top) - (client.bottom - client.top);
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE;
        let _ = unsafe { SetWindowPos(hwnd, None, 0, 0, width + frame_w, height + frame_h, flags) };
    }

    pub fn show(maximized: bool, _: &Stage) -> Result<()> {
        let hwnd = HWND(HWND_RAW.load(Ordering::Relaxed) as _);
        let command = if maximized { SW_MAXIMIZE } else { SW_RESTORE };
        let _ = unsafe { ShowWindow(hwnd, command) };
        Ok(())
    }

    unsafe extern "system" fn procedure(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let original: WNDPROC = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Relaxed)) };
        match message {
            WM_PAINT => {
                let start = super::begin_tick();
                let result = unsafe { CallWindowProcW(original, hwnd, message, wparam, lparam) };
                super::end_tick(start, Instant::now());
                result
            }
            WM_MOUSEMOVE => {
                super::count_input(Some(lparam.0));
                LRESULT(0)
            }
            // Client and title bar mouse messages, pointer messages (which
            // gpui reads for touchpads and pens) and keys.
            WM_MOUSEFIRST..=WM_MOUSELAST
            | WM_NCMOUSEMOVE..=WM_NCXBUTTONDBLCLK
            | WM_POINTERFIRST..=WM_POINTERLAST
            | WM_KEYFIRST..=WM_KEYLAST => {
                super::count_input(None);
                LRESULT(0)
            }
            _ => unsafe { CallWindowProcW(original, hwnd, message, wparam, lparam) },
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use std::{cell::Cell, fs, time::Instant};

    use anyhow::{Context as _, Result, bail, ensure};
    use gpui::{App, Pixels, Size, Window};

    use super::Stage;

    /// What `scripts/perf.sh` calls the session it starts, whose window nobody
    /// sees and whose size is the one a run asks for.
    const SESSION: &str = "quadrant-perf-0";

    /// How many parts of a second `/proc` counts CPU time in, on every system
    /// Quadrant is built for.
    const TICKS_PER_SECOND: f64 = 100.;

    thread_local! {
        /// When the tick that hasn't ended yet began.
        static BEGAN: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    pub fn refresh_rate(window: &Window, cx: &App) -> Result<f64> {
        let interval = window
            .refresh_interval(cx)
            .context("the compositor reported no refresh rate")?;
        Ok(1. / interval.as_secs_f64())
    }

    pub fn install(window: &Window) -> Result<()> {
        if !cfg!(target_os = "linux") {
            bail!("perf mode times frames on Windows and Linux only so far");
        }
        begin_with_each_frame(window);
        Ok(())
    }

    /// Asks again before anything else of the frame does, so it stays the
    /// first of the callbacks.
    fn begin_with_each_frame(window: &Window) {
        window.on_next_frame(|window, _| {
            begin_with_each_frame(window);
            // The tick before drew nothing, or painting would have ended it.
            if let Some(began) = BEGAN.take() {
                super::end_tick(began, began);
            }
            BEGAN.set(Some(super::begin_tick()));
        });
    }

    /// Ends the tick once the update that paints has presented the frame too.
    pub fn painted(cx: &mut App) {
        cx.defer(|_| {
            if let Some(began) = BEGAN.take() {
                super::end_tick(began, Instant::now());
            }
        });
    }

    pub fn place_offscreen(stage: &Stage) -> Result<()> {
        ensure!(
            std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| name == SESSION),
            "off screen is the session that scripts/perf.sh starts; run that instead"
        );
        show(true, stage)
    }

    pub fn resize(size: Size<Pixels>, window: &mut Window, _: &App) {
        window.resize(size);
    }

    pub fn show(maximized: bool, stage: &Stage) -> Result<()> {
        stage.update(|window, _| {
            if window.is_maximized() != maximized {
                window.zoom_window();
            }
        })
    }

    /// Seconds of CPU every core spent busy, and this process's share.
    pub fn cpu_seconds() -> Option<(f64, f64)> {
        let all = fs::read_to_string("/proc/stat").ok()?;
        let own = fs::read_to_string("/proc/self/stat").ok()?;
        Some((
            busy(&all)? / TICKS_PER_SECOND,
            spent(&own)? / TICKS_PER_SECOND,
        ))
    }

    /// What `/proc/stat` says of all cores together, without the time they
    /// were idle or waited for a disk.
    fn busy(stat: &str) -> Option<f64> {
        let mut times = stat
            .lines()
            .next()?
            .strip_prefix("cpu ")?
            .split_whitespace();
        let mut next = || times.next()?.parse::<f64>().ok();
        let (user, nice, system) = (next()?, next()?, next()?);
        let (_idle, _waiting) = (next()?, next()?);
        let (interrupts, soft_interrupts, stolen) = (next()?, next()?, next()?);
        Some(user + nice + system + interrupts + soft_interrupts + stolen)
    }

    /// The time in user and in kernel mode of a `/proc/<pid>/stat`, whose
    /// second field is a name that can have spaces and brackets.
    fn spent(stat: &str) -> Option<f64> {
        let mut fields = stat.rsplit_once(')')?.1.split_whitespace().skip(11);
        let mut next = || fields.next()?.parse::<f64>().ok();
        Some(next()? + next()?)
    }

    /// Only Windows slows a process down for being out of sight.
    pub fn run_at_full_speed() {}

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn cpu_time_leaves_out_what_was_idle() {
            let stat = "cpu  100 20 30 4000 500 6 7 8 90 0\ncpu0 1 2 3 4 5 6 7 8 9 0\n";
            assert_eq!(busy(stat), Some(171.));
            assert_eq!(busy("intr 5"), None);
        }

        #[test]
        fn the_own_cpu_time_is_found_behind_any_name() {
            let stat = "42 (a ) name) S 1 42 42 0 -1 4194304 10 0 0 0 250 50 0 0 20 0 9 0";
            assert_eq!(spent(stat), Some(300.));
        }
    }
}
