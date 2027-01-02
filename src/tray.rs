//! The app's tray: closing the window hides it and Quadrant keeps running,
//! its background work included, until the tray's Quit. A left click on the
//! icon brings the window back; its menu offers "Show/Hide" and "Quit".
//!
//! Only the main window goes there: a game's log (`log_window`) stays open
//! beside the game. Quitting closes both.
//!
//! The window comes back as it was, pages and all. Windows and macOS can hide
//! it themselves; on Linux [`crate::platform::hideable`] does. Without a tray
//! (no StatusNotifierWatcher on the Linux desktop, or the tray failed to
//! start) closing quits, so the app never lingers out of reach.

use std::rc::Rc;

use anyhow::{Context as _, Result};
use futures::StreamExt as _;
use gpui::{App, AsyncApp, Global, QuitMode, Task, Window, WindowHandle};
use gpui_component::Root;

#[cfg(feature = "launcher")]
use crate::while_playing;

/// The tray's menu items, which aren't translated.
const SHOW_HIDE: &str = "Show/Hide";
const QUIT: &str = "Quit";

/// What the tray asks of the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// A left click on the icon.
    Show,
    /// "Show/Hide"
    Toggle,
    /// "Quit"
    Quit,
}

/// Opens the main window, for a Linux start that went straight to the tray.
type Open = Rc<dyn Fn(&mut App) -> Task<Result<WindowHandle<Root>>>>;

/// The tray and the window it shows and hides.
struct Tray {
    /// Removing the icon when dropped, which is never before the app quits.
    _icon: platform::Icon,
    /// The main window; `None` on Linux until the tray first shows
    /// it after an `--autostart`.
    window: Option<WindowHandle<Root>>,
    hidden: bool,
    #[cfg_attr(not(target_os = "linux"), expect(dead_code))]
    open: Open,
}

impl Global for Tray {}

/// Puts the icon in the tray, so closing `window` hides it from now on.
/// When `window` is `None` (Linux `--autostart`), the app starts hidden in the
/// tray without flashing a window. Returns whether a tray was installed.
pub fn install(
    window: Option<WindowHandle<Root>>,
    open: impl Fn(&mut App) -> Task<Result<WindowHandle<Root>>> + 'static,
    cx: &mut App,
) -> bool {
    let (commands, mut received) = futures::channel::mpsc::unbounded();
    let icon = match platform::spawn(commands) {
        Ok(icon) => icon,
        Err(error) => {
            log::warn!("No tray icon, so closing the window quits: {error:#}");
            return false;
        }
    };
    // On Linux the app can start without a window.
    cx.set_quit_mode(QuitMode::Explicit);
    cx.set_global(Tray {
        _icon: icon,
        hidden: window.is_none(),
        window,
        open: Rc::new(open),
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(command) = received.next().await {
            run(command, cx).await;
        }
    })
    .detach();
    true
}

/// Makes the platform's close (Alt+F4, the taskbar, the macOS close button,
/// the compositor) do what the title bar's close does.
pub fn watch_close(window: WindowHandle<Root>, cx: &mut App) {
    let _ = window.update(cx, |_, window, cx| {
        window.on_window_should_close(cx, |window, cx| {
            if cx.has_global::<Tray>() {
                hide(window, cx);
                return false;
            }
            quit(window, cx)
        });
    });
}

/// The title bar's close: hides the window into the tray, or quits when
/// there is none.
pub fn close(window: &mut Window, cx: &mut App) {
    if cx.has_global::<Tray>() {
        hide(window, cx);
    } else {
        quit(window, cx);
    }
}

/// Quits, unless the user has to be asked first. Returns whether it does.
fn quit(window: &mut Window, cx: &mut App) -> bool {
    #[cfg(feature = "launcher")]
    if while_playing::has_games(cx) {
        while_playing::ask_before_quitting(window, cx);
        return false;
    }
    let _ = window;
    cx.quit();
    true
}

/// Whether the app waits in the tray, without a window to be seen.
#[cfg(feature = "updater")]
pub fn is_hidden(cx: &App) -> bool {
    cx.try_global::<Tray>().is_some_and(|tray| tray.hidden)
}

/// Hides the window into the tray, if there is one. Returns whether it is
/// hidden now and wasn't before.
#[cfg(feature = "launcher")]
pub fn hide_window(cx: &mut App) -> bool {
    let Some(tray) = cx.try_global::<Tray>().filter(|tray| !tray.hidden) else {
        return false;
    };
    let Some(window) = tray.window else {
        return false;
    };
    // The window may be what asks for it.
    cx.global_mut::<Tray>().hidden = true;
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, cx| platform::hide(window, cx));
    });
    true
}

