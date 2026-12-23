//! The boxes that content and warnings stand in.

use gpui::{
    Div, FontWeight, IntoElement, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, rems,
};

use gpui_component::Icon;

use crate::{assets::MdIcon, theme};

/// A `rounded-[28px]` slate-800 panel, as the filters, results and install
/// panels are drawn.
pub fn panel() -> Div {
    div()
        .rounded(theme::PANEL_RADIUS)
        .bg(theme::palette().surface)
}

/// The desktop app's `MdExpandMore` beside a heading that folds, pointing up
/// when `turned`.
pub fn fold_arrow(turned: bool) -> Icon {
    Icon::new(MdIcon::ExpandMore).when(turned, |icon| {
        icon.rotate(gpui::radians(std::f32::consts::PI))
    })
}

/// The amber note the desktop app uses for "already installed" and the
/// source lock.
pub fn warning_note(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .px_3()
        .py_2()
        .rounded_2xl()
        .border_1()
        .border_color(theme::palette().warning_border)
        .bg(theme::palette().warning_fill)
        .text_color(theme::palette().warning_text)
        .text_size(rems(11.5 / theme::FONT_SIZE))
        .child(text.into())
}

/// A failure the page keeps on screen, like the Account page's sign-in error.
pub fn warning_box(text: impl Into<SharedString>) -> impl IntoElement {
    let p = theme::palette();
    div()
        .w_full()
        .p_4()
        .rounded(theme::radius_card())
        .border_1()
        .border_color(p.warning_box_border)
        .bg(p.warning_box_fill)
        .text_color(p.warning_box_text)
        .font_weight(FontWeight::BOLD)
        .child(text.into())
}
