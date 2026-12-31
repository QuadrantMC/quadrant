//! What is either on or off.

use gpui::{
    App, ClickEvent, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Rems, Rgba, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled, Transformation, Window,
    accesskit::{Role, Toggled},
    div,
    prelude::FluentBuilder as _,
    px, rems, size,
};
use gpui_component::{Icon, h_flex};

use crate::{
    assets::MdIcon,
    motion,
    theme::{self, Colors, mix},
};

use super::{Glow, glow};

/// An on/off switch: an `h-8 w-16` slate-700 track that turns emerald-800 when
/// on, with a `size-8` slate-300 thumb that slides across.
pub fn setting_switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    switch(id, on, [4., 2.], 0.)
}

/// A [`setting_switch`] for a row of the settings, its thumb inside the track.
pub fn small_switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    switch(id, on, [2.25, 1.25], 0.125)
}

/// A switch this wide and tall in rems, with its thumb `inset` from the edges.
fn switch(
    id: impl Into<ElementId>,
    on: bool,
    [width, height]: [f32; 2],
    inset: f32,
) -> Stateful<Div> {
    let p = theme::palette();
    div()
        .id(id)
        .flex_shrink_0()
        .h(rems(height))
        .w(rems(width))
        .cursor_pointer()
        .child(motion::lively("track", move |heat, _, _| {
            let track = div().size_full().rounded(theme::radius_pill());
            motion::gliding(track, "on", f32::from(on), move |track, on| {
                // The thumb stays in its track however far a theme bounces.
                let on = on.clamp(0., 1.);
                let rest = mix(p.control, p.switch_on, on);
                let hover = mix(p.control_hover, p.switch_on_hover, on);
                track.bg(mix(rest, hover, heat.hover)).p(rems(inset)).child(
                    div()
                        .size(rems(height - 2. * inset))
                        .rounded(theme::radius_pill())
                        .bg(p.text_soft)
                        .debug_selector(|| "thumb".into())
                        .ml(rems((width - height) * on)),
                )
            })
        }))
}

/// A checkbox before what the caller adds. Its `on_click` is for a press on any
/// of it, and for Space.
pub fn tick_row(id: impl Into<ElementId>, label: SharedString, state: Toggled) -> Glow {
    let p = theme::palette();
    let row = h_flex()
        .id(id)
        .role(Role::CheckBox)
        .aria_label(label)
        .aria_toggled(state)
        .tab_index(0)
        .focus_visible(|row| row.bg(p.control))
        .w_full()
        .flex_shrink_0()
        .gap_3()
        .px_2()
        .py_2()
        .rounded(theme::radius(0.5))
        .cursor_pointer()
        // A press doesn't move the focus, which would scroll the list.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default());
    let colors = Colors::new(p.control.alpha(0.), p.control, p.text);
    glow(row, colors).child(match state {
        Toggled::Mixed => some_checked().into_any_element(),
        _ => checkbox("tick", state == Toggled::True).into_any_element(),
    })
}

/// The checkbox of several of which not all are checked.
fn some_checked() -> Div {
    let p = theme::palette();
    div()
        .flex_shrink_0()
        .size_5()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3. * theme::look().corners))
        .bg(p.positive)
        .child(div().w_2p5().h_0p5().bg(p.on_positive))
}

/// A `w-5 h-5` checkbox, emerald-600 when checked.
pub fn checkbox(id: impl Into<ElementId>, checked: bool) -> Stateful<Div> {
    let p = theme::palette();
    let square = div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3. * theme::look().corners));
    let square = motion::gliding(square, "checked", f32::from(checked), |square, checked| {
        square
            // Light in every theme while it isn't checked.
            .bg(mix(p.on_accent, p.positive, checked))
            .when(checked < 1., |this| {
                this.border_1()
                    .border_color(mix(p.text_muted, p.positive, checked))
            })
            .children(tick(checked, rems(1.), p.on_positive))
    });
    div()
        .id(id)
        .flex_shrink_0()
        .size_5()
        .cursor_pointer()
        .child(square)
}

