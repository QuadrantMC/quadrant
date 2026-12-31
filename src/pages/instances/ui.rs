//! What the parts of an entry that are about its game are drawn with, and how
//! they say when it was played.

use chrono::{DateTime, Local, Utc};
use gpui::{
    AnyElement, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, accesskit::Role, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    h_flex,
    input::{Input, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};

use crate::{
    i18n::{t, t_count, t_with},
    theme::{self, Colors},
    widgets::{self, Glow},
};

/// The `cards` of a tab, which scroll together.
pub fn cards(name: &'static str, cards: impl IntoIterator<Item = AnyElement>) -> impl IntoElement {
    // As far from the edges as a modpack's mods, which are a tab too.
    let cards = v_flex()
        .debug_selector(move || name.into())
        .pt_4()
        .pl_6()
        .pr_8()
        .pb_6()
        .gap_4()
        .children(cards);
    div().relative().size_full().child(
        div()
            .id(name)
            .size_full()
            .overflow_y_scrollbar()
            .child(cards),
    )
}

pub fn card() -> Div {
    v_flex()
        .w_full()
        .p_5()
        .gap_4()
        .rounded(theme::radius_card())
        .map(theme::card)
        .bg(theme::palette().surface)
}

/// A card with a heading, on which one part of an instance stands.
pub fn section(title: SharedString) -> Div {
    card().child(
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

/// A note no wider than a [`hint`].
pub fn problem(text: impl Into<SharedString>) -> Div {
    widgets::note(text).max_w(rems(40.))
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

/// The card that folds a part of a page out, or back in.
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

/// When the instance was played, in days, since the hour hardly matters.
pub fn last_played(at: Option<DateTime<Utc>>) -> SharedString {
    let Some(at) = at else {
        return t("neverPlayed");
    };
    let day = at.with_timezone(&Local).date_naive();
    match (Local::now().date_naive() - day).num_days() {
        ..=0 => t("playedToday"),
        1 => t("playedYesterday"),
        days @ 2..=30 => t_count("playedDaysAgo", days as usize, &[]),
        _ => t_with("playedOn", &[("date", &day.format("%Y-%m-%d").to_string())]),
    }
}

/// "12 h 5 min" of play, or nothing before the first minute.
pub fn time_played(seconds: u64) -> Option<SharedString> {
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    let (hours_text, minutes_text) = (hours.to_string(), minutes.to_string());
    let values = [
        ("hours", hours_text.as_str()),
        ("minutes", minutes_text.as_str()),
    ];
    match (hours, minutes) {
        (0, 0) => None,
        (0, _) => Some(t_with("timePlayedMinutes", &values)),
        _ => Some(t_with("timePlayed", &values)),
    }
}
