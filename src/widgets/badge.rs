//! Small rounded labels.

use gpui::{
    Div, FontWeight, IntoElement, ParentElement as _, Rgba, SharedString, Styled as _,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{Icon, h_flex};

use crate::{assets::MdIcon, theme};

/// A small `rounded-full` label in `text` on `fill`, after its icon.
pub fn badge(label: impl Into<SharedString>, icon: Option<MdIcon>, fill: Rgba, text: Rgba) -> Div {
    h_flex()
        .gap_1()
        .px_2()
        .py_0p5()
        .rounded(theme::radius_pill())
        .bg(fill)
        .text_color(text)
        .text_size(rems(11. / theme::FONT_SIZE))
        .font_weight(FontWeight::EXTRA_BOLD)
        .when_some(icon, |this, icon| this.child(Icon::new(icon).size_3()))
        .child(label.into())
}

/// The Synced badge of a modpack with a Quadrant Sync record.
pub fn synced_badge(label: impl Into<SharedString>) -> impl IntoElement {
    let p = theme::palette();
    badge(
        label,
        Some(MdIcon::CloudDone),
        p.synced_badge_fill,
        p.synced_badge_text,
    )
}
