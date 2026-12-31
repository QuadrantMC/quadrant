//! The variables in the game's environment, one to a row.

use gpui::{
    Context, Div, Entity, InteractiveElement as _, ParentElement as _, Styled as _, Subscription,
    Window, prelude::FluentBuilder as _,
};
use gpui_component::{h_flex, input::InputState, v_flex};
use quadrant_core::models::EnvVar;

use super::{OptionsForm, input, show};
use crate::{
    assets::MdIcon,
    i18n::t,
    instances::Group,
    pages::instances::ui,
    theme::Tone,
    widgets::{self, Round},
};

struct Row {
    id: usize,
    name: Entity<InputState>,
    value: Entity<InputState>,
    _events: [Subscription; 2],
}

impl Row {
    fn read(&self, cx: &Context<OptionsForm>) -> EnvVar {
        EnvVar {
            name: self.name.read(cx).value().trim().to_string(),
            value: self.value.read(cx).value().to_string(),
        }
    }
}

#[derive(Default)]
pub struct Rows {
    rows: Vec<Row>,
    /// How many rows there ever were, which names the next one.
    made: usize,
}

impl OptionsForm {
    pub(super) fn fill_environment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let env = self.own.env.clone().unwrap_or_default();
        self.environment.rows.clear();
        for variable in env {
            self.add_variable(&variable, window, cx);
        }
    }

    fn add_variable(&mut self, variable: &EnvVar, window: &mut Window, cx: &mut Context<Self>) {
        let (name, name_events) = input(Self::environment_edited, window, cx);
        let (value, value_events) = input(Self::environment_edited, window, cx);
        show(&name, &variable.name, window, cx);
        show(&value, &variable.value, window, cx);
        self.environment.made += 1;
        self.environment.rows.push(Row {
            id: self.environment.made,
            name,
            value,
            _events: [name_events, value_events],
        });
    }

    /// Saves the rows that can be used. The others wait to be finished.
    fn environment_edited(&mut self, cx: &mut Context<Self>) {
        if !self.has_own(Group::Environment) {
            return;
        }
        let rows = self.environment.rows.iter().map(|row| row.read(cx));
        let env: Vec<_> = rows.filter(EnvVar::is_usable).collect();
        self.change(Group::Environment, |options| options.env = Some(env), cx);
    }

    pub(super) fn render_environment(&self, cx: &mut Context<Self>) -> Div {
        let rows = self
            .environment
            .rows
            .iter()
            .enumerate()
            .map(|(place, row)| {
                let id = row.id;
                let remove = widgets::round_button(
                    ("remove-variable", id),
                    Tone::DestructiveControl,
                    MdIcon::Close,
                    Round::Toolbar,
                    cx,
                )
                .debug_selector(move || format!("remove-variable-{place}"))
                .accessibility_label(t("removeVariable"))
                .tooltip(t("removeVariable"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.environment.rows.retain(|row| row.id != id);
                    this.environment_edited(cx);
                    cx.notify();
                }));
                let read = row.read(cx);
                let is_wrong =
                    !read.is_usable() && !(read.name.is_empty() && read.value.is_empty());
                // The first row is what the tests write to.
                let (name, value) = match place {
                    0 => ("variable-name", "variable-value"),
                    _ => ("variable-name-more", "variable-value-more"),
                };
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                ui::text(name, t("variableName"), &row.name)
                                    .flex_1()
                                    .min_w_0(),
                            )
                            .child("=")
                            .child(
                                ui::text(value, t("variableValue"), &row.value)
                                    .flex_1()
                                    .min_w_0(),
                            )
                            .child(remove),
                    )
                    .when(is_wrong, |this| this.child(ui::problem(t("variableWrong"))))
            });
        let rows: Vec<_> = rows.collect();
        let add = widgets::small_pill_button(
            "add-variable",
            Tone::Control,
            t("addVariable"),
            Some(MdIcon::Add),
            cx,
        )
        .debug_selector(|| "add-variable".into())
        .on_click(cx.listener(|this, _, window, cx| {
            let empty = EnvVar {
                name: String::new(),
                value: String::new(),
            };
            this.add_variable(&empty, window, cx);
            if let Some(row) = this.environment.rows.last() {
                row.name.update(cx, |name, cx| name.focus(window, cx));
            }
            cx.notify();
        }));
        v_flex()
            .gap_3()
            .child(widgets::hint(t("environmentHint")))
            .children(rows)
            .child(h_flex().child(add))
    }
}
