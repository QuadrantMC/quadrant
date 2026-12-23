//! What is either on or off.

use gpui::{
    Div, ElementId, InteractiveElement as _, ParentElement as _, Stateful, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::Icon;

use crate::{assets::MdIcon, theme};

/// The desktop app's Headless UI switch: an `h-8 w-16` slate-700 track that
/// turns emerald-800 when on, with a `size-8` slate-300 thumb.
pub fn setting_switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let p = theme::palette();
    let (track, hover) = if on {
        (p.switch_on, p.switch_on_hover)
    } else {
        (p.control, p.control_hover)
    };
    div()
        .id(id)
        .flex_shrink_0()
        .h_8()
        .w_16()
        .rounded_full()
        .bg(track)
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .child(
            div()
                .size_8()
                .rounded_full()
                .bg(p.text_soft)
                .when(on, |thumb| thumb.ml_8()),
        )
}

/// A `w-5 h-5` checkbox with the desktop app's emerald-600 accent.
pub fn checkbox(id: impl Into<ElementId>, checked: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .size_5()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .cursor_pointer()
        .map(|this| {
            let p = theme::palette();
            if checked {
                this.bg(p.positive)
                    .child(Icon::new(MdIcon::Check).size_4().text_color(p.on_accent))
            } else {
                // Light in every theme, as the browser's unchecked box.
                this.bg(p.on_accent).border_1().border_color(p.text_muted)
            }
        })
}
