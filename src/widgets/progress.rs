//! What shows that something is under way.

use gpui::{
    BoxShadow, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Styled as _, div, hsla, prelude::FluentBuilder as _, px, rems, svg,
};

use crate::{
    assets::{PROGRESS_ARC, SPINNER_ARC},
    motion, theme,
};

/// A blue bar labelled with its percent, both of which run up to a new one.
pub fn progress_bar(id: impl Into<ElementId>, percent: i32) -> impl IntoElement {
    let percent = percent.clamp(0, 100);
    let p = theme::palette();
    let fill = if percent == 0 { p.surface } else { p.primary };
    let bar = div()
        .relative()
        .w_full()
        .min_h(rems(1.1))
        .rounded(theme::radius_pill())
        .bg(p.control)
        .overflow_hidden();
    motion::gliding(bar, id, percent as f32 / 100., move |bar, share| {
        let share = share.clamp(0., 1.);
        // The label stands in the middle, which the fill reaches at half.
        let label = if share < 0.5 { p.text } else { p.on_primary };
        bar.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(gpui::relative(share))
                .rounded(theme::radius_pill())
                .bg(fill)
                .debug_selector(|| "filled".into()),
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
                .child(format!("{:.0}%", share * 100.)),
        )
    })
}

/// The large spinner, for a page or panel that loads: a `border-8` slate-900
/// ring with a slate-700 top, `p-16` inside (150.4px across), turning. It fades
/// in as it mounts, and lifts 5px with a `shadow-2xl` under the pointer.
pub fn circular_progress(id: impl Into<ElementId>) -> impl IntoElement {
    let spinner = motion::lively("lift", |heat, _, _| {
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
            .text_color(theme::palette().control);
        let lifted = div()
            .relative()
            .top(px(-5. * heat.hover))
            .rounded_full()
            .when(heat.hover > 0., |this| {
                let color = hsla(0., 0., 0., 0.25 * heat.hover);
                let shadow = BoxShadow::new(px(0.), px(25.), color);
                this.shadow(vec![shadow.blur_radius(px(50.)).spread_radius(px(-12.))])
            })
            .child(ring)
            .child(motion::turning_slowly(arc));
        div().child(lifted)
    });
    motion::entering(div().flex_none().child(spinner), id, motion::FADE)
}

/// The small spinner, as beside "Loading mods…": a `size-6` slate-600
/// `border-2` ring whose emerald-400 top turns.
pub fn spinner() -> impl IntoElement {
    let arc = svg()
        .path(SPINNER_ARC)
        .absolute()
        .top(px(-2.))
        .left(px(-2.))
        .size_6()
        .text_color(theme::palette().spinner_arc);
    div()
        .relative()
        .size_6()
        .flex_shrink_0()
        .rounded_full()
        .border_2()
        .border_color(theme::palette().spinner_ring)
        .child(motion::turning_quickly(arc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_app::{at_rest, change, frame, stage};

    #[gpui::test]
    fn a_bar_runs_up_to_a_new_percent(cx: &mut gpui::TestAppContext) {
        let (view, cx) = stage(cx, 20, |percent, _, _| {
            let bar = progress_bar("bar", *percent);
            div().w(px(200.)).child(bar).into_any_element()
        });
        let filled = |cx: &mut gpui::VisualTestContext| {
            f32::from(cx.debug_bounds("filled").unwrap().size.width)
        };
        assert_eq!(filled(cx), 40.);
        let moment = std::time::Duration::from_millis(50);
        assert!(!frame(cx, moment));
        change(&view, cx, |percent| *percent = 80);
        assert!(frame(cx, moment));
        assert!(filled(cx) > 40. && filled(cx) < 160., "{}", filled(cx));
        at_rest(cx);
        assert_eq!(filled(cx), 160.);
    }
}
