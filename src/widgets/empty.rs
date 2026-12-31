//! What stands where there is nothing to list.

use gpui::{
    Div, FontWeight, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{Icon, v_flex};

use crate::{assets::MdIcon, theme};

/// Says that a page or a list is empty and what to do about it. The caller
/// adds the buttons that do it.
pub fn empty_state(icon: MdIcon, title: SharedString, hint: SharedString) -> Div {
    v_flex()
        .min_w_0()
        .py(rems(4.375))
        .px_5()
        .items_center()
        .justify_center()
        .text_center()
        .text_color(theme::palette().text_subtle)
        .child(
            Icon::new(icon)
                .size_12()
                .text_color(theme::palette().text_muted.alpha(0.35)),
        )
        .child(
            div()
                .mt_4()
                .max_w(rems(36.))
                .text_size(px(17.))
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_color(theme::palette().text_muted)
                .child(title),
        )
        .when(!hint.is_empty(), |this| {
            this.child(
                div()
                    .mt_1p5()
                    .max_w(rems(22.5))
                    .text_size(px(13.5))
                    .child(hint),
            )
        })
}
