//! The boxes that content stands in.

use gpui::{Div, ElementId, IntoElement, Rems, Styled as _, div};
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
