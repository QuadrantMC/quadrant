//! Small rounded labels.

use gpui::{
    Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Rgba, SharedString,
    Styled as _, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{Icon, h_flex};

use crate::{assets::MdIcon, theme};

/// A small `rounded-full` label in `text` on `fill`, after its icon.
pub fn badge(label: impl Into<SharedString>, icon: Option<MdIcon>, fill: Rgba, text: Rgba) -> Div {
    h_flex()
        .gap_1()
        .px_2()
        .py_0p5()
        .rounded_full()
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

/// A pill showing the open page's title, top left of the title bar.
pub fn title_pill(title: impl Into<SharedString>) -> impl IntoElement {
    div()
        .id("page-title")
        .min_w_0()
        .px_4()
        .py_1p5()
        .rounded_full()
        .bg(theme::palette().control)
        .text_lg()
        .font_weight(FontWeight::EXTRA_BOLD)
        .truncate()
        .child(title.into())
}
