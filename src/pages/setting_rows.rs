//! What the Settings page is made of: compact rows with a line between them,
//! each a setting's name with its control at the end of the line. How a game
//! starts is drawn with them too where the settings say it.

use gpui::{
    AnyElement, App, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    accesskit::{Role, Toggled},
    div,
    prelude::FluentBuilder as _,
    px, rems,
};
use gpui_component::{h_flex, tooltip::Tooltip, v_flex};

use crate::{
    assets::MdIcon,
    theme::{self, Tone},
    widgets::{self, Button, Picker, Round},
};

/// How wide a picker or a slider is, so that they line up.
const CONTROL: f32 = 13.;

/// A setting as it is drawn, and the words it is found by.
pub struct Row {
    words: String,
    pub element: AnyElement,
}

impl Row {
    pub fn new(words: impl IntoIterator<Item = SharedString>, element: impl IntoElement) -> Self {
        let words: Vec<_> = words.into_iter().collect();
        Self {
            words: words.join(" ").to_lowercase(),
            element: element.into_any_element(),
        }
    }

    /// Found by `words` too, which its name doesn't have.
    pub fn also(mut self, words: impl IntoIterator<Item = SharedString>) -> Self {
        for word in words {
            self.words.push(' ');
            self.words.push_str(&word.to_lowercase());
        }
        self
    }

    pub fn is_found(&self, query: &Query) -> bool {
        query.is_in(&self.words)
    }
}

/// What the user looks for: words that all have to be there, in any order.
pub struct Query(Vec<String>);

impl Query {
    pub fn new(text: &str) -> Self {
        let words = text.to_lowercase();
        Self(words.split_whitespace().map(ToString::to_string).collect())
    }

    /// Whether nothing is looked for, which everything has.
    #[cfg(feature = "launcher")]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the lowercase `text` has all of it.
    pub fn is_in(&self, text: &str) -> bool {
        self.0.iter().all(|word| text.contains(word))
    }
}

/// `rows` under each other with a line between them.
pub fn stack(rows: impl IntoIterator<Item = AnyElement>) -> Div {
    let line = theme::palette().control.opacity(0.7);
    let rows = rows.into_iter().enumerate().map(|(place, row)| {
        div()
            .w_full()
            .when(place > 0, |this| this.border_t_1().border_color(line))
            .child(row)
    });
    v_flex().w_full().children(rows)
}

/// A setting: its `label`, what there is to know of it, and at the end of the
/// line the `control`, which moves below the words where both don't fit.
pub fn row(label: SharedString, hint: Option<Div>, control: impl IntoElement) -> Div {
    let words = h_flex()
        .flex_1()
        .flex_basis(rems(10.))
        .min_w_0()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .child(div().max_w_full().child(label))
        .children(hint);
    h_flex()
        .w_full()
        .min_h_10()
        .py_1()
        .flex_wrap()
        .gap_x_4()
        .gap_y_1()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .child(words)
        .child(control)
}

/// What there is to know about a setting, beside its name or under it.
pub fn hint(text: impl Into<SharedString>) -> Div {
    div()
        .max_w_full()
        .text_xs()
        .font_weight(FontWeight::NORMAL)
        .text_color(theme::palette().text_muted)
        .child(text.into())
}

/// What a row has below itself while it is about more than one choice.
pub fn below() -> Div {
    v_flex().w_full().gap_4().pt_1().pb_4().text_sm()
}

/// `control` as wide as a picker is.
pub fn wide(control: impl IntoElement) -> Div {
    div()
        .flex_none()
        .w(rems(CONTROL))
        .max_w_full()
        .child(control)
}

/// `picker` as a row's control, called `name` in the tests.
pub fn picker<V: Clone + PartialEq>(name: &'static str, picker: &Picker<V>) -> Div {
    wide(picker.small_field().debug_selector(move || name.into()))
}

/// A row's switch, called `name` in the tests. A screen reader reads `label`.
pub fn switch(name: impl Into<SharedString>, label: SharedString, on: bool) -> Stateful<Div> {
    ringed(name, label, on, widgets::small_switch("track", on))
}

/// `track` as a switch that the keyboard reaches.
pub fn ringed(
    name: impl Into<SharedString>,
    label: SharedString,
    on: bool,
    track: impl IntoElement,
) -> Stateful<Div> {
    let name = name.into();
    // What shows the focus is around the switch, which stays at the edge.
    let ring = px(3.);
    div()
        .id(name.clone())
        .debug_selector(move || name.to_string())
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(Toggled::from(on))
        .flex_none()
        .p(ring)
        .m(-ring)
        .rounded(theme::radius_pill())
        .tab_index(0)
        .focus_visible(|this| this.bg(theme::palette().primary))
        .child(track)
}

pub fn button(
    id: impl Into<gpui::ElementId>,
    tone: Tone,
    label: impl Into<SharedString>,
    cx: &App,
) -> Button {
    widgets::small_pill_button(id, tone, label, None, cx)
        .h_8()
        .px(rems(0.875))
        .font_weight(FontWeight::SEMIBOLD)
}

/// A row's button that is only an icon. `label` says what it does.
pub fn icon_button(id: &'static str, icon: MdIcon, label: SharedString, cx: &App) -> Button {
    widgets::round_button(id, Tone::Control, icon, Round::Window, cx)
        .debug_selector(move || id.into())
        .accessibility_label(label.clone())
        .tooltip(label)
}

/// A folder and the `buttons` that change it. Of a long one the end shows, and
/// all of it under the pointer.
pub fn folder(
    id: &'static str,
    path: SharedString,
    buttons: impl IntoIterator<Item = Button>,
) -> Div {
    let whole = path.clone();
    let path = div()
        .id(id)
        .min_w_0()
        .max_w(rems(20.))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis_start()
        .font_weight(FontWeight::NORMAL)
        .text_color(theme::palette().text_soft)
        .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx))
        .child(path);
    h_flex()
        .min_w_0()
        .max_w_full()
        .gap_2()
        .child(path)
        .children(buttons)
}

/// A row that folds more of itself out below, or back in.
#[cfg(feature = "launcher")]
pub fn fold(
    id: &'static str,
    title: SharedString,
    hint: SharedString,
    is_open: bool,
) -> widgets::Glow {
    let p = theme::palette();
    let row = h_flex()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Button)
        .aria_label(title.clone())
        .aria_expanded(is_open)
        .tab_index(0)
        .focus_visible(|row| row.bg(p.control))
        // The words line up with those of the other rows.
        .mx(rems(-0.75))
        .px_3()
        .my_0p5()
        .rounded(theme::radius_tile())
        .cursor_pointer();
    let arrow = widgets::fold_arrow("fold", is_open, rems(1.25));
    let hint = (!hint.is_empty()).then(|| self::hint(hint));
    widgets::glow(
        row,
        theme::Colors::new(p.control.alpha(0.), p.control, p.text),
    )
    .child(self::row(title, hint, div().flex_none().child(arrow)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_is_found_by_any_of_its_words() {
        let row = Row::new(["Color theme".into(), "Colors".into()], div());
        let finds = |text| row.is_found(&Query::new(text));
        assert!(finds("") && finds("  ") && finds("THEME") && finds("theme col"));
        assert!(!finds("theme font"));
    }

    #[test]
    fn ukrainian_capitals_are_found_too() {
        let row = Row::new(["Мова".into()], div());
        assert!(row.is_found(&Query::new("МОВ")));
    }
}
