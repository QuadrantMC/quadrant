//! What stands over a page, a dialog or a part of one.

use gpui::{Div, ParentElement as _, SharedString, Styled as _, div};

use crate::{i18n, theme};

/// A heading in the theme's heading font and case. When that font lacks a
/// letter of it, all of it is in the text font, so that no single letter
/// stands out.
pub fn heading(text: impl Into<SharedString>) -> Div {
    let fonts = theme::look().fonts;
    let mut text = text.into();
    if fonts.uppercase {
        text = i18n::uppercase(&text);
    }
    let set = if fonts.heading.covers(&text) {
        fonts.heading
    } else {
        fonts.text
    };
    div().font_family(set.family()).child(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fonts,
        theme::{Fonts, Look, tests::in_look},
    };

    #[test]
    fn a_heading_font_draws_only_what_it_has_every_letter_of() {
        let family = |text: &'static str| heading(text).style().text.font_family.clone();
        assert_eq!(family("Settings"), Some("Inter".into()));

        let set = |name: &str| {
            let file = (name.to_string(), fonts::bundled(name).unwrap());
            fonts::set(vec![file]).unwrap()
        };
        let brought = Fonts {
            text: set("QuadrantNotoSans-Regular.ttf"),
            heading: set("QuadrantTiny5-Regular.ttf"),
            uppercase: true,
        };
        let look = Look {
            fonts: brought,
            ..Look::QUADRANT
        };
        in_look(look, || {
            assert_eq!(
                family("Її Ğüzel pack"),
                Some(brought.heading.family().into())
            );
            assert_eq!(family("Fabric 日本"), Some(brought.text.family().into()));
        });
    }
}
