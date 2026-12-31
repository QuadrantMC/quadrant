//! What every window of Quadrant is made of besides what it shows: its options,
//! what stands around its view, and the title bar with the window buttons,
//! where the OS doesn't draw them.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyView, App, AppContext as _, Bounds, Decorations, DispatchPhase, Div, Entity,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, ScrollDelta,
    ScrollEvent, SharedString, Size, Stateful, Styled as _, TitlebarOptions, Window, WindowBounds,
    WindowControlArea, WindowOptions, canvas, point, prelude::FluentBuilder as _, px,
};
use gpui_component::Root;

use crate::{
    assets::MdIcon,
    fonts,
    platform::backdrop,
    prefs::{self, Prefs},
    theme::{self, Tone},
    widgets::{self, Round},
};

/// A window as wide and high as `size`, in the middle of the screen.
pub fn window_options(
    title: SharedString,
    size: Size<Pixels>,
    min_size: Size<Pixels>,
    cx: &App,
) -> WindowOptions {
    let bounds = Bounds::centered(None, size, cx);
    // With `nativeDecorations` the OS draws the title bar; macOS keeps its
    // traffic lights either way. Only Linux can change this later.
    let native = Prefs::global(cx).native_decorations;
    WindowOptions {
        // Unless the OS draws it, the title bar is drawn by the app; the
        // title still names the window for the taskbar and window switchers.
        titlebar: Some(TitlebarOptions {
            title: Some(title),
            appears_transparent: !native,
            traffic_light_position: (!native).then(|| point(px(12.), px(12.))),
        }),
        window_decorations: Some(prefs::window_decorations(Prefs::global(cx))),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(min_size),
        app_id: Some(crate::desktop_id()),
        ..Default::default()
    }
}

/// What stands around the view of a window.
pub fn root(view: impl Into<AnyView>, window: &mut Window, cx: &mut App) -> Entity<Root> {
    cx.new(|cx| {
        backdrop::follow_theme(window, cx);
        let mut root = Root::new(view, window, cx);
        root.text_style().font_fallbacks = Some(fonts::fill_in());
        root
    })
}

pub struct Frame {
    /// Set by a press on the title bar, so the next mouse move drags the
    /// window on platforms without a native drag region.
    pressed: Rc<Cell<bool>>,
    /// Whether the window opened with the OS title bar. Outside Linux it
    /// keeps what it opened with.
    native_decorations: bool,
}

impl Frame {
    pub fn new(cx: &App) -> Self {
        Self {
            pressed: Rc::default(),
            native_decorations: Prefs::global(cx).native_decorations,
        }
    }

    /// Whether macOS draws its window buttons over the window's top left corner.
    pub fn is_under_controls(&self) -> bool {
        cfg!(target_os = "macos") && !self.native_decorations
    }

    /// Whether the app draws the window buttons, which it doesn't where the
    /// OS draws them: always on macOS, with `nativeDecorations` elsewhere,
    /// unless a Wayland compositor won't draw them.
    fn draws_window_buttons(&self, window: &Window) -> bool {
        if cfg!(target_os = "macos") {
            false
        } else if cfg!(target_os = "linux") {
            matches!(window.window_decorations(), Decorations::Client { .. })
        } else {
            !self.native_decorations
        }
    }

    /// Whether the OS draws a title bar with the window's title above the view.
    #[cfg(feature = "launcher")]
    pub fn has_os_title_bar(&self, window: &Window) -> bool {
        !self.is_under_controls() && !self.draws_window_buttons(window)
    }

    /// Makes `row` the title bar. A press on it moves the window.
    pub fn title_bar(&self, row: Div) -> Stateful<Div> {
        let pressed = || self.pressed.clone();
        row.id("title-bar")
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .justify_between()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .bg(theme::palette().title_bar)
            .border_b(px(theme::look().divider_width))
            .border_color(theme::palette().divider)
            .window_control_area(WindowControlArea::Drag)
            .when(!cfg!(target_os = "windows"), |this| {
                let (down, up, moved) = (pressed(), pressed(), pressed());
                this.on_mouse_down(MouseButton::Left, move |event, window, _| {
                    down.set(event.click_count != 2);
                    if event.click_count == 2 {
                        window.zoom_window();
                    }
                })
                .on_mouse_up(MouseButton::Left, move |_, _, _| up.set(false))
                .on_mouse_move(move |_, window, _| {
                    if moved.take() {
                        window.start_window_move();
                    }
                })
            })
    }

    /// `row` with the window buttons at its end, in one pill with what is in it
    /// already. Where the OS draws them it stands alone.
    pub fn with_window_buttons(
        &self,
        row: Div,
        close: fn(&mut Window, &mut App),
        window: &Window,
        cx: &App,
    ) -> Div {
        clickable(row)
            .p_2()
            .gap_2()
            .when(self.draws_window_buttons(window), |this| {
                let button = |id: &'static str, icon| {
                    widgets::round_button(id, Tone::Control, icon, Round::Window, cx)
                        .debug_selector(move || id.into())
                };
                this.rounded(theme::radius_pill())
                    .bg(theme::palette().surface)
                    .child(
                        button("minimize", MdIcon::Minimize)
                            .accessibility_label("Minimize")
                            .on_click(|_, window, _| window.minimize_window()),
                    )
                    .child(
                        button("close", MdIcon::Close)
                            .accessibility_label("Close")
                            .on_click(move |_, window, cx| close(window, cx)),
                    )
            })
    }
}

/// Takes `element` out of the title bar's drag region, so a press on it
/// reaches its buttons instead of moving the window.
///
/// The whole title bar is a `WindowControlArea::Drag`, and gpui reports the
/// window's control area from every hitbox under the pointer, not only the
/// topmost. Over a button inside the bar, Windows would hear `HTCAPTION`
/// and start a window move that swallows the click; on macOS and Wayland
/// the bar's own press handler would start a move at the first jitter.
/// Blocking the hitboxes behind `element` leaves the bar out of both.
pub fn clickable(element: Div) -> Div {
    element.occlude()
}

/// Ctrl with the wheel zooms, a step per event. Registered for the capture
/// phase, so what is under the pointer doesn't scroll as well.
pub fn zoom_wheel() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|event: &ScrollEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || !event.modifiers.control {
                    return;
                }
                cx.stop_propagation();
                let y = match event.delta {
                    ScrollDelta::Pixels(delta) => f32::from(delta.y),
                    ScrollDelta::Lines(delta) => delta.y,
                };
                // gpui's positive y is the wheel turned away, which
                // zooms in.
                if y != 0. {
                    Prefs::zoom(if y > 0. { 1 } else { -1 }, cx);
                }
            });
        },
    )
    .absolute()
    .size_full()
}
