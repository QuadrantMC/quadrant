//! A game's log in a window of its own, to keep beside the game or on another
//! screen. It is the Log tab in the frame that the main window has too.
//!
//! There is one for each game, which [`open`] brings back to the front. It lives
//! as long as Quadrant does: the main window can wait in the tray meanwhile, and
//! closing this one closes nothing else. It goes when its game is deleted, when
//! the launcher is hidden and when the user signs out. What needs a page of
//! Quadrant opens it in the main window (`app::go_to` and its like).

use std::collections::{HashMap, HashSet};

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, Global, InteractiveElement as _,
    IntoElement, KeyBinding, ParentElement as _, Pixels, Render, SharedString, Size, Styled as _,
    Window, WindowBounds, WindowHandle, actions, div, prelude::FluentBuilder as _, px, size,
};
use gpui_component::{Root, h_flex, v_flex};

use crate::{
    app::{
        self,
        frame::{self, Frame},
    },
    i18n::t,
    instances::Instances,
    launcher,
    pages::entry_tabs::LogTab,
    prefs::Prefs,
    snackbar::{self, Snackbar},
    theme, tray, widgets,
};

const SIZE: Size<Pixels> = size(px(960.), px(600.));
/// The bar of the log is in two rows then, with some lines under it.
pub const MIN_SIZE: Size<Pixels> = size(px(480.), px(320.));
/// How far a window is from the one opened before it.
const STEP: Pixels = px(32.);

/// The windows by the instance whose log they show.
#[derive(Default)]
struct LogWindows {
    open: HashMap<String, WindowHandle<Root>>,
    opening: HashSet<String>,
    /// Where they were last, for as long as Quadrant runs.
    places: HashMap<String, WindowBounds>,
}

impl Global for LogWindows {}

actions!(quadrant, [CloseWindow]);

/// Has Ctrl+W, and Cmd+W on macOS, close the window it is pressed in, if it is a log's.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("ctrl-w", CloseWindow, None)]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([KeyBinding::new("cmd-w", CloseWindow, None)]);
    cx.on_action(|_: &CloseWindow, cx| app::in_active_window(cx, LogWindow::close));
}

/// Shows the log of the instance `id` in its own window, in front of the others.
pub fn open(id: String, cx: &mut App) {
    bring(id, None, cx);
}

/// [`open`] with this run of the instance on show.
pub fn open_run(id: String, run: String, cx: &mut App) {
    bring(id, Some(run), cx);
}

fn bring(id: String, run: Option<String>, cx: &mut App) {
    if !launcher::is_shown(cx) || !cx.default_global::<LogWindows>().opening.insert(id.clone()) {
        return;
    }
    // The window may be what is updated now.
    cx.defer(move |cx| {
        let window = cx.global::<LogWindows>().open.get(&id).copied();
        let is_back = window.is_some_and(|window| {
            let raised = window.update(cx, |root, window, cx| {
                if let (Some(run), Ok(view)) = (&run, root.view().clone().downcast::<LogWindow>()) {
                    let tab = view.read(cx).tab.clone();
                    tab.update(cx, |tab, cx| tab.open_run(run, cx));
                }
                tray::raise(window, cx);
            });
            raised.is_ok()
        });
        if is_back {
            cx.global_mut::<LogWindows>().opening.remove(&id);
        } else {
            open_new(id, run, cx);
        }
    });
}

/// Whether the instance's log has a window, or is about to.
pub fn is_open(id: &str, cx: &App) -> bool {
    let windows = cx.try_global::<LogWindows>();
    windows.is_some_and(|windows| windows.open.contains_key(id) || windows.opening.contains(id))
}

/// Whether the user works in the window of the instance's log now.
pub fn is_used(id: &str, cx: &App) -> bool {
    let windows = cx.try_global::<LogWindows>();
    let window = windows.and_then(|windows| windows.open.get(id));
    window.is_some_and(|window| cx.active_window() == Some((*window).into()))
}

/// Whether one is open or about to be.
#[cfg(target_os = "macos")]
pub fn is_any(cx: &App) -> bool {
    let windows = cx.try_global::<LogWindows>();
    windows.is_some_and(|windows| !windows.open.is_empty() || !windows.opening.is_empty())
}

/// How large a window is at first and at the least: more with a larger UI, so
/// that there is room for lines, but no more than the screen has. At first some
/// of the screen stays free.
fn sizes(cx: &App) -> (Size<Pixels>, Size<Pixels>) {
    let scale = (Prefs::global(cx).ui_scale as f32 / 100.).max(1.);
    let (mut first, mut least) = [SIZE, MIN_SIZE]
        .map(|size| size.map(|side| side * scale))
        .into();
    if let Some(screen) = cx.primary_display().map(|screen| screen.bounds().size) {
        least = least.min(&screen).max(&MIN_SIZE);
        first = first.min(&screen.map(|side| side * 0.8));
    }
    (first.max(&least), least)
}

