//! Every button the app draws, and what else is clicked.
//!
//! [`Button`] is what takes focus. [`glow`] does the same for the colors of any
//! other box, and [`filled_light`] makes a button of one, for the grids that
//! are drawn on every frame. Both blend between their two [`Colors`] as the
//! pointer comes and goes, so a caller never adds a `hover` or a `bg` of its
//! own. Pressed they darken, and what is on them moves down a little: not the
//! box itself, or a click on its first pixels would miss it.
//!
//! In a theme with a bevel a button is raised (`theme::raise`), and sinks
//! while it is pressed or its menu is open. The rail's buttons are [`colored`]
//! only and bring their own edges, as rows and cards do.

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, InteractiveElement, Interactivity,
    IntoElement, ParentElement, RenderOnce, Rgba, SharedString, Stateful,
    StatefulInteractiveElement, StyleRefinement, Styled, Window, div, prelude::FluentBuilder as _,
    px, rems,
};
use gpui_component::{
    Disableable, Icon, Selectable,
    button::{self, ButtonCustomVariant, ButtonRounded, ButtonVariants as _},
    h_flex,
    tooltip::Tooltip,
};

#[cfg(feature = "launcher")]
use gpui::accesskit::Role;

use crate::{
    assets::MdIcon,
    i18n::t,
    motion::{Heat, lively_while, lowered},
    theme::{self, Colors, Tone, mix},
};

/// gpui-component's button in the app's colors.
#[derive(IntoElement)]
pub struct Button {
    base: button::Button,
    variant: ButtonCustomVariant,
    colors: Colors,
    raised: bool,
    disabled: bool,
    loading: bool,
    children: Vec<AnyElement>,
}

impl Button {
    pub fn on_click(
        mut self,
        press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.base = self.base.on_click(press);
        self
    }

    /// Where Tab reaches it. The one of `InteractiveElement` would be
    /// overwritten when the button is drawn.
    pub fn tab_index(mut self, index: isize) -> Self {
        self.base = self.base.tab_index(index);
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.base = self.base.tooltip(text);
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.base = self.base.accessibility_label(label);
        self
    }

    /// Tells a screen reader that the button switches something, and whether
    /// that is on.
    #[cfg(feature = "launcher")]
    pub fn toggled(mut self, on: bool) -> Self {
        self.base = self.base.toggled(on);
        self
    }

    /// One of several tabs for a screen reader, which is told whether it is the
    /// `picked` one.
    #[cfg(feature = "launcher")]
    pub fn tab(mut self, picked: bool) -> Self {
        self.base = self.base.role(Role::Tab).aria_selected(picked);
        self
    }

    /// Has the button keep the focus under `focus`, also where it is drawn in
    /// another view than before.
    #[cfg(feature = "launcher")]
    pub fn keep_focus(mut self, focus: &gpui::FocusHandle) -> Self {
        self.base = self.base.track_focus(focus);
        self
    }

    /// `icon` before what is on the button.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.children.insert(0, icon.into_any_element());
        self
    }

    /// Shows a spinner before what is on the button and takes no press.
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self.base = self.base.loading(loading);
        self
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl Disableable for Button {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self.base = self.base.disabled(disabled);
        self
    }
}

impl Selectable for Button {
    fn selected(mut self, selected: bool) -> Self {
        self.base = self.base.selected(selected);
        self
    }

    fn is_selected(&self) -> bool {
        self.base.is_selected()
    }

    fn open(mut self, open: bool) -> Self {
        self.base = self.base.open(open);
        self
    }

    fn is_open(&self) -> bool {
        self.base.is_open()
    }
}

impl RenderOnce for Button {
    fn render(mut self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let id = self.base.interactivity().element_id.clone().unwrap();
        let awake = !self.disabled && !self.loading;
        lively_while(id, awake, move |mut heat, _, _| {
            if self.is_open() && theme::look().bevel > 0. {
                heat.press = 1.;
            }
            let Paint { fill, face, label } = Paint::at(heat, self.colors);
            // It has a hover of its own, which would win over the blend. Its
            // color at rest would be at 20% strength; the `bg` stands for it.
            let variant = self
                .variant
                .hover(face.into())
                .active(face.into())
                .foreground(label.into());
            self.base
                .custom(variant)
                .bg(face)
                .when(self.raised, |base| theme::raise(base, fill, heat.press))
                // Disabled, it has gpui-component's color for that.
                .when(!self.disabled, |base| base.text_color(label))
                .children(pressed_down(self.children, heat))
        })
    }
}

