//! How the app says that something is wrong or worth knowing.
//!
//! The words are in the colors of any other text, and only the icon stands out.
//! Under a field they are a [`note`]. What is about a card, a panel or a dialog
//! is a strip across its edge, with the button that helps in it. Where a page or
//! a list couldn't be read at all, [`failed_state`] stands in its place.

use gpui::{
    AbsoluteLength, Div, FontWeight, HighlightStyle, IntoElement, ParentElement as _, SharedString,
    Styled as _, StyledText, div, rems,
};
use gpui_component::{Icon, h_flex, v_flex};

use super::empty_state;
use crate::{assets::MdIcon, theme};

/// A line about what is right above it. What follows its first sentence, often
/// what to do, stands back.
pub fn note(text: impl Into<SharedString>) -> Div {
    let text = text.into();
    let rest = first_sentence(&text)..text.len();
    let muted = HighlightStyle::color(theme::palette().text_muted.into());
    let text = StyledText::new(text).with_highlights([(rest, muted)]);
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

/// A [`note`] with the button that helps at its end. The button moves below it
/// where both don't fit.
pub fn note_with(text: impl Into<SharedString>, button: Option<impl IntoElement>) -> Div {
    h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap_x_4()
        .gap_y_2()
        .child(note(text).flex_1().flex_basis(rems(14.)))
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

/// The band that `notes` stand on, if there are some. The caller gives it the
/// sides and corners of what it joins; mostly that is [`strip_below`]'s work.
pub fn strip(notes: impl IntoIterator<Item = Div>) -> Option<Div> {
    let mut notes = notes.into_iter().peekable();
    notes.peek()?;
    let band = v_flex().py_3().gap_2p5().bg(theme::strip()).children(notes);
    Some(band)
}

/// `notes` across the bottom of the box they are the last child of, which has
/// `corners`.
pub fn strip_below(
    notes: impl IntoIterator<Item = Div>,
    inside: Inside,
    corners: impl Into<AbsoluteLength> + Clone,
) -> Option<Div> {
    let strip = strip(notes)?
        .ml(rems(-inside.left))
        .mr(rems(-inside.right))
        .mb(rems(-inside.bottom))
        .pl(rems(inside.left))
        .pr(rems(inside.right))
        .rounded_b(corners);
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
        assert!(strip([]).is_none());
        assert!(strip([note("It failed.")]).is_some());
    }
}
