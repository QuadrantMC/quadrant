//! A tab's bar, such as its search, which scrolls up with the rest of the page
//! and then stays at the top of the screen.
//!
//! While it does, a space as high as it is in its place, and what it is over is
//! cut off, as the page behind it shows through.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, Div, EntityId, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Rems, ScrollEvent, Styled as _, Window, canvas, div, px, rems,
};

/// Over the bar while it stays.
const OVER: Rems = rems(1.);

/// How far under the top of the screen it stays.
pub fn over(window: &Window) -> Pixels {
    OVER.to_pixels(window.rem_size())
}

#[derive(Default)]
pub struct PinnedBar {
    /// How high it was drawn last.
    height: Rc<Cell<Pixels>>,
    /// Whether it is at the top of the screen now and not in its place.
    pub is_held: bool,
}

impl PinnedBar {
    /// `bar` as it is drawn, wherever that is. The `view` has to know its height.
    pub fn measured(&self, bar: impl IntoElement, view: EntityId) -> Div {
        let height = self.height.clone();
        let measure = canvas(
            move |bounds, window, _| {
                if height.replace(bounds.size.height) != bounds.size.height {
                    window.on_next_frame(move |_, cx| cx.notify(view));
                }
            },
            |_, _, _, _| {},
        );
        div()
            .relative()
            .w_full()
            .child(bar)
            .child(measure.absolute().size_full())
    }

    /// What is in its place while it is held.
    pub fn space(&self) -> Div {
        div().flex_none().h(self.height.get())
    }

    /// `body`, which scrolls, under the `bar` if that is held. The wheel over the
    /// bar goes to `scroll`, as how far down it turned. Scrolling less far down
    /// than there was before is only known once `body` is laid out, so after that
    /// `is_past` says whether the bar belongs at the top, and the `view` is drawn
    /// again if it isn't where it belongs.
    pub fn render(
        &self,
        bar: Option<AnyElement>,
        body: impl IntoElement,
        scroll: impl Fn(Pixels, &mut App) + 'static,
        is_past: impl Fn(&Window) -> bool + 'static,
        view: EntityId,
        window: &Window,
    ) -> Div {
        let hidden = match bar.is_some() {
            true => self.height.get() + over(window),
            false => px(0.),
        };
        let below = |top: Pixels| div().absolute().left_0().right_0().bottom_0().top(top);
        let is_held = self.is_held;
        let check = canvas(
            move |_, window, _| {
                if is_past(window) != is_held {
                    window.on_next_frame(move |_, cx| cx.notify(view));
                }
            },
            |_, _, _, _| {},
        );
        div()
            .size_full()
            .relative()
            .children(bar.map(|bar| {
                let bar = div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .pt(OVER)
                    .child(bar);
                bar.on_scroll(move |event: &ScrollEvent, window, cx| {
                    scroll(-event.delta.pixel_delta(window.line_height()).y, cx);
                    cx.notify(view);
                })
            }))
            .child(
                below(hidden)
                    .overflow_hidden()
                    .child(below(-hidden).child(body)),
            )
            .child(check.absolute().size_0())
    }
}
