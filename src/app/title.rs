//! The pill at the top left that says which page is open. A new title comes
//! into it from the side its page does, and the line some themes have under it
//! is drawn anew.

use gpui::{
    App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _, px, relative,
};

use crate::{
    motion::{PART, Ramp},
    route::Route,
    theme, widgets,
};

/// Where a title is from: its page, and whether that opened something of its
/// own, as a modpack. What is further down the rail or further in is later.
pub type Place = (Route, bool);

pub struct Title {
    text: SharedString,
    place: Place,
    from_above: bool,
    shown: Ramp,
}

impl Title {
    pub fn new(place: Place) -> Self {
        Self {
            text: SharedString::default(),
            place,
            from_above: false,
            shown: Ramp::default(),
        }
    }

    /// The pill, saying `text` for what is open at `place`.
    pub fn render(
        &mut self,
        text: SharedString,
        place: Place,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        if text != self.text {
            self.from_above = place < self.place;
            self.shown = Ramp::default();
            self.text = text;
        }
        self.place = place;
        let play = PART.from_above_if(self.from_above);
        let share = self.shown.toward(true, play, window, cx);
        let p = theme::palette();
        let text = widgets::heading(self.text.clone())
            .debug_selector(|| "page-title".into())
            .text_lg()
            .font_weight(FontWeight::EXTRA_BOLD)
            .truncate();
        div()
            .id("page-title")
            .relative()
            .min_w_0()
            .px_4()
            .py_1p5()
            .rounded(theme::radius_pill())
            .overflow_hidden()
            .bg(p.title_fill)
            .child(play.at(share).apply(text))
            .when(p.title_line.a > 0., |this| {
                this.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left(relative(0.5))
                        .ml(px(-10. * share))
                        .w(px(20. * share))
                        .h(px(3.))
                        .bg(p.title_line),
                )
            })
    }
}
