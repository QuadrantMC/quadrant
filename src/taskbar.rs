//! Progress on the app's taskbar button, for an update download, an export,
//! a modpack download, a game's install and an import from Prism Launcher.
//!
//! Windows draws it on the taskbar button (`ITaskbarList3`); Linux sends the
//! Unity `LauncherEntry` signal that the GNOME dash-to-dock, KDE's task
//! manager and Unity read; macOS draws a bar over the app's icon in the dock
//! tile, which has none of its own.

use gpui::{App, Global, WindowHandle};
use gpui_component::Root;
use quadrant_core::events::Progress;

/// What reports progress.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Job {
    #[cfg_attr(not(feature = "updater"), expect(dead_code))]
    Update,
    Export,
    ModpackDownload,
    #[cfg(feature = "launcher")]
    GameInstall,
    #[cfg(feature = "launcher")]
    Import,
}

/// The jobs under way and their percentages, the most recently moved last. The
/// bar shows the last one; a finished job hands the bar back to the one before
/// it.
#[derive(Debug, Default)]
struct Jobs(Vec<(Job, u8)>);

impl Jobs {
    /// At 100% the job is over.
    fn set(&mut self, job: Job, progress: Progress) {
        self.0.retain(|(running, _)| *running != job);
        let percent = progress.percent();
        if percent < 100 {
            self.0.push((job, percent));
        }
    }

    fn clear(&mut self, job: Job) {
        self.0.retain(|(running, _)| *running != job);
    }

    fn shown(&self) -> Option<u8> {
        self.0.last().map(|(_, percent)| *percent)
    }
}

struct Taskbar {
    jobs: Jobs,
    shown: Option<u8>,
    /// `None` in tests, which have no taskbar.
    bar: Option<platform::Bar>,
}

impl Global for Taskbar {}

/// Starts showing progress on the app's taskbar button, which on Windows is
/// `window`'s. Interactive runs only: without it, `progress` and `clear` do
/// nothing.
pub fn install(window: Option<WindowHandle<Root>>, cx: &mut App) {
    let Some(bar) = platform::Bar::new(window, cx) else {
        return;
    };
    cx.set_global(Taskbar {
        jobs: Jobs::default(),
        shown: None,
        bar: Some(bar),
    });
}

/// Whether a job is under way.
#[cfg(feature = "launcher")]
pub fn is_busy(cx: &App) -> bool {
    cx.try_global::<Taskbar>()
        .is_some_and(|taskbar| taskbar.jobs.shown().is_some())
}

/// How far `job` has come.
pub fn progress(cx: &mut App, job: Job, progress: Progress) {
    change(cx, |jobs| jobs.set(job, progress));
}

/// `job` stopped, finished or not.
pub fn clear(cx: &mut App, job: Job) {
    change(cx, |jobs| jobs.clear(job));
}

fn change(cx: &mut App, f: impl FnOnce(&mut Jobs)) {
    if !cx.has_global::<Taskbar>() {
        return;
    }
    let taskbar = cx.global_mut::<Taskbar>();
    f(&mut taskbar.jobs);
    let shown = taskbar.jobs.shown();
    if shown != taskbar.shown {
        taskbar.shown = shown;
        if let Some(bar) = &taskbar.bar {
            bar.show(shown);
        }
    }
}

