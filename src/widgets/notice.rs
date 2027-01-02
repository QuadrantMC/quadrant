//! How the app says that something is wrong or worth knowing.
//!
//! The words are in the colors of any other text, and only the icon stands out.
//! Under a field they are a [`note`]. What is about a card, a panel or a dialog
//! is a strip across its edge, with the button that helps in it. Where a page or
//! a list couldn't be read at all, [`failed_state`] stands in its place.

use gpui::{
    AbsoluteLength, App, Div, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement,
    ParentElement as _, Rgba, SharedString, Styled as _, StyledText, div, rems,
};
use gpui_component::{Icon, h_flex, v_flex};

use super::{Button, empty_state, small_pill_button};
use crate::{
    assets::MdIcon,
    i18n::t,
    theme::{self, Tone},
};

/// What there is to know about a setting or a choice, under it.
pub fn hint(text: impl Into<SharedString>) -> Div {
    div()
        .max_w(rems(40.))
        .text_sm()
        .font_weight(FontWeight::NORMAL)
        .text_color(theme::palette().text_muted)
        .child(text.into())
}

/// A line about what is right above it. What follows its first sentence, often
/// what to do, stands back.
pub fn note(text: impl Into<SharedString>) -> Div {
    let text = text.into();
    let rest = first_sentence(&text)..text.len();
    let muted = HighlightStyle::color(theme::palette().text_muted.into());
    line(StyledText::new(text).with_highlights([(rest, muted)]))
}

/// A [`note`] with names in it that may look like the end of a sentence, as
/// "Vol. 2" does. None of it stands back.
pub fn note_of_names(text: impl Into<SharedString>) -> Div {
    line(StyledText::new(text.into()))
}

fn line(text: StyledText) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap_2p5()
        .text_left()
        .text_sm()
        .font_weight(FontWeight::NORMAL)
        .text_color(theme::palette().text)
        .child(
            div().flex_none().pt(rems(0.125)).child(
                Icon::new(MdIcon::Warning)
                    .size(rems(1.))
                    .text_color(theme::palette().warning_text),
            ),
        )
        .child(div().flex_1().min_w_0().child(text))
}

/// `note` with the button that helps at its end. The button moves below it
/// where both don't fit.
pub fn note_with(note: Div, button: Option<impl IntoElement>) -> Div {
    h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap_x_4()
        .gap_y_2()
        .child(note.flex_1().flex_basis(rems(14.)))
        .children(button)
}

/// The padding of a box, which a strip across its bottom reaches through, in
/// rems.
#[derive(Clone, Copy, Debug)]
pub struct Inside {
    pub left: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Inside {
    /// The same on all sides, as `p_4` is `1.`.
    pub const fn all(padding: f32) -> Self {
        Self {
            left: padding,
            right: padding,
            bottom: padding,
        }
    }
}

/// The corners that a strip shares with the box it is joined to.
#[derive(Clone, Copy, Debug)]
pub enum Joins {
    Top(AbsoluteLength),
    Bottom(AbsoluteLength),
    Neither,
}

/// What is behind a band that shares `joins` with a box. A corner is drawn no
/// rounder than half the height of its box, and one line is lower than that. So
/// this is as high as its corners need, and cut off where the band ends.
fn fill(color: Rgba, joins: Joins) -> Div {
    let height = |corners: AbsoluteLength| corners.to_pixels(theme::rem()) * 2.;
    let fill = div().absolute().left_0().right_0().h_full().bg(color);
    let fill = match joins {
        Joins::Top(corners) => fill.top_0().min_h(height(corners)).rounded_t(corners),
        Joins::Bottom(corners) => fill.bottom_0().min_h(height(corners)).rounded_b(corners),
        Joins::Neither => fill.top_0(),
    };
    div().absolute().inset_0().overflow_hidden().child(fill)
}

/// A slice of a panel with the corners of a card, for a list that draws its
/// panel item by item. The corners are the same however low the slice is, so a
/// [`strip`] in it fits them.
pub fn panel_slice(is_first: bool, is_last: bool) -> Div {
    let corners = theme::radius_card();
    let surface = theme::palette().surface;
    let slice = div().relative();
    match (is_first, is_last) {
        (true, true) => slice.min_h(corners * 2.).rounded(corners).bg(surface),
        (true, false) => slice.child(fill(surface, Joins::Top(corners.into()))),
        (false, true) => slice.child(fill(surface, Joins::Bottom(corners.into()))),
        (false, false) => slice.bg(surface),
    }
}

/// The band that `notes` stand on, if there are some. The caller lets it reach
/// the sides of what it joins; mostly that is [`strip_below`]'s work.
pub fn strip(notes: impl IntoIterator<Item = Div>, joins: Joins) -> Option<Div> {
    let mut notes = notes.into_iter().peekable();
    notes.peek()?;
    let band = v_flex()
        .relative()
        .flex_none()
        .py_3()
        .gap_2p5()
        .child(fill(theme::strip(), joins))
        .children(notes);
    Some(band)
}

/// `notes` across the bottom of the box they are the last child of, which has
/// `corners`.
pub fn strip_below(
    notes: impl IntoIterator<Item = Div>,
    inside: Inside,
    corners: impl Into<AbsoluteLength>,
) -> Option<Div> {
    let strip = strip(notes, Joins::Bottom(corners.into()))?
        .ml(rems(-inside.left))
        .mr(rems(-inside.right))
        .mb(rems(-inside.bottom))
        .pl(rems(inside.left))
        .pr(rems(inside.right));
    Some(strip)
}

/// `notes` across the top of the box they are the first child of, which has
/// `padding` in rems, and `corners`.
pub fn strip_above(
    notes: impl IntoIterator<Item = Div>,
    padding: f32,
    corners: impl Into<AbsoluteLength>,
) -> Option<Div> {
    let strip = strip(notes, Joins::Top(corners.into()))?
        .mx(rems(-padding))
        .mt(rems(-padding))
        .px(rems(padding));
    Some(strip)
}

/// Why what should be here couldn't be read. The caller adds the button that
/// tries again.
pub fn failed_state(error: &str) -> Div {
    let (title, hint) = error.split_at(first_sentence(error));
    let title = title.trim_end().trim_end_matches('.').to_string();
    empty_state(
        MdIcon::Warning,
        title.into(),
        hint.trim().to_string().into(),
    )
}

/// The button of a [`failed_state`].
pub fn try_again(id: &'static str, cx: &App) -> Button {
    let icon = Some(MdIcon::Refresh);
    small_pill_button(id, Tone::Control, t("tryAgain"), icon, cx).debug_selector(move || id.into())
}

/// Where the first sentence of `text` ends, with the space after it.
fn first_sentence(text: &str) -> usize {
    text.find(". ").map_or(text.len(), |stop| stop + 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_stop_before_more_words_ends_the_first_sentence() {
        for (text, first) in [
            ("It failed. Try again.", "It failed. "),
            ("It failed.", "It failed."),
            ("Pick 1.6 or later", "Pick 1.6 or later"),
            ("Не вдалося. Спробуйте ще раз.", "Не вдалося. "),
            ("", ""),
        ] {
            assert_eq!(&text[..first_sentence(text)], first);
        }
    }

    #[test]
    fn nothing_to_say_draws_no_strip() {
        assert!(strip([], Joins::Neither).is_none());
        assert!(strip([note("It failed.")], Joins::Neither).is_some());
    }
}
