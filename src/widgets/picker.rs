//! One choice out of a list.

use gpui::{
    App, AppContext as _, Div, Entity, ParentElement as _, SharedString, Styled as _, Subscription,
    Window, div, rems,
};
use gpui_component::{
    IndexPath,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};

use crate::{i18n::t, theme};

/// A select option: what it reads as and the value it stands for.
#[derive(Clone, PartialEq)]
pub struct Choice<V> {
    pub title: SharedString,
    /// A string key to show instead of `title`, looked up as it is shown,
    /// so a fixed choice follows a language change.
    key: Option<&'static str>,
    /// A string key for what stands in brackets after it, looked up the same
    /// way.
    note: Option<&'static str>,
    pub value: V,
}

impl<V> Choice<V> {
    pub fn new(title: impl Into<SharedString>, value: V) -> Self {
        Self {
            title: title.into(),
            key: None,
            note: None,
            value,
        }
    }

    /// A choice labelled by the string `key`.
    pub fn translated(key: &'static str, value: V) -> Self {
        Self {
            title: SharedString::default(),
            key: Some(key),
            note: None,
            value,
        }
    }

    /// The choice with the string `note` in brackets after its title.
    pub fn noted(self, note: &'static str) -> Self {
        Self {
            note: Some(note),
            ..self
        }
    }
}

impl<V: Clone + PartialEq> SelectItem for Choice<V> {
    type Value = V;

    fn title(&self) -> SharedString {
        let title = self.key.map_or_else(|| self.title.clone(), t);
        match self.note {
            Some(note) => format!("{title} ({})", t(note)).into(),
            None => title,
        }
    }

    fn value(&self) -> &V {
        &self.value
    }
}

/// A setting's select: a pill at most `max-w-xs` wide over a list of choices.
pub struct Picker<V: Clone + PartialEq + 'static> {
    state: Entity<SelectState<SearchableVec<Choice<V>>>>,
    choices: Vec<Choice<V>>,
    /// The string key of what it says while nothing is picked.
    asks: Option<&'static str>,
    _picked: Subscription,
}

