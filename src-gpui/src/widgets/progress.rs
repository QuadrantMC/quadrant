//! What shows that something is under way.

use gpui::{
    Animation, AnimationExt as _, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Styled as _, Transformation, div, px, rems, svg,
};

use crate::{
    assets::{PROGRESS_ARC, SPINNER_ARC},
    motion, theme,
};

/// The desktop app's `LinearProgress`: a blue bar labelled with its percent.
pub fn progress_bar(percent: i32) -> impl IntoElement {
    let percent = percent.clamp(0, 100);
    let p = theme::palette();
    let (fill, label) = if percent == 0 {
        (p.surface, p.text)
    } else {
        (p.primary, p.on_accent)
    };
    div()
        .relative()
        .w_full()
        .min_h(rems(1.1))
        .rounded_full()
        .bg(p.control)
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(gpui::relative(percent as f32 / 100.))
                .rounded_full()
                .bg(fill),
        )
        .child(
            div()
                .relative()
                .w_full()
                .p_0p5()
                .text_color(label)
                .text_xs()
                .line_height(rems(0.85))
                .font_weight(FontWeight::MEDIUM)
                .text_center()
                .whitespace_nowrap()
                .child(format!("{percent}%")),
        )
}

/// `CircularProgress.tsx`, the desktop app's only spinner: a `border-8`
/// slate-900 ring with a slate-700 top, `p-16` inside (150.4px across),
/// turning as [`motion::SPIN`] says. It slides in from 100px right as it
/// mounts and lifts 5px, with a `shadow-2xl`, under the pointer.
pub fn circular_progress(id: impl Into<ElementId>) -> impl IntoElement {
    let id = id.into();
    // `border-8` on each side of `p-16`: px around rems.
    let size = px(8. * 2.) + rems(2. * 4.).to_pixels(theme::rem());
    let ring = div()
        .size(size)
        .rounded_full()
        .border_8()
        .border_color(theme::palette().page);
    let arc = svg()
        .path(PROGRESS_ARC)
        .absolute()
        .top_0()
        .left_0()
        .size(size)
        .text_color(theme::palette().control)
        .with_animation(
            (id.clone(), "spin"),
            Animation::new(motion::SPIN).repeat(),
            |arc, progress| {
                arc.with_transformation(Transformation::rotate(gpui::radians(
                    motion::spin_degrees(progress).to_radians(),
                )))
            },
        );
    div()
        .id(id.clone())
        .relative()
        .flex_none()
        .rounded_full()
        .hover(|this| this.top(px(-5.)).shadow_2xl())
        .child(ring)
        .child(arc)
        .with_animation(
            (id, "slide"),
            Animation::new(motion::SPINNER_SLIDE),
            |this, progress| this.left(motion::SPINNER_SLIDE_FROM * (1. - progress)),
        )
}

/// `SharedModpackView`'s loading spinner: a `size-6` slate-600 `border-2`
/// ring whose emerald-400 top turns under Tailwind's `animate-spin`.
pub fn spinner(id: impl Into<ElementId>) -> impl IntoElement {
    div()
        .relative()
        .size_6()
        .flex_shrink_0()
        .rounded_full()
        .border_2()
        .border_color(theme::palette().spinner_ring)
        .child(
            svg()
                .path(SPINNER_ARC)
                .absolute()
                .top(px(-2.))
                .left(px(-2.))
                .size_6()
                .text_color(theme::palette().spinner_arc)
                .with_animation(
                    id,
                    Animation::new(motion::QUICK_SPIN).repeat(),
                    |arc, turn| {
                        arc.with_transformation(Transformation::rotate(gpui::radians(
                            turn * std::f32::consts::TAU,
                        )))
                    },
                ),
        )
}
