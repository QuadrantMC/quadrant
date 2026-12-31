//! What the parts of the page are drawn with.

use gpui::{
    Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, accesskit::Role, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    h_flex,
    input::{Input, InputState},
    v_flex,
};

use crate::{
    i18n::t,
    theme::{self, Colors},
    widgets::{self, Glow},
};

/// A card with a heading, on which one part of an instance stands.
pub fn section(title: SharedString) -> Div {
    v_flex()
        .w_full()
        .p_5()
        .gap_4()
        .rounded(theme::radius_card())
        .map(theme::card)
        .bg(theme::palette().surface)
        .child(
            widgets::heading(title)
                .text_lg()
                .font_weight(FontWeight::EXTRA_BOLD),
        )
}

pub fn hint(text: impl Into<SharedString>) -> Div {
    div()
        .max_w(rems(40.))
        .text_sm()
        .font_weight(FontWeight::NORMAL)
        .text_color(theme::palette().text_muted)
        .child(text.into())
}

pub fn problem(text: impl Into<SharedString>) -> Div {
    hint(text).text_color(theme::palette().text_danger)
}

/// `control` under its bold label.
pub fn field(label: SharedString, control: impl IntoElement) -> Div {
    v_flex()
        .min_w_0()
        .gap_2()
        .child(div().font_weight(FontWeight::BOLD).child(label))
        .child(control)
}

/// Two fields beside each other, each as wide as a picker may be.
pub fn columns() -> Div {
    div()
        .grid()
        .grid_cols(2)
        .items_start()
        .gap_4()
        .max_w(rems(41.))
}

/// A text field, called `name` in the tests.
pub fn text(name: &'static str, label: SharedString, state: &Entity<InputState>) -> Div {
    div()
        .debug_selector(move || name.into())
        .child(theme::field(
            Input::new(state)
                .aria_label(label)
                .appearance(false)
                .h_10()
                .rounded(theme::radius_pill()),
        ))
}

/// [`text`] under its label, the locale's `label`.
pub fn text_field(name: &'static str, label: &str, state: &Entity<InputState>) -> Div {
    let label = t(label);
    field(label.clone(), text(name, label, state))
}

/// The card that folds a part of the Settings page out, or back in.
pub fn fold(id: &'static str, title: SharedString, hint: SharedString, is_open: bool) -> Glow {
    let p = theme::palette();
    let label = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(div().font_weight(FontWeight::BOLD).child(title.clone()))
        .child(self::hint(hint));
    let card = h_flex()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Button)
        .aria_label(title)
        .aria_expanded(is_open)
        .tab_index(0)
        .focus_visible(|card| card.bg(p.control))
        .w_full()
        .gap_4()
        .p_5()
        .rounded(theme::radius_card())
        .cursor_pointer();
    widgets::glow(card, Colors::new(p.surface, p.control, p.text))
        .child(label)
        .child(widgets::fold_arrow("fold", is_open, rems(1.5)))
}

/// A `switch` beside its label.
pub fn switch_row(switch: impl IntoElement, label: SharedString) -> Div {
    h_flex().gap_3().child(switch).child(
        div()
            .flex_1()
            .min_w_0()
            .font_weight(FontWeight::BOLD)
            .child(label),
    )
}