/// What something clicked is painted in.
struct Paint {
    /// Before a press darkens it.
    fill: Rgba,
    face: Rgba,
    label: Rgba,
}

impl Paint {
    fn at(heat: Heat, colors: Colors) -> Self {
        let fill = mix(colors.fill, colors.hover, heat.hover);
        Self {
            fill,
            face: theme::pressed(fill, heat.press),
            label: mix(colors.label, colors.hover_label, heat.hover),
        }
    }
}

/// What is on something, lower while that is pressed.
fn pressed_down(children: Vec<AnyElement>, heat: Heat) -> Vec<AnyElement> {
    if heat.press == 0. {
        return children;
    }
    let by = px(theme::look().bevel.max(1.) * heat.press);
    let lower = |child| lowered(child, by).into_any_element();
    children.into_iter().map(lower).collect()
}

/// A box that is clicked, in colors that blend.
#[derive(IntoElement)]
pub struct Glow {
    base: Stateful<Div>,
    colors: Colors,
    raised: bool,
    still: bool,
    holds_buttons: bool,
    children: Vec<AnyElement>,
}

/// `element` in `colors`, which blend as the pointer comes and goes. Give it
/// its children afterwards: only those move when it is pressed.
pub fn glow(element: Stateful<Div>, colors: impl Into<Colors>) -> Glow {
    Glow {
        base: element,
        colors: colors.into(),
        raised: false,
        still: false,
        holds_buttons: false,
        children: Vec::new(),
    }
}

impl Glow {
    /// With a button's edges and lip, in a theme that has them.
    pub fn raised(self) -> Self {
        Self {
            raised: true,
            ..self
        }
    }

    /// While `still` it leaves the pointer alone, as what is disabled.
    pub fn still(self, still: bool) -> Self {
        Self { still, ..self }
    }

    /// Doesn't show a press, which may be one on a button in it.
    pub fn around_buttons(self) -> Self {
        Self {
            holds_buttons: true,
            ..self
        }
    }
}

impl Styled for Glow {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for Glow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl InteractiveElement for Glow {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Glow {}

impl RenderOnce for Glow {
    fn render(mut self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let id = self.base.interactivity().element_id.clone().unwrap();
        lively_while(id, !self.still, move |mut heat, _, _| {
            if self.holds_buttons {
                heat.press = 0.;
            }
            let Paint { fill, face, label } = Paint::at(heat, self.colors);
            self.base
                .bg(face)
                .text_color(label)
                .when(self.raised, |base| theme::raise(base, fill, heat.press))
                .children(pressed_down(self.children, heat))
        })
    }
}

/// A fully rounded button in `colors`, flat in every theme.
pub fn colored(id: impl Into<ElementId>, colors: Colors, cx: &App) -> Button {
    Button {
        base: button::Button::new(id).rounded(ButtonRounded::Size(theme::radius_pill())),
        variant: ButtonCustomVariant::new(cx),
        colors,
        raised: false,
        disabled: false,
        loading: false,
        children: Vec::new(),
    }
}

/// For [`FluentBuilder::map`]: disables a button while `disabled`, in the
/// theme's color for that where it has one.
///
/// [`FluentBuilder::map`]: gpui::prelude::FluentBuilder::map
pub fn disabled_when(disabled: bool) -> impl FnOnce(Button) -> Button {
    move |mut button| {
        let fill = theme::palette().disabled;
        if disabled && fill.a > 0. {
            button.colors.fill = fill;
        }
        button.disabled(disabled)
    }
}

/// A fully rounded button in a [`Tone`] or other colors, for a caller that
/// sizes and fills it.
pub fn filled(id: impl Into<ElementId>, colors: impl Into<Colors>, cx: &App) -> Button {
    Button {
        raised: true,
        ..colored(id, colors.into(), cx)
    }
}

/// [`filled`]'s pill as a plain element: laid out, colored and pressed as
/// the `Button` is, without what a grid of mod cards drawn every frame can
/// do without: a focus handle, made again each time the card is shown, and
/// the variant's colors worked out on every frame. While `still` it is as a
/// disabled `Button`; give it no click then.
pub fn filled_light(id: impl Into<ElementId>, colors: impl Into<Colors>, still: bool) -> Glow {
    let button = div()
        .id(id)
        .role(gpui::accesskit::Role::Button)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .cursor_default()
        .whitespace_nowrap()
        .line_height(gpui::relative(1.25))
        .rounded(theme::radius_pill())
        .when(!still, |this| {
            this.on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                // As a `Button`: a press neither moves focus nor selects text.
                window.prevent_default();
                gpui_component::GlobalState::suppress_text_selection(cx);
            })
        });
    glow(button, colors).raised().still(still)
}