fn open_new(id: String, run: Option<String>, cx: &mut App) {
    let title = title(&id, cx);
    let (size, least) = sizes(cx);
    let mut options = frame::window_options(title, size, least, cx);
    let windows = cx.global::<LogWindows>();
    let (place, others) = (windows.places.get(&id).copied(), windows.open.len());
    match place.filter(|place| is_on_a_screen(place, cx)) {
        // The UI may be larger now than when it was closed.
        Some(WindowBounds::Windowed(mut bounds)) => {
            bounds.size = bounds.size.max(&least);
            options.window_bounds = Some(WindowBounds::Windowed(bounds));
        }
        Some(place) => options.window_bounds = Some(place),
        None => {
            if let Some(WindowBounds::Windowed(bounds)) = &mut options.window_bounds {
                bounds.origin.x += STEP * others;
                bounds.origin.y += STEP * others;
            }
        }
    }
    let opened = cx.open_window(options, {
        let id = id.clone();
        move |window, cx| {
            let view = cx.new(|cx| LogWindow::new(id, run, window, cx));
            frame::root(view, window, cx)
        }
    });
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            let windows = cx.global_mut::<LogWindows>();
            windows.opening.remove(&id);
            match opened {
                Ok(window) => {
                    windows.open.insert(id, window);
                    let _ = window.update(cx, |_, window, cx| tray::raise(window, cx));
                }
                Err(error) => log::error!("Failed to open the window of a log: {error:#}"),
            }
        });
    })
    .detach();
}

/// Whether any of it can be seen: its screen may be unplugged by now.
fn is_on_a_screen(place: &WindowBounds, cx: &App) -> bool {
    let bounds = place.get_bounds();
    let mut screens = cx.displays().into_iter().peekable();
    screens.peek().is_none() || screens.any(|screen| screen.bounds().intersects(&bounds))
}

/// The game's name and what it is of it.
fn title(id: &str, cx: &mut App) -> SharedString {
    let name = Instances::global(cx).read(cx).name_of(id);
    let name = name.unwrap_or_else(|| id.to_string());
    format!("{name} · {}", t("tabLog")).into()
}

/// The window of the instance `id` and what fills it.
#[cfg(feature = "screenshot")]
pub fn preview(id: &str, cx: &App) -> Option<(gpui::AnyWindowHandle, Entity<LogTab>)> {
    let window = *cx.try_global::<LogWindows>()?.open.get(id)?;
    let view = window.read(cx).ok()?.view().clone();
    let view = view.downcast::<LogWindow>().ok()?;
    Some((window.into(), view.read(cx).tab.clone()))
}

pub struct LogWindow {
    id: String,
    title: SharedString,
    frame: Frame,
    tab: Entity<LogTab>,
    snackbar: Entity<Snackbar>,
    /// The instance was in the list, so it is deleted once it isn't.
    was_listed: bool,
    /// Somebody could play, so they signed out once nobody can.
    could_play: bool,
}

impl LogWindow {
    fn new(id: String, run: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let instances = Instances::global(cx);
        cx.observe_in(&instances, window, |this, _, window, cx| {
            this.follow(window, cx)
        })
        .detach();
        launcher::observe_in(window, cx, Self::follow);
        // The language is one of them.
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            this.name(window, cx);
        })
        .detach();
        cx.observe_window_bounds(window, |this, window, cx| {
            let place = window.window_bounds();
            let windows = cx.global_mut::<LogWindows>();
            windows.places.insert(this.id.clone(), place);
        })
        .detach();
        cx.on_release(|this, cx| {
            cx.global_mut::<LogWindows>().open.remove(&this.id);
        })
        .detach();
        let tab = cx.new(|cx| LogTab::for_window(id.clone(), run, window, cx));
        Self {
            title: title(&id, cx),
            frame: Frame::new(cx),
            tab,
            snackbar: snackbar::beside(window, cx),
            was_listed: instances.read(cx).get(&id).is_some(),
            could_play: launcher::can_play(cx),
            id,
        }
    }

    /// Closes the window when there is nothing for it to show anymore, and
    /// keeps its title right until then.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let instances = Instances::global(cx);
        let instances = instances.read(cx);
        let is_listed = instances.get(&self.id).is_some();
        let is_deleted = self.was_listed && !is_listed && instances.is_known();
        self.was_listed |= is_listed;
        let can_play = launcher::can_play(cx);
        let is_signed_out = self.could_play && !can_play;
        self.could_play |= can_play;
        if is_deleted || is_signed_out || !launcher::is_shown(cx) {
            return self.close(window, cx);
        }
        if is_listed {
            self.name(window, cx);
        }
    }

    fn name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = title(&self.id, cx);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
            cx.notify();
        }
    }

    /// For Ctrl+F.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab.update(cx, |tab, cx| tab.focus_search(window, cx));
    }

    pub fn close(&mut self, window: &mut Window, _: &mut Context<Self>) {
        window.remove_window();
    }

    /// The OS writes the title itself where it draws the title bar, and this
    /// one has nothing else to say.
    fn render_title_bar(&self, window: &Window, cx: &App) -> Option<impl IntoElement + use<>> {
        if self.frame.has_os_title_bar(window) {
            return None;
        }
        let title = widgets::heading(self.title.clone())
            .debug_selector(|| "log-window-title".into())
            .text_lg()
            .font_weight(FontWeight::EXTRA_BOLD)
            .truncate();
        let pill = div()
            .min_w_0()
            .px_4()
            .py_1p5()
            .rounded(theme::radius_pill())
            .bg(theme::palette().title_fill)
            .child(title);
        let buttons = self.frame.with_window_buttons(
            h_flex().flex_shrink_0(),
            |window, _| window.remove_window(),
            window,
            cx,
        );
        let bar = self
            .frame
            .title_bar(h_flex())
            // Beside macOS's buttons, which no rail makes room for here.
            .when(self.frame.is_under_controls(), |bar| bar.pl(px(84.)))
            .child(pill)
            .child(buttons);
        Some(bar)
    }
}

impl Render for LogWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("log-window")
            .size_full()
            .text_color(theme::palette().text)
            .children(self.render_title_bar(window, cx))
            .child(div().flex_1().min_h_0().p_4().child(self.tab.clone()))
            .child(self.snackbar.clone())
            .child(frame::zoom_wheel())
    }
}

#[cfg(test)]
mod tests;