/// Brings the window back out of the tray.
#[cfg(feature = "launcher")]
pub fn show_window(cx: &mut App) {
    if cx.try_global::<Tray>().is_some_and(|tray| tray.hidden) {
        cx.spawn(async move |cx: &mut AsyncApp| show(cx).await)
            .detach();
    }
}

/// Puts `window` in front of the others, out of the taskbar if it was there.
#[cfg(feature = "launcher")]
pub fn raise(window: &mut Window, cx: &mut App) {
    platform::show(window, cx);
}

/// Puts a window opened hidden for `--autostart` in the tray. Without a tray
/// it shows the window, which would otherwise be out of reach.
pub fn start_hidden(window: WindowHandle<Root>, cx: &mut App) {
    if !cx.has_global::<Tray>() {
        let _ = window.update(cx, |_, window, cx| platform::show(window, cx));
        return;
    }
    cx.global_mut::<Tray>().hidden = true;
}

/// Brings the window back when the OS asks to reopen the app (e.g. clicking
/// the macOS Dock icon while hidden in the tray).
pub fn reopen_from_os(cx: &mut App) {
    if cx.has_global::<Tray>() {
        cx.spawn(async move |cx: &mut AsyncApp| show(cx).await)
            .detach();
    }
}

/// Brings the main window back for a second launch or a link: out of the tray,
/// restored, centred and in front. `window` is the one `main` opened, which is
/// the main window for good when there is no tray. `None` if it couldn't be
/// opened again.
pub async fn reveal(
    window: Option<WindowHandle<Root>>,
    cx: &mut AsyncApp,
) -> Option<WindowHandle<Root>> {
    let window = bring_forward(window, cx).await?;
    let _ = cx.update(|cx| window.update(cx, |_, window, _| platform::center(window)));
    Some(window)
}

/// [`reveal`] that leaves the window where it is, for what the user did in
/// another window of Quadrant.
pub async fn bring_forward(
    window: Option<WindowHandle<Root>>,
    cx: &mut AsyncApp,
) -> Option<WindowHandle<Root>> {
    let has_tray = cx.update(|cx| cx.has_global::<Tray>());
    let window = if has_tray {
        show(cx).await;
        cx.update(|cx| cx.global::<Tray>().window)?
    } else {
        let window = window?;
        let _ = cx.update(|cx| window.update(cx, |_, window, cx| platform::show(window, cx)));
        window
    };
    Some(window)
}

async fn run(command: Command, cx: &mut AsyncApp) {
    let hidden = cx.update(|cx| cx.global::<Tray>().hidden);
    match command {
        Command::Quit => leave(cx).await,
        Command::Show => show(cx).await,
        Command::Toggle if hidden => show(cx).await,
        Command::Toggle => cx.update(|cx| {
            if let Some(window) = cx.global::<Tray>().window {
                let _ = window.update(cx, |_, window, cx| hide(window, cx));
            }
        }),
    }
}

/// Quits. What has to be asked first takes the window.
async fn leave(cx: &mut AsyncApp) {
    #[cfg(feature = "launcher")]
    if cx.update(|cx| while_playing::has_games(cx)) {
        show(cx).await;
        let asked = cx.update(|cx| {
            let window = cx.global::<Tray>().window?;
            window.update(cx, |_, window, cx| quit(window, cx)).ok()
        });
        if asked.is_some() {
            return;
        }
    }
    cx.update(|cx| cx.quit());
}

fn hide(window: &mut Window, cx: &mut App) {
    cx.global_mut::<Tray>().hidden = true;
    platform::hide(window, cx);
}

async fn show(cx: &mut AsyncApp) {
    #[cfg(target_os = "linux")]
    if let Err(error) = bring_back(cx).await {
        log::error!("Failed to open the window again: {error:#}");
        return;
    }
    cx.update(|cx| {
        let Some(window) = cx.global::<Tray>().window else {
            return;
        };
        let _ = window.update(cx, |_, window, cx| platform::show(window, cx));
        cx.global_mut::<Tray>().hidden = false;
        #[cfg(feature = "launcher")]
        while_playing::window_shown(cx);
    });
}