/// The app's `h-10` extrabold pill around `label`.
fn pill(id: impl Into<ElementId>, tone: Tone, label: impl IntoElement, cx: &App) -> Button {
    filled(id, tone, cx)
        .h_10()
        .px_4()
        .font_weight(FontWeight::EXTRA_BOLD)
        .child(label)
}

/// What a button says: its label, then its icon.
fn icon_last(label: impl Into<SharedString>, icon: Option<MdIcon>) -> Div {
    h_flex()
        .gap_2()
        .child(label.into())
        .when_some(icon, |this, icon| this.child(Icon::new(icon).size_5()))
}

/// What a button says: its icon, in the size it has, then its label.
fn icon_first(icon: Icon, label: impl Into<SharedString>) -> Div {
    h_flex().gap_2().child(icon).child(label.into())
}

/// An `h-10` extrabold pill with the label first and the icon after it, as
/// every action on a modpack card is drawn.
pub fn pill_button(
    id: impl Into<ElementId>,
    tone: Tone,
    label: impl Into<SharedString>,
    icon: Option<MdIcon>,
    cx: &App,
) -> Button {
    pill(id, tone, icon_last(label, icon), cx)
}

/// [`pill_button`] with a `text-sm` label, as in the bar over a list.
pub fn small_pill_button(
    id: impl Into<ElementId>,
    tone: Tone,
    label: impl Into<SharedString>,
    icon: Option<MdIcon>,
    cx: &App,
) -> Button {
    pill(id, tone, icon_last(label, icon).text_sm(), cx)
}

/// A button at the end of a dialog, less tall than those of a page.
pub fn dialog_button(
    id: impl Into<ElementId>,
    tone: Tone,
    label: impl Into<SharedString>,
    cx: &App,
) -> Button {
    pill(id, tone, icon_last(label, None).text_sm(), cx)
        .h(rems(2.25))
        .font_weight(FontWeight::BOLD)
}

/// [`small_pill_button`] with the icon before the label, as on the mod
/// install panel.
pub fn wide_button(
    id: impl Into<ElementId>,
    tone: Tone,
    label: impl Into<SharedString>,
    icon: MdIcon,
    cx: &App,
) -> Button {
    let icon = Icon::new(icon).size_5();
    pill(id, tone, icon_first(icon, label).text_sm(), cx)
}

/// The Cancel button of a page, which leads back: an arrow says so. A dialog's
/// is a [`dialog_button`] without one.
pub fn cancel_button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let icon = Icon::new(MdIcon::ArrowBack).size_6();
    pill(id, Tone::Neutral, icon_first(icon, label).gap_1(), cx)
}

/// The Search button: sky-700, the search icon before the label.
pub fn search_button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let icon = Icon::new(MdIcon::Search).size(rems(1.125));
    pill(id, Tone::Search, icon_first(icon, label).text_sm(), cx).px_5()
}

/// The cross at the end of a search field that empties it, for as long as
/// something is in it.
pub fn clear_search(id: &'static str) -> Glow {
    let p = theme::palette();
    let colors = Colors {
        hover_label: p.text_bright,
        ..Colors::new(p.control_hover.alpha(0.), p.control_hover, p.text_muted)
    };
    let cross = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size_7()
        .rounded(theme::radius_pill())
        .cursor_pointer()
        .tooltip(|window, cx| Tooltip::new(t("clearSearch")).build(window, cx))
        .child(Icon::new(MdIcon::Close).size_4());
    glow(cross, colors)
}

/// How large a [`round_button`] is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Round {
    /// `w-8 h-8` around a `w-4` icon, as in the window controls.
    Window,
    /// `w-9 h-9` around a `w-5` icon, as on a game's recordings.
    Step,
    /// `w-10 h-10` around a `w-5` icon, as over the installed content and before a
    /// pack's name.
    Toolbar,
}

/// A round icon button.
pub fn round_button(
    id: impl Into<ElementId>,
    tone: Tone,
    icon: impl Into<Icon>,
    size: Round,
    cx: &App,
) -> Button {
    let (button, icon) = (filled(id, tone, cx), Icon::new(icon));
    match size {
        Round::Window => button.size_8().child(icon.size_4()),
        Round::Step => button.size_9().child(icon.size_5()),
        Round::Toolbar => button.size_10().child(icon.size_5()),
    }
}

