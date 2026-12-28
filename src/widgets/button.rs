//! Every button the app draws.

use gpui::{
    App, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    Disableable as _, Icon,
    button::{Button, ButtonCustomVariant, ButtonRounded, ButtonVariants as _},
    h_flex,
};

use crate::{
    assets::MdIcon,
    theme::{self, Colors, Tone},
};

/// A fully rounded button in `colors`.
pub fn colored(id: impl Into<ElementId>, colors: Colors, cx: &App) -> Button {
    let hover_label = colors.hover_label;
    let variant = ButtonCustomVariant::new(cx)
        .color(colors.fill.into())
        .hover(colors.hover.into())
        .active(colors.hover.into())
        .foreground(colors.label.into())
        .hover_foreground(hover_label.into());
    Button::new(id)
        .custom(variant)
        .rounded(ButtonRounded::Size(theme::radius_pill()))
        // A custom variant has no label color of its own for a press.
        .active(move |style| style.text_color(hover_label))
        // A custom variant paints its resting color at 20% strength; the
        // explicit background restores the solid fill, and hover still wins.
        .bg(colors.fill)
}

/// For [`FluentBuilder::map`]: disables a button while `disabled`, in the
/// theme's color for that where it has one.
///
/// [`FluentBuilder::map`]: gpui::prelude::FluentBuilder::map
pub fn disabled_when(disabled: bool) -> impl FnOnce(Button) -> Button {
    move |button| {
        let fill = theme::palette().disabled;
        button
            .disabled(disabled)
            .when(disabled && fill.a > 0., |button| button.bg(fill))
    }
}

/// A fully rounded button in `tone`, for a caller that sizes and fills it.
pub fn filled(id: impl Into<ElementId>, tone: Tone, cx: &App) -> Button {
    colored(id, tone.colors(), cx)
}

/// [`filled_light`] as a disabled `Button` draws it: no hover, no press.
pub fn resting_light(id: impl Into<ElementId>, tone: Tone) -> Stateful<Div> {
    let colors = tone.colors();
    div()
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
        .bg(colors.fill)
        .text_color(colors.label)
}

/// [`filled`]'s pill as a plain element: laid out, colored and pressed as
/// the `Button` is, without what a grid of mod cards drawn every frame can
/// do without: a focus handle, made again each time the card is shown, and
/// the variant's colors worked out on every frame.
pub fn filled_light(id: impl Into<ElementId>, tone: Tone) -> Stateful<Div> {
    let Colors {
        hover, hover_label, ..
    } = tone.colors();
    resting_light(id, tone)
        .hover(move |this| this.bg(hover).text_color(hover_label))
        .active(move |this| this.bg(hover).text_color(hover_label))
        .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
            // As a `Button`: a press neither moves focus nor selects text.
            window.prevent_default();
            gpui_component::GlobalState::suppress_text_selection(cx);
        })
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

/// [`pill_button`] with a `text-sm` label, as on the Installed content page.
pub fn small_pill_button(
    id: impl Into<ElementId>,
    tone: Tone,
    label: impl Into<SharedString>,
    icon: Option<MdIcon>,
    cx: &App,
) -> Button {
    pill(id, tone, icon_last(label, icon).text_sm(), cx)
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

/// The Cancel button: a back arrow before the label.
pub fn cancel_button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let icon = Icon::new(MdIcon::ArrowBack).size_6();
    pill(id, Tone::Neutral, icon_first(icon, label).gap_1(), cx)
}

/// The Search button: sky-700, the search icon before the label.
pub fn search_button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let icon = Icon::new(MdIcon::Search).size(rems(1.125));
    pill(id, Tone::Search, icon_first(icon, label).text_sm(), cx).px_5()
}

/// How large a [`round_button`] is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Round {
    /// `w-8 h-8` around a `w-4` icon, as in the window controls.
    Window,
    /// `w-9 h-9` around a `w-5` icon, as the settings' UI scale steps.
    Step,
    /// `w-10 h-10` around a `w-5` icon, as over the installed content and before a
    /// pack's name.
    Toolbar,
}

/// A round icon button.
pub fn round_button(
    id: impl Into<ElementId>,
    tone: Tone,
    icon: MdIcon,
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
) -> Stateful<Div> {
    let Colors {
        fill,
        hover,
        label: label_color,
        hover_label,
    } = tone.colors();
    h_flex()
        .id(id)
        .w_full()
        .p_2()
        .gap_2()
        .rounded(theme::radius_card())
        .bg(fill)
        .hover(move |style| style.bg(hover).text_color(hover_label))
        .text_color(label_color)
        .cursor_pointer()
        .font_weight(FontWeight::EXTRA_BOLD)
        .child(div().flex_1().min_w_0().text_center().child(label.into()))
        .when_some(icon, |this, icon| {
            this.child(Icon::new(icon).flex_shrink_0().size_6())
        })
}