impl<V: Clone + PartialEq + 'static> Picker<V> {
    /// A picker showing `selected`, which calls `on_pick` with what the user
    /// picks.
    pub fn new(
        choices: Vec<Choice<V>>,
        selected: &V,
        on_pick: impl Fn(V, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        Self::build(choices, selected, false, on_pick, window, cx)
    }

    /// [`Self::new`] with a field to search a long list in.
    pub fn searchable(
        choices: Vec<Choice<V>>,
        selected: &V,
        on_pick: impl Fn(V, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        Self::build(choices, selected, true, on_pick, window, cx)
    }

    fn build(
        choices: Vec<Choice<V>>,
        selected: &V,
        searchable: bool,
        on_pick: impl Fn(V, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let row = choices.iter().position(|choice| choice.value == *selected);
        let row = row.map(|row| IndexPath::default().row(row));
        let items = SearchableVec::new(choices.clone());
        let state = cx.new(|cx| SelectState::new(items, row, window, cx).searchable(searchable));
        let _picked = cx.subscribe(&state, move |_, event, cx| {
            if let SelectEvent::Confirm(Some(value)) = event {
                on_pick(value.clone(), cx);
            }
        });
        Self {
            state,
            choices,
            asks: None,
            _picked,
        }
    }

    /// The picker with the string `key` in it while nothing is picked.
    pub fn asking(self, key: &'static str) -> Self {
        Self {
            asks: Some(key),
            ..self
        }
    }

    /// Shows `value`, which was chosen somewhere else.
    pub fn select(&self, value: &V, window: &mut Window, cx: &mut App) {
        if self.selected(cx) != Some(value) {
            self.state
                .update(cx, |state, cx| state.set_selected_value(value, window, cx));
        }
    }

    /// Lists `choices` from now on, with `selected` shown.
    pub fn offer(
        &mut self,
        choices: Vec<Choice<V>>,
        selected: &V,
        window: &mut Window,
        cx: &mut App,
    ) {
        if choices != self.choices {
            self.choices.clone_from(&choices);
            self.state.update(cx, |state, cx| {
                state.set_items(SearchableVec::new(choices), window, cx)
            });
        }
        self.select(selected, window, cx);
    }

    pub fn selected<'a>(&self, cx: &'a App) -> Option<&'a V> {
        self.state.read(cx).selected_value()
    }

    /// Has the next key press go to it.
    #[cfg(feature = "screenshot")]
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        gpui::Focusable::focus_handle(&self.state, cx).focus(window, cx);
    }

    pub fn field(&self) -> Div {
        let select = Select::new(&self.state);
        self.field_of(match self.asks {
            Some(key) => select.placeholder(t(key)),
            None => select,
        })
    }

    /// [`Self::field`] that says `asks` until something is chosen.
    pub fn field_asking(&self, asks: SharedString) -> Div {
        self.field_of(Select::new(&self.state).placeholder(asks))
    }

    fn field_of(&self, select: Select<SearchableVec<Choice<V>>>) -> Div {
        div().w_full().max_w(rems(20.)).child(
            theme::field(select.appearance(false))
                .h_10()
                .rounded(theme::radius_pill()),
        )
    }

    /// [`Self::field`] as low as a row of the settings.
    pub fn small_field(&self) -> Div {
        div().w_full().child(
            theme::field(Select::new(&self.state).appearance(false))
                .h_8()
                .text_sm()
                .rounded(theme::radius_pill()),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::InteractiveElement as _;

    use super::*;

    #[test]
    fn a_choice_reads_in_the_language_of_the_moment() {
        use crate::i18n::{Locale, tests::in_locale};

        let applied = Choice::new("Alpha", ()).noted("currentModpack");
        let title = |locale| in_locale(locale, || applied.title());
        assert_eq!(title(Locale::ENGLISH), "Alpha (Current modpack)");
        assert_eq!(title(Locale::named("tr")), "Alpha (Mevcut mod paketi)");
    }

    struct Page {
        picker: Picker<u8>,
        picked: Rc<RefCell<Vec<u8>>>,
    }

    impl gpui::Render for Page {
        fn render(
            &mut self,
            _: &mut Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            self.picker.field().debug_selector(|| "picker".into())
        }
    }

    fn choices(values: &[u8]) -> Vec<Choice<u8>> {
        values
            .iter()
            .map(|value| Choice::new(value.to_string(), *value))
            .collect()
    }

    #[gpui::test]
    fn a_picker_reports_only_what_the_user_picks(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = crate::test_app::open(dir.path(), cx, |window, cx| {
            let picked = Rc::new(RefCell::new(Vec::new()));
            let log = picked.clone();
            let on_pick = move |value, _: &mut App| log.borrow_mut().push(value);
            Page {
                picker: Picker::new(choices(&[1, 2, 3]), &2, on_pick, window, cx),
                picked,
            }
        });
        let shown = |cx: &mut gpui::VisualTestContext| {
            page.read_with(cx, |page, cx| page.picker.selected(cx).copied())
        };
        assert_eq!(shown(&mut cx), Some(2));

        page.update_in(&mut cx, |page, window, cx| {
            page.picker.select(&3, window, cx)
        });
        assert_eq!(shown(&mut cx), Some(3));

        page.update_in(&mut cx, |page, window, cx| {
            page.picker.offer(choices(&[0, 3, 4]), &3, window, cx)
        });
        assert_eq!(shown(&mut cx), Some(3), "it moved up in the list");

        page.update_in(&mut cx, |page, window, cx| {
            page.picker.offer(choices(&[4, 5]), &5, window, cx)
        });
        assert_eq!(shown(&mut cx), Some(5));
        assert!(page.read_with(&cx, |page, _| page.picked.borrow().is_empty()));

        let picker = cx.debug_bounds("picker").unwrap();
        cx.simulate_click(picker.center(), gpui::Modifiers::none());
        cx.simulate_keystrokes("up enter");
        assert_eq!(shown(&mut cx), Some(4));
        assert_eq!(page.read_with(&cx, |page, _| page.picked.take()), [4]);
    }
}