/// Gives the window its place on the screen again, or opens the first one.
#[cfg(target_os = "linux")]
async fn bring_back(cx: &mut AsyncApp) -> Result<()> {
    if let Some(window) = cx.update(|cx| cx.global::<Tray>().window) {
        crate::platform::hideable::show(window.into())?;
        return cx.update(|cx| window.update(cx, |_, window, _| window.refresh()));
    }
    let window = cx.update(|cx| cx.global::<Tray>().open.clone()(cx)).await?;
    cx.update(|cx| {
        watch_close(window, cx);
        cx.global_mut::<Tray>().window = Some(window);
    });
    Ok(())
}

/// The app's icon as straight RGBA rows.
fn icon_rgba() -> Result<(Vec<u8>, u32, u32)> {
    let image = image::load_from_memory(include_bytes!("../packaging/icons/32x32.png"))
        .context("the tray icon")?
        .into_rgba8();
    let (width, height) = image.dimensions();
    Ok((image.into_raw(), width, height))
}

/// ARGB32 in network byte order, as a StatusNotifierItem's pixmap wants it.
#[cfg_attr(not(any(target_os = "linux", test)), expect(dead_code))]
fn argb(rgba: &[u8]) -> Vec<u8> {
    let (pixels, _) = rgba.as_chunks::<4>();
    pixels
        .iter()
        .flat_map(|&[r, g, b, a]| [a, r, g, b])
        .collect()
}