/// One choice of several, a ring with a dot in it while it is `chosen`. A
/// screen reader reads `label`, since what it chooses is beside it.
pub fn radio(
    id: impl Into<ElementId>,
    chosen: bool,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let p = theme::palette();
    div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_toggled(if chosen {
            Toggled::True
        } else {
            Toggled::False
        })
        .flex_shrink_0()
        .size_5()
        .rounded_full()
        .cursor_pointer()
        .when(!chosen, |this| {
            this.tab_index(0)
                .focus_visible(|this| this.bg(p.control_hover))
        })
        .child(ring(chosen))
}

/// One choice of several under each other, with a [`radio`] before its `label`
/// and what it means under that. `press` is for a press on any of it.
pub fn radio_row(
    id: impl Into<SharedString>,
    chosen: bool,
    label: SharedString,
    hint: Option<SharedString>,
    press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Glow {
    let p = theme::palette();
    let id = id.into();
    let selector = id.to_string();
    let row = h_flex()
        .id(id)
        .debug_selector(move || selector)
        .role(Role::RadioButton)
        .aria_label(label.clone())
        .aria_toggled(chosen.into())
        .tab_index(0)
        .focus_visible(|row| row.bg(p.control))
        .w_full()
        .flex_shrink_0()
        .gap_3()
        .px_2()
        .py_2()
        .rounded(theme::radius(0.5))
        .cursor_pointer()
        .on_click(press);
    let hint = hint.map(|hint| div().text_color(p.text_muted).child(hint));
    glow(row, Colors::new(p.control.alpha(0.), p.control, p.text))
        .child(div().flex_none().size_5().child(ring(chosen)))
        .child(
            div()
                .min_w_0()
                .text_sm()
                .child(div().font_weight(FontWeight::BOLD).child(label))
                .children(hint),
        )
}

/// The ring of a choice, with a dot in it while it is `chosen`.
fn ring(chosen: bool) -> impl IntoElement {
    let p = theme::palette();
    let ring = div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_2();
    motion::gliding(ring, "chosen", f32::from(chosen), |ring, chosen| {
        let dot = rems(0.625 * chosen.clamp(0., 1.));
        ring.border_color(mix(p.text_muted, p.positive, chosen))
            .child(div().size(dot).rounded_full().bg(p.positive))
    })
}

/// The tick of a checkbox that is `checked` so far, growing as it fades in.
pub fn tick(checked: f32, length: Rems, color: Rgba) -> Option<Icon> {
    let grown = 0.6 + 0.4 * checked;
    (checked > 0.).then(|| {
        Icon::new(MdIcon::Check)
            .size(length)
            .text_color(color)
            .opacity(checked.min(1.))
            .transform(Transformation::scale(size(grown, grown)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_app::{at_rest, change, frame, stage};

    #[gpui::test]
    fn a_switch_slides_and_a_check_grows_only_as_they_change(cx: &mut gpui::TestAppContext) {
        let (view, cx) = stage(cx, true, |on, _, _| {
            // Away from the pointer, which is at the window's corner.
            div()
                .pl(px(100.))
                .child(setting_switch("switch", *on))
                .child(checkbox("check", *on))
                .into_any_element()
        });
        let thumb = |cx: &mut gpui::VisualTestContext| {
            f32::from(cx.debug_bounds("thumb").unwrap().origin.x) - 100.
        };
        assert_eq!(thumb(cx), 32., "on from the start");
        let moment = std::time::Duration::from_millis(50);
        assert!(!frame(cx, moment));
        change(&view, cx, |on| *on = false);
        assert!(frame(cx, moment));
        assert!(thumb(cx) > 0. && thumb(cx) < 32., "{}", thumb(cx));
        at_rest(cx);
        assert_eq!(thumb(cx), 0.);
        assert!(!frame(cx, moment));
    }

    #[test]
    fn a_tick_is_there_as_soon_as_it_grows() {
        let color = theme::palette().on_positive;
        assert!(tick(0., rems(1.), color).is_none());
        assert!(tick(0.1, rems(1.), color).is_some());
    }
}