/// A button in the notifications panel: `p-2` extrabold, the label first and a
/// small icon after it.
pub fn panel_button(
    id: impl Into<ElementId>,
    tone: Tone,
    label: impl Into<SharedString>,
    icon: MdIcon,
    cx: &App,
) -> Button {
    filled(id, tone, cx)
        .p_2()
        .font_weight(FontWeight::EXTRA_BOLD)
        .child(
            h_flex()
                .justify_center()
                .child(label.into())
                .child(Icon::new(icon).size_4().mx_2()),
        )
}

/// A full-width button whose label wraps, like the Account page's terms of
/// service notice. gpui-component's `Button` keeps its label on one line.
pub fn block_button(
    id: impl Into<ElementId>,
    tone: Tone,
    label: impl Into<SharedString>,
    icon: Option<MdIcon>,
) -> Glow {
    let button = h_flex()
        .id(id)
        .w_full()
        .p_2()
        .gap_2()
        .rounded(theme::radius_card())
        .cursor_pointer()
        .font_weight(FontWeight::EXTRA_BOLD);
    glow(button, tone)
        .raised()
        .child(div().flex_1().min_w_0().text_center().child(label.into()))
        .when_some(icon, |this, icon| {
            this.child(Icon::new(icon).flex_shrink_0().size_6())
        })
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc, time::Duration};

    use gpui::{
        Bounds, KeyUpEvent, Keystroke, Modifiers, MouseButton, Pixels, TestAppContext,
        VisualTestContext, point,
    };

    use super::*;
    use crate::{
        test_app::{View, at_rest, change, frame, stage},
        theme::{Look, tests::in_look},
    };

    const MS: Duration = Duration::from_millis(1);

    const BLACK: Rgba = Rgba {
        r: 0.,
        g: 0.,
        b: 0.,
        a: 1.,
    };
    const WHITE: Rgba = Rgba {
        r: 1.,
        g: 1.,
        b: 1.,
        a: 1.,
    };

    /// A label that notes the color it is drawn in.
    #[derive(IntoElement)]
    struct Label(Rc<Cell<f32>>);

    impl RenderOnce for Label {
        fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
            self.0.set(window.text_style().color.l);
            div().size_4().debug_selector(|| "label".into())
        }
    }

    #[derive(Default)]
    struct Shown {
        light: bool,
        disabled: bool,
        loading: bool,
        /// How light the label is.
        label: Rc<Cell<f32>>,
        clicks: Rc<Cell<usize>>,
    }

    /// A black button whose label turns from black to white, away from the
    /// window's corner, where the pointer is.
    fn button(cx: &mut TestAppContext, light: bool) -> (View<Shown>, &mut VisualTestContext) {
        cx.update(gpui_component::init);
        let shown = Shown {
            light,
            ..Shown::default()
        };
        let (view, cx) = stage(cx, shown, |shown, _, cx| {
            let colors = Colors {
                hover_label: WHITE,
                ..Colors::new(BLACK, BLACK, BLACK)
            };
            let clicks = shown.clicks.clone();
            let press = move |_: &ClickEvent, _: &mut Window, _: &mut App| {
                clicks.set(clicks.get() + 1);
            };
            let label = Label(shown.label.clone());
            let button = if shown.light {
                filled_light("button", colors, shown.disabled)
                    .size_10()
                    .debug_selector(|| "button".into())
                    .child(label)
                    .on_click(press)
                    .into_any_element()
            } else {
                filled("button", colors, cx)
                    .size_10()
                    .debug_selector(|| "button".into())
                    .disabled(shown.disabled)
                    .loading(shown.loading)
                    .child(label)
                    .on_click(press)
                    .into_any_element()
            };
            div().p(px(100.)).child(button).into_any_element()
        });
        at_rest(cx);
        (view, cx)
    }

    fn bounds(cx: &mut VisualTestContext, name: &'static str) -> Bounds<Pixels> {
        cx.debug_bounds(name).expect(name)
    }

    fn label(view: &View<Shown>, cx: &VisualTestContext) -> f32 {
        view.read_with(cx, |view, _| view.state.label.get())
    }

    fn clicks(view: &View<Shown>, cx: &VisualTestContext) -> usize {
        view.read_with(cx, |view, _| view.state.clicks.get())
    }

    #[gpui::test]
    fn a_button_blends_under_the_pointer_and_lowers_its_label(cx: &mut TestAppContext) {
        for light in [false, true] {
            let mut own = cx.new_app();
            let (view, cx) = button(&mut own, light);
            let (box_at, label_at) = (bounds(cx, "button"), bounds(cx, "label"));
            assert_eq!(label_at.center(), box_at.center());
            assert_eq!(label(&view, cx), 0.);
            assert!(!frame(cx, MS));

            let pointer = box_at.center();
            cx.simulate_mouse_move(pointer, None, Modifiers::default());
            assert!(frame(cx, 30 * MS));
            let midway = label(&view, cx);
            assert!(midway > 0. && midway < 1., "{midway}");
            at_rest(cx);
            assert_eq!(label(&view, cx), 1.);
            assert_eq!(bounds(cx, "label"), label_at);

            cx.simulate_mouse_down(pointer, MouseButton::Left, Modifiers::default());
            assert!(frame(cx, 10 * MS));
            let midway = bounds(cx, "label").origin.y - label_at.origin.y;
            assert!(midway > px(0.) && midway < px(1.), "{midway}");
            at_rest(cx);
            assert_eq!(
                bounds(cx, "label").origin,
                label_at.origin + point(px(0.), px(1.))
            );
            assert_eq!(bounds(cx, "button"), box_at);

            cx.simulate_mouse_up(pointer, MouseButton::Left, Modifiers::default());
            assert_eq!(clicks(&view, cx), 1);
            cx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
            at_rest(cx);
            assert_eq!((label(&view, cx), bounds(cx, "label")), (0., label_at));
            assert!(!frame(cx, MS), "nothing asks for frames");
        }
    }

    #[gpui::test]
    fn a_long_press_on_a_buttons_first_pixels_is_a_click(cx: &mut TestAppContext) {
        for light in [false, true] {
            let mut own = cx.new_app();
            let (view, cx) = button(&mut own, light);
            let corner = bounds(cx, "button").origin + point(px(20.), px(0.5));
            cx.simulate_mouse_move(corner, None, Modifiers::default());
            cx.simulate_mouse_down(corner, MouseButton::Left, Modifiers::default());
            at_rest(cx);
            cx.simulate_mouse_up(corner, MouseButton::Left, Modifiers::default());
            assert_eq!(clicks(&view, cx), 1);
        }
    }

    #[gpui::test]
    fn a_button_that_is_disabled_or_at_work_cools_and_takes_no_press(cx: &mut TestAppContext) {
        let changes: [fn(&mut Shown, bool); 2] = [
            |shown, on| shown.disabled = on,
            |shown, on| shown.loading = on,
        ];
        for still in changes {
            let mut own = cx.new_app();
            let (view, cx) = button(&mut own, false);
            let at = bounds(cx, "button").center();
            cx.simulate_mouse_move(at, None, Modifiers::default());
            at_rest(cx);
            change(&view, cx, |shown| still(shown, true));
            assert!(frame(cx, 30 * MS));
            let midway = label(&view, cx);
            assert!(midway < 1., "{midway}");
            // The spinner of one at work never rests.
            assert!(frame(cx, 1000 * MS));
            // Disabled, it had the color for that at once.
            assert!(label(&view, cx) <= midway);
            let label_at = bounds(cx, "label");
            cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            frame(cx, 1000 * MS);
            assert_eq!(bounds(cx, "label"), label_at);
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            assert_eq!(clicks(&view, cx), 0);

            // Usable again, it is as warm as the pointer on it makes it.
            change(&view, cx, |shown| still(shown, false));
            at_rest(cx);
            assert_eq!(label(&view, cx), 1.);
        }
    }

    #[gpui::test]
    fn a_button_is_reached_and_pressed_with_the_keyboard(cx: &mut TestAppContext) {
        let (view, cx) = button(cx, false);
        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
        for key in ["enter", "space"] {
            cx.simulate_keystrokes(key);
            let keystroke = Keystroke::parse(key).unwrap();
            cx.simulate_event(KeyUpEvent { keystroke });
        }
        assert_eq!(clicks(&view, cx), 2);
    }

    #[gpui::test]
    fn a_bevel_centers_the_label_on_the_face(cx: &mut TestAppContext) {
        let look = Look {
            bevel: 2.,
            ..Look::QUADRANT
        };
        in_look(look, || {
            for light in [false, true] {
                let mut own = cx.new_app();
                let (_, cx) = button(&mut own, light);
                let above = bounds(cx, "button").center() - bounds(cx, "label").center();
                assert_eq!(above, point(px(0.), px(3.)), "on a lip of 6 px");
            }
        });
    }
}
