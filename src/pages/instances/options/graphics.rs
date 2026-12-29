//! Zink, and what has to be said about it.

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div,
};
use gpui_component::v_flex;
use quadrant_core::{
    launcher::{
        graphics::{ZinkProblem, zink_problem},
        platform::Platform,
    },
    models::GraphicsChoice,
};

use super::OptionsForm;
use crate::{backend::Backend, i18n::t, instances::Group, pages::instances::ui, widgets};

pub struct Zink {
    is_on: bool,
    /// Why it can't work on this computer, once that was looked at.
    problem: Option<ZinkProblem>,
}

impl Zink {
    pub fn new(cx: &mut Context<OptionsForm>) -> Self {
        let problem =
            Backend::global(cx).run(cx, |_| async { Ok(zink_problem(Platform::current())) });
        cx.spawn(async move |form, cx| {
            if let Ok(problem) = problem.await {
                let _ = form.update(cx, |form, cx| {
                    form.graphics.problem = problem;
                    cx.notify();
                });
            }
        })
        .detach();
        Self {
            is_on: false,
            problem: None,
        }
    }
}

impl OptionsForm {
    pub(super) fn fill_graphics(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) {
        self.graphics.is_on = self.own.graphics == Some(GraphicsChoice::Zink);
    }

    pub(super) fn render_graphics(&self, cx: &mut Context<Self>) -> Div {
        let is_on = self.graphics.is_on;
        let choice = if is_on {
            GraphicsChoice::Default
        } else {
            GraphicsChoice::Zink
        };
        let switch = widgets::setting_switch("zink", is_on)
            .debug_selector(|| "zink".into())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.graphics.is_on = !is_on;
                this.change(
                    Group::Graphics,
                    |options| options.graphics = Some(choice),
                    cx,
                );
            }));
        let problem = self.graphics.problem.as_ref().map(|problem| {
            let text = t(match problem {
                ZinkProblem::System => "zinkNotOnMac",
                ZinkProblem::Processor => "zinkNotOnArm",
                ZinkProblem::NoVulkan => "zinkNoVulkan",
                ZinkProblem::NoMesa => "zinkNoMesa",
            });
            div()
                .debug_selector(|| "zink-problem".into())
                .child(widgets::warning_note(text))
        });
        v_flex()
            .gap_4()
            .child(ui::switch_row(switch, t("useZink")))
            .children(problem)
    }
}

/// What Zink is, also for who follows the settings.
pub fn explanation() -> Div {
    v_flex()
        .gap_2()
        .child(ui::hint(t("zinkText")))
        .child(ui::hint(t("zinkWhen")))
        .child(ui::hint(t("zinkNewMinecraft")))
}
