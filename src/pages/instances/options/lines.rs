//! Arguments and commands, which are typed as on a command line.

use gpui::{Context, Div, Entity, ParentElement as _, Styled as _, Subscription, Window};
use gpui_component::{input::InputState, v_flex};
use quadrant_core::launcher::options::{InstanceOptions, split_arguments};

use super::{OptionsForm, input, show};
use crate::{i18n::t, instances::Group, pages::instances::ui};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Line {
    JvmArgs,
    GameArgs,
    Wrapper,
    PreLaunch,
    PostExit,
}

impl Line {
    const ALL: [Self; 5] = [
        Self::JvmArgs,
        Self::GameArgs,
        Self::Wrapper,
        Self::PreLaunch,
        Self::PostExit,
    ];

    fn group(self) -> Group {
        match self {
            Self::JvmArgs | Self::GameArgs => Group::Arguments,
            Self::Wrapper | Self::PreLaunch | Self::PostExit => Group::Commands,
        }
    }

    fn of(self, options: &mut InstanceOptions) -> &mut Option<String> {
        match self {
            Self::JvmArgs => &mut options.jvm_args,
            Self::GameArgs => &mut options.game_args,
            Self::Wrapper => &mut options.wrapper,
            Self::PreLaunch => &mut options.pre_launch,
            Self::PostExit => &mut options.post_exit,
        }
    }

    /// Its label, whose hint is called after it.
    fn label(self) -> &'static str {
        match self {
            Self::JvmArgs => "jvmArguments",
            Self::GameArgs => "gameArguments",
            Self::Wrapper => "wrapperCommand",
            Self::PreLaunch => "preLaunchCommand",
            Self::PostExit => "postExitCommand",
        }
    }
}

pub struct Lines {
    fields: [Entity<InputState>; Line::ALL.len()],
    _events: [Subscription; Line::ALL.len()],
}

impl Lines {
    pub fn new(window: &mut Window, cx: &mut Context<OptionsForm>) -> Self {
        let fields = Line::ALL.map(|line| {
            let edited = move |form: &mut OptionsForm, cx: &mut Context<OptionsForm>| {
                form.line_edited(line, cx)
            };
            input(edited, window, cx)
        });
        let mut events = Vec::new();
        let fields = fields.map(|(field, event)| {
            events.push(event);
            field
        });
        let Ok(_events) = events.try_into() else {
            unreachable!("there is one for each field")
        };
        Self { fields, _events }
    }

    fn field(&self, line: Line) -> &Entity<InputState> {
        &self.fields[line as usize]
    }
}

impl OptionsForm {
    pub(super) fn fill_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for line in Line::ALL {
            let text = line.of(&mut self.own).clone().unwrap_or_default();
            show(self.lines.field(line), &text, window, cx);
        }
    }

    fn line_edited(&mut self, line: Line, cx: &mut Context<Self>) {
        let typed = self.lines.field(line).read(cx).value().to_string();
        // Of what can't be used the last text that could stays saved.
        if split_arguments(&typed).is_ok() && self.has_own(line.group()) {
            self.change(line.group(), |options| *line.of(options) = Some(typed), cx);
        }
        cx.notify();
    }

    fn render_line(&self, line: Line, cx: &Context<Self>) -> Div {
        let field = self.lines.field(line);
        let is_wrong = split_arguments(&field.read(cx).value()).is_err();
        let label = line.label();
        ui::text_field(label, label, field).child(if is_wrong {
            ui::problem(t("errorInvalidArguments"))
        } else {
            ui::hint(t(&format!("{label}Hint")))
        })
    }

    pub(super) fn render_arguments(&self, cx: &Context<Self>) -> Div {
        v_flex()
            .gap_4()
            .child(self.render_line(Line::JvmArgs, cx))
            .child(self.render_line(Line::GameArgs, cx))
    }

    pub(super) fn render_commands(&self, cx: &Context<Self>) -> Div {
        v_flex()
            .gap_4()
            .child(self.render_line(Line::Wrapper, cx))
            .child(self.render_line(Line::PreLaunch, cx))
            .child(self.render_line(Line::PostExit, cx))
            .child(ui::hint(t("commandsHint")))
    }
}