#[cfg(any(windows, target_os = "macos"))]
mod platform {
    use anyhow::Result;
    use futures::channel::mpsc::UnboundedSender;
    use gpui::{App, Window};
    use tray_icon::{
        MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem},
    };

    use super::{Command, QUIT, SHOW_HIDE};

    pub type Icon = TrayIcon;

    pub fn spawn(commands: UnboundedSender<Command>) -> Result<TrayIcon> {
        let show = MenuItem::with_id("show", SHOW_HIDE, true, None);
        let quit = MenuItem::with_id("quit", QUIT, true, None);
        let menu = Menu::with_items(&[&show, &quit])?;
        let (rgba, width, height) = super::icon_rgba()?;
        let menu_commands = commands.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            let command = match event.id().0.as_str() {
                "show" => Command::Toggle,
                "quit" => Command::Quit,
                _ => return,
            };
            let _ = menu_commands.unbounded_send(command);
        })));
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = commands.unbounded_send(Command::Show);
            }
        }));
        Ok(TrayIconBuilder::new()
            .with_icon(tray_icon::Icon::from_rgba(rgba, width, height)?)
            .with_tooltip(crate::PRODUCT_NAME)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?)
    }

    /// Takes the window off the screen and the taskbar.
    pub fn hide(window: &mut Window, cx: &mut App) {
        #[cfg(windows)]
        {
            use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
            let _ = cx;
            if let Some(hwnd) = crate::platform::hwnd(window) {
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
        }
        #[cfg(target_os = "macos")]
        {
            #[cfg(feature = "launcher")]
            if crate::log_window::is_any(cx) {
                // It stays beside the game, and only the app as a whole can be
                // hidden.
                return window.minimize_window();
            }
            let _ = window;
            cx.hide();
        }
    }

    /// Puts the window back, restored and in front.
    pub fn show(window: &mut Window, cx: &mut App) {
        #[cfg(windows)]
        {
            use windows::Win32::UI::WindowsAndMessaging::{
                IsIconic, SW_RESTORE, SW_SHOW, ShowWindow,
            };
            let _ = cx;
            if let Some(hwnd) = crate::platform::hwnd(window) {
                // SW_SHOW keeps a minimized window minimized, so one hidden
                // from the taskbar while minimized would come back as a
                // taskbar button only.
                // SAFETY: plain Win32 calls on this process's own window.
                let _ = unsafe {
                    let how = if IsIconic(hwnd).as_bool() {
                        SW_RESTORE
                    } else {
                        SW_SHOW
                    };
                    ShowWindow(hwnd, how)
                };
            }
        }
        #[cfg(target_os = "macos")]
        cx.activate(true);
        window.activate_window();
    }

    /// Restores a minimized window and centres it on its monitor's work area. A
    /// maximized window stays put. gpui can't move a window on macOS, so there
    /// it only comes to the front.
    pub fn center(window: &mut Window) {
        #[cfg(windows)]
        if let Some(hwnd) = crate::platform::hwnd(window) {
            use windows::Win32::{
                Foundation::RECT,
                Graphics::Gdi::{
                    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
                },
                UI::WindowsAndMessaging::{
                    GetWindowRect, IsIconic, IsZoomed, SW_RESTORE, SWP_NOACTIVATE, SWP_NOSIZE,
                    SWP_NOZORDER, SetWindowPos, ShowWindow,
                },
            };
            // SAFETY: plain Win32 calls on this process's own window, with
            // stack-owned out parameters.
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                if IsZoomed(hwnd).as_bool() {
                    return;
                }
                let mut rect = RECT::default();
                let mut monitor = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetWindowRect(hwnd, &mut rect).is_err()
                    || !GetMonitorInfoW(
                        MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                        &mut monitor,
                    )
                    .as_bool()
                {
                    return;
                }
                let work = monitor.rcWork;
                let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
                let x = work.left + (work.right - work.left - width) / 2;
                let y = work.top + (work.bottom - work.top - height) / 2;
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        #[cfg(target_os = "macos")]
        let _ = window;
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use anyhow::Result;
    use futures::channel::mpsc::UnboundedSender;
    use gpui::{App, Window};
    use ksni::{
        MenuItem,
        blocking::{Handle, TrayMethods as _},
        menu::StandardItem,
    };

    use super::{Command, QUIT, SHOW_HIDE};

    pub type Icon = Handle<StatusNotifier>;

    /// The StatusNotifierItem. ksni calls it on its own thread; it only
    /// passes commands on.
    pub struct StatusNotifier {
        commands: UnboundedSender<Command>,
        icon: ksni::Icon,
    }

    impl StatusNotifier {
        fn send(&self, command: Command) {
            let _ = self.commands.unbounded_send(command);
        }
    }

    impl ksni::Tray for StatusNotifier {
        fn id(&self) -> String {
            crate::desktop_id()
        }

        fn title(&self) -> String {
            crate::PRODUCT_NAME.into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            vec![self.icon.clone()]
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            self.send(Command::Show);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            let item = |label: &str, command: Command| {
                StandardItem {
                    label: label.into(),
                    activate: Box::new(move |this: &mut Self| this.send(command)),
                    ..Default::default()
                }
                .into()
            };
            vec![item(SHOW_HIDE, Command::Toggle), item(QUIT, Command::Quit)]
        }
    }

    /// Fails when no StatusNotifierWatcher runs, e.g. GNOME without its
    /// AppIndicator extension: there is no tray to come back from.
    pub fn spawn(commands: UnboundedSender<Command>) -> Result<Handle<StatusNotifier>> {
        let (rgba, width, height) = super::icon_rgba()?;
        let tray = StatusNotifier {
            commands,
            icon: ksni::Icon {
                width: width as i32,
                height: height as i32,
                data: super::argb(&rgba),
            },
        };
        // A Flatpak sandbox may not own a well-known D-Bus name.
        let sandboxed = std::path::Path::new("/.flatpak-info").exists();
        Ok(tray.disable_dbus_name(sandboxed).spawn()?)
    }

    /// Takes the window off the screen once this update is over, unless it
    /// was shown again by then.
    pub fn hide(window: &mut Window, cx: &mut App) {
        let window = window.window_handle();
        cx.spawn(async move |cx| {
            if cx.update(|cx| cx.global::<super::Tray>().hidden) {
                crate::platform::hideable::hide(window);
            }
        })
        .detach();
    }

    pub fn show(window: &mut Window, _: &mut App) {
        window.activate_window();
    }

    /// Wayland leaves where a window goes, and whether it is minimized, to
    /// the compositor.
    pub fn center(_: &mut Window) {}
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod platform {
    use anyhow::{Result, bail};
    use futures::channel::mpsc::UnboundedSender;
    use gpui::{App, Window};

    use super::Command;

    pub type Icon = ();

    pub fn spawn(_: UnboundedSender<Command>) -> Result<()> {
        bail!("no tray on this platform")
    }

    pub fn hide(_: &mut Window, _: &mut App) {}

    pub fn show(window: &mut Window, _: &mut App) {
        window.activate_window();
    }

    pub fn center(_: &mut Window) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_decodes() {
        let (rgba, width, height) = icon_rgba().unwrap();
        assert_eq!((width, height), (32, 32));
        assert_eq!(rgba.len(), 32 * 32 * 4);
    }

    #[test]
    fn pixmaps_put_alpha_first() {
        assert_eq!(argb(&[1, 2, 3, 4, 5, 6, 7, 8]), [4, 1, 2, 3, 8, 5, 6, 7]);
    }
}
