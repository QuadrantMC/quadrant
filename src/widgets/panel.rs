//! The boxes that content and warnings stand in.

use gpui::{
    Div, ElementId, FontWeight, IntoElement, ParentElement as _, Rems, SharedString, Styled as _,
    div, rems,
};

use gpui_component::Icon;

use crate::{assets::MdIcon, motion, theme};

/// A `rounded-[28px]` slate-800 panel, as the filters, results and install
/// panels are drawn.
pub fn panel() -> Div {
    div()
        .rounded(theme::radius_panel())
        .bg(theme::palette().surface)
}

/// The arrow beside a heading that folds, in the color of the text around it.
/// It turns to point up when `turned`.
pub fn fold_arrow(id: impl Into<ElementId>, turned: bool, size: Rems) -> impl IntoElement {
    motion::gliding(
        Icon::new(MdIcon::ExpandMore).size(size),
        id,
        f32::from(turned),
        |icon, turned| icon.rotate(gpui::radians(turned * std::f32::consts::PI)),
    )
}

/// An amber note, as for "already installed" and the source lock.
pub fn warning_note(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .px_3()
        .py_2()
        .rounded(theme::radius_tile())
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