#[cfg(windows)]
mod platform {
    use gpui::{App, WindowHandle};
    use gpui_component::Root;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::HWND,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        },
        UI::Shell::{ITaskbarList3, TBPF_NOPROGRESS, TBPF_NORMAL, TaskbarList},
    };

    pub struct Bar {
        list: ITaskbarList3,
        hwnd: HWND,
    }

    impl Bar {
        pub fn new(window: Option<WindowHandle<Root>>, cx: &mut App) -> Option<Self> {
            let hwnd = window?
                .update(cx, |_, window, _| {
                    match window.window_handle().ok()?.as_raw() {
                        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
                        _ => None,
                    }
                })
                .ok()
                .flatten()?;
            // gpui has COM up on this thread already; this only makes sure.
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let list: ITaskbarList3 =
                match unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) } {
                    Ok(list) => list,
                    Err(error) => {
                        log::warn!("No taskbar progress: {error}");
                        return None;
                    }
                };
            unsafe { list.HrInit() }.ok()?;
            Some(Self { list, hwnd })
        }

        pub fn show(&self, percent: Option<u8>) {
            let result = unsafe {
                match percent {
                    Some(percent) => self
                        .list
                        .SetProgressState(self.hwnd, TBPF_NORMAL)
                        .and_then(|()| self.list.SetProgressValue(self.hwnd, percent.into(), 100)),
                    None => self.list.SetProgressState(self.hwnd, TBPF_NOPROGRESS),
                }
            };
            if let Err(error) = result {
                log::debug!("Taskbar progress not shown: {error}");
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::collections::HashMap;

    use futures::{
        StreamExt as _,
        channel::mpsc::{UnboundedSender, unbounded},
    };
    use gpui::{App, WindowHandle};
    use gpui_component::Root;
    use zbus::zvariant::Value;

    const PATH: &str = "/dev/mrquantumoff/quadrant/LauncherEntry";

    /// Hands each change to one background task, which sends them in order
    /// over one session bus connection.
    pub struct Bar(UnboundedSender<Option<u8>>);

    impl Bar {
        pub fn new(_: Option<WindowHandle<Root>>, cx: &mut App) -> Option<Self> {
            let (sender, mut changes) = unbounded::<Option<u8>>();
            cx.background_executor()
                .spawn(async move {
                    let connection = match zbus::Connection::session().await {
                        Ok(connection) => connection,
                        Err(error) => {
                            log::warn!("No launcher progress: {error}");
                            return;
                        }
                    };
                    // The desktop file the launcher shows the progress on.
                    let app_uri = format!("application://{}.desktop", crate::desktop_id());
                    while let Some(percent) = changes.next().await {
                        let properties = HashMap::from([
                            (
                                "progress",
                                Value::from(f64::from(percent.unwrap_or(0)) / 100.),
                            ),
                            ("progress-visible", Value::from(percent.is_some())),
                        ]);
                        if let Err(error) = connection
                            .emit_signal(
                                None::<zbus::names::BusName<'_>>,
                                PATH,
                                "com.canonical.Unity.LauncherEntry",
                                "Update",
                                &(&app_uri, properties),
                            )
                            .await
                        {
                            log::debug!("Launcher progress not shown: {error}");
                        }
                    }
                })
                .detach();
            Some(Self(sender))
        }

        pub fn show(&self, percent: Option<u8>) {
            let _ = self.0.unbounded_send(percent);
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::cell::Cell;

    use gpui::{App, WindowHandle};
    use gpui_component::Root;
    use objc2::{
        DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    };
    use objc2_app_kit::{NSApplication, NSBezierPath, NSColor, NSImageView, NSView};
    use objc2_foundation::{NSInsetRect, NSObjectProtocol, NSPoint, NSRect, NSSize};

    /// The strip at the bottom of the dock icon the bar is drawn in.
    const STRIP_HEIGHT: f64 = 15.;
    const BAR_BOTTOM: f64 = 4.;
    const BAR_HEIGHT: f64 = 8.;

    define_class!(
        // SAFETY: NSView has no subclassing requirements, and `BarView`
        // doesn't implement `Drop`.
        #[unsafe(super(NSView))]
        #[thread_kind = MainThreadOnly]
        #[name = "QuadrantDockProgress"]
        #[ivars = Cell<u8>]
        struct BarView;

        unsafe impl NSObjectProtocol for BarView {}

        impl BarView {
            #[unsafe(method(drawRect:))]
            fn draw_rect(&self, _: NSRect) {
                let track = NSRect::new(
                    NSPoint::new(0., BAR_BOTTOM),
                    NSSize::new(self.bounds().size.width, BAR_HEIGHT),
                );
                NSColor::colorWithWhite_alpha(1., 0.6).set();
                fill_pill(track);
                let mut filled = NSInsetRect(track, 1., 1.);
                filled.size.width *= f64::from(self.ivars().get()) / 100.;
                NSColor::systemBlueColor().set();
                fill_pill(filled);
            }
        }
    );

    fn fill_pill(rect: NSRect) {
        let radius = rect.size.height / 2.;
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius).fill();
    }

    pub struct Bar {
        /// The app's icon with the bar over it, in place of the dock's own
        /// icon while a job runs.
        tile: Retained<NSImageView>,
        bar: Retained<BarView>,
        main_thread: MainThreadMarker,
    }

    impl Bar {
        pub fn new(_: Option<WindowHandle<Root>>, _: &mut App) -> Option<Self> {
            let main_thread = MainThreadMarker::new()?;
            let app = NSApplication::sharedApplication(main_thread);
            let icon = app.applicationIconImage()?;
            let tile = NSImageView::imageViewWithImage(&icon, main_thread);
            let size = app.dockTile().size();
            tile.setFrame(NSRect::new(NSPoint::new(0., 0.), size));
            let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(size.width, STRIP_HEIGHT));
            let bar = BarView::alloc(main_thread).set_ivars(Cell::new(0));
            // SAFETY: NSView's designated initializer, with its signature.
            let bar: Retained<BarView> = unsafe { msg_send![super(bar), initWithFrame: frame] };
            tile.addSubview(&bar);
            Some(Self {
                tile,
                bar,
                main_thread,
            })
        }

        pub fn show(&self, percent: Option<u8>) {
            let tile = NSApplication::sharedApplication(self.main_thread).dockTile();
            if let Some(percent) = percent {
                self.bar.ivars().set(percent);
                self.bar.setNeedsDisplay(true);
                tile.setContentView(Some(&self.tile));
            } else {
                tile.setContentView(None);
            }
            // The dock redraws a tile only when told to.
            tile.display();
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod platform {
    use gpui::{App, WindowHandle};
    use gpui_component::Root;

    pub struct Bar;

    impl Bar {
        pub fn new(_: Option<WindowHandle<Root>>, _: &mut App) -> Option<Self> {
            None
        }

        pub fn show(&self, _: Option<u8>) {}
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::events::HostEvent;

    use super::*;
    use crate::{events::report, test_app};

    #[gpui::test]
    fn a_modpack_that_fails_halfway_leaves_the_bar(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        cx.update(|_, cx| {
            cx.set_global(Taskbar {
                jobs: Jobs::default(),
                shown: None,
                bar: None,
            })
        });
        let modpack = || "Alpha".to_string();
        let halfway = HostEvent::ModpackDownloadProgress {
            modpack: modpack(),
            progress: Progress::new(0.5),
        };
        report(halfway, &mut cx);
        assert_eq!(cx.update(|_, cx| cx.global::<Taskbar>().shown), Some(50));
        report(
            HostEvent::ModpackDownloadFailed { modpack: modpack() },
            &mut cx,
        );
        assert_eq!(cx.update(|_, cx| cx.global::<Taskbar>().shown), None);
    }

    #[test]
    fn the_last_job_to_move_owns_the_bar() {
        let mut jobs = Jobs::default();
        assert_eq!(jobs.shown(), None);
        jobs.set(Job::Export, Progress::new(0.25));
        jobs.set(Job::ModpackDownload, Progress::new(0.5));
        assert_eq!(jobs.shown(), Some(50));
        jobs.set(Job::Export, Progress::new(0.304));
        assert_eq!(jobs.shown(), Some(30));
        jobs.clear(Job::Export);
        assert_eq!(jobs.shown(), Some(50));
    }

    #[test]
    fn a_job_at_100_percent_is_over() {
        let mut jobs = Jobs::default();
        jobs.set(Job::ModpackDownload, Progress::new(0.5));
        jobs.set(Job::ModpackDownload, Progress::new(0.996));
        assert_eq!(jobs.shown(), None);
        jobs.set(Job::Export, Progress::new(1.));
        assert_eq!(jobs.shown(), None);
    }
}
