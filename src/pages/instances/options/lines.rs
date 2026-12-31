//! Arguments and commands, which are typed as on a command line.

use gpui::{
    Context, Div, Entity, ParentElement as _, SharedString, Styled as _, Subscription, Window, div,
};
use gpui_component::{h_flex, input::InputState, v_flex};
use quadrant_core::launcher::options::{InstanceOptions, split_arguments};

use super::{OptionsForm, input, show};
use crate::{i18n::t, instances::Group, pages::instances::ui, theme, widgets};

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

    /// A line on its own, since arguments are often many.
    fn render_line(&self, line: Line, cx: &Context<Self>) -> Div {
        let field = self.lines.field(line);
        let is_wrong = split_arguments(&field.read(cx).value()).is_err();
        let label = line.label();
        ui::text_field(label, label, field).child(if is_wrong {
            ui::problem(t("errorInvalidArguments"))
        } else {
            widgets::hint(t(&format!("{label}Hint")))
        })
    }

    pub(super) fn render_arguments(&self, cx: &Context<Self>) -> Div {
        v_flex()
            .gap_4()
            .child(self.render_line(Line::JvmArgs, cx))
            .child(self.render_line(Line::GameArgs, cx))
    }

    fn render_command(&self, line: Line, cx: &Context<Self>) -> Div {
        let field = self.lines.field(line);
        let is_wrong = split_arguments(&field.read(cx).value()).is_err();
        let name = line.label();
        let hint = widgets::hint(t(&format!("{name}Hint")));
        let control = ui::wide(ui::text(name, t(name), field));
        v_flex()
            .gap_2()
            .child(ui::row(t(name), Some(hint), control))
            .children(is_wrong.then(|| ui::problem(t("errorInvalidArguments"))))
    }

    pub(super) fn render_commands(&self, cx: &Context<Self>) -> Div {
        let names = v_flex()
            .gap_2()
            .child(names(t("commandsHint"), &NAMES))
            .child(names(t("commandsHintAfter"), &NAMES_AFTER));
        v_flex()
            .gap_4()
            .child(self.render_command(Line::PreLaunch, cx))
            .child(self.render_command(Line::Wrapper, cx))
            .child(self.render_command(Line::PostExit, cx))
            .child(names)
    }
}

/// What a command can say in place of what only the start knows.
const NAMES: [&str; 6] = [
    "$INST_NAME",
    "$INST_ID",
    "$INST_DIR",
    "$INST_MC_DIR",
    "$INST_JAVA",
    "$INST_JAVA_ARGS",
];
const NAMES_AFTER: [&str; 2] = ["$INST_EXIT_CODE", "$INST_PLAYED"];

fn names(about: SharedString, names: &[&'static str]) -> Div {
    let p = theme::palette();
    let names = names.iter().map(|name| {
        div()
            .px_1p5()
            .rounded(theme::radius(0.25))
            .bg(theme::strip())
            .text_color(p.text)
            .child(*name)
    });
    h_flex()
        .flex_wrap()
        .gap_x_2()
        .gap_y_1()
        .text_sm()
        .text_color(p.text_muted)
        .child(div().max_w_full().child(about))
        .children(names)
}
