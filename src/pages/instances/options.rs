//! How the game starts. An instance follows the settings in each [`Group`] of
//! options until it gets its own, and the Settings page changes what those
//! are. A change is saved as soon as it can be used.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Subscription, Window,
};
use gpui_component::input::{InputEvent, InputState};
use quadrant_core::{
    launcher::{options::InstanceOptions, platform},
    models::{GameWindow, GraphicsChoice, JavaChoice},
    settings::Values,
};

use super::ui;
use crate::{
    backend::Backend,
    events::{HostEvents, SettingsChanged},
    i18n::t,
    instances::{self, Change, Group, Instances, Op},
    widgets,
};

mod environment;
mod graphics;
mod java;
mod lines;
mod memory;
mod window;

/// Whose options these are.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Subject {
    Instance(String),
    Settings,
}

pub struct OptionsForm {
    subject: Subject,
    /// The instance's as they are saved. Of a group it can have only some.
    saved: InstanceOptions,
    /// These with all of each group the instance has something of. For the
    /// settings, these are the settings.
    own: InstanceOptions,
    /// What an instance follows.
    defaults: InstanceOptions,
    lines: lines::Lines,
    environment: environment::Rows,
    memory: memory::Memory,
    window: window::WindowFields,
    java: java::JavaFields,
    graphics: graphics::Zink,
}

impl OptionsForm {
    /// `own` are the instance's. The settings are read here.
    pub fn new(
        subject: Subject,
        own: InstanceOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe_in(
            &HostEvents::global(cx),
            window,
            |this, _, _: &SettingsChanged, window, cx| this.read_defaults(window, cx),
        )
        .detach();
        let defaults = InstanceOptions::defaults(&Values::new());
        let own = match &subject {
            Subject::Instance(_) => own,
            Subject::Settings => defaults.clone(),
        };
        let mut this = Self {
            defaults,
            lines: lines::Lines::new(window, cx),
            environment: environment::Rows::default(),
            memory: memory::Memory::new(window, cx),
            window: window::WindowFields::new(window, cx),
            java: java::JavaFields::new(window, cx),
            graphics: graphics::Zink::new(cx),
            saved: own.clone(),
            own,
            subject,
        };
        this.fill(window, cx);
        this.read_defaults(window, cx);
        this
    }

    /// Shows `own`, the options of an instance that wasn't known before.
    pub fn show_own(&mut self, own: InstanceOptions, window: &mut Window, cx: &mut Context<Self>) {
        self.own = own.clone();
        self.saved = own;
        self.complete();
        self.fill(window, cx);
        cx.notify();
    }

    /// Has the groups that the instance has only a part of show the rest as the
    /// settings have it, which the game is started with. Says whether that
    /// changed anything.
    fn complete(&mut self) -> bool {
        let own = Group::complete(&self.saved, &self.defaults);
        let changed = own != self.own;
        self.own = own;
        changed
    }

    fn read_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move { host.config_values() });
        cx.spawn_in(window, async move |this, cx| {
            let values = task.await;
            let _ = this.update_in(cx, |this, window, cx| match values {
                Ok(values) => {
                    let defaults = InstanceOptions::defaults(&values);
                    // What the user types here has come back as a setting, and
                    // is ahead of it.
                    if this.subject == Subject::Settings && this.defaults == this.own {
                        this.own = defaults.clone();
                        this.fill(window, cx);
                    }
                    this.defaults = defaults;
                    if matches!(this.subject, Subject::Instance(_)) && this.complete() {
                        this.fill(window, cx);
                    }
                    cx.notify();
                }
                Err(error) => instances::fail(error, cx),
            });
        })
        .detach();
    }

    /// Has the fields show what is chosen.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fill_lines(window, cx);
        self.fill_environment(window, cx);
        self.fill_memory(window, cx);
        self.fill_window(window, cx);
        self.fill_java(window, cx);
        self.fill_graphics(window, cx);
    }

    fn has_own(&self, group: Group) -> bool {
        self.subject == Subject::Settings || group == Group::QuickPlay || group.is_own(&self.own)
    }

    /// Changes something of `group`, and saves that unless it is as before.
    fn change(
        &mut self,
        group: Group,
        change: impl FnOnce(&mut InstanceOptions),
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let before = self.own.clone();
        change(&mut self.own);
        if self.own == before {
            return;
        }
        group.copy(&self.own, &mut self.saved);
        let options = Box::new(self.own.clone());
        let op = match &self.subject {
            Subject::Instance(id) => Op::Edit {
                id: id.clone(),
                change: Change::Options(group, options),
            },
            Subject::Settings => Op::Defaults(group, options),
        };
        // The op tells the stores, one of which may be what is drawn now.
        cx.defer(|cx| Instances::change(op, cx));
    }

    /// Gives the instance the `group` itself, at first as it is in the
    /// settings, or has it follow those again.
    fn set_own(&mut self, group: Group, own: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut from = if own {
            self.defaults.clone()
        } else {
            InstanceOptions::default()
        };
        if own && group == Group::Memory {
            // Without a number it would still follow them.
            from.max_memory = from
                .max_memory
                .or(Some(platform::suggested_memory(platform::total_memory())));
        }
        self.change(group, |options| group.copy(&from, options), cx);
        self.fill(window, cx);
    }

    /// The part of the form about `group`.
    pub fn section(
        &mut self,
        group: Group,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = name(group);
        let has_own = self.has_own(group);
        let follows = (matches!(self.subject, Subject::Instance(_)) && group != Group::QuickPlay)
            .then(|| {
                let id: SharedString = format!("follow-{name}").into();
                let switch = widgets::setting_switch(id.clone(), !has_own)
                    .debug_selector(move || id.to_string())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_own(group, !has_own, window, cx)
                    }));
                ui::switch_row(switch, t("sameAsSettings"))
            });
        let body = if has_own {
            match group {
                Group::Java => self.render_java(window, cx),
                Group::Memory => self.render_memory(cx),
                Group::Arguments => self.render_arguments(cx),
                Group::Environment => self.render_environment(cx),
                Group::Commands => self.render_commands(cx),
                Group::Window => self.render_window(cx),
                Group::QuickPlay => self.render_quick_play(window, cx),
                Group::Graphics => self.render_graphics(cx),
            }
        } else {
            ui::hint(summary(group, &self.defaults))
                .debug_selector(move || format!("summary-{name}"))
        };
        ui::section(t(title(group)))
            .children(follows)
            .child(body)
            .children((group == Group::Graphics).then(graphics::explanation))
            .into_any_element()
    }
}

fn name(group: Group) -> &'static str {
    match group {
        Group::Java => "java",
        Group::Memory => "memory",
        Group::Arguments => "arguments",
        Group::Environment => "environment",
        Group::Commands => "commands",
        Group::Window => "window",
        Group::QuickPlay => "quick-play",
        Group::Graphics => "graphics",
    }
}

fn title(group: Group) -> &'static str {
    match group {
        Group::Java => "optionsJava",
        Group::Memory => "optionsMemory",
        Group::Arguments => "optionsArguments",
        Group::Environment => "optionsEnvironment",
        Group::Commands => "optionsCommands",
        Group::Window => "optionsWindow",
        Group::QuickPlay => "optionsQuickPlay",
        Group::Graphics => "optionsGraphics",
    }
}

/// What following the settings comes to, in a line.
fn summary(group: Group, options: &InstanceOptions) -> SharedString {
    let typed = |lines: &[&Option<String>]| {
        let lines = lines.iter().filter_map(|line| line.as_deref());
        let lines: Vec<_> = lines.filter(|line| !line.trim().is_empty()).collect();
        match lines.is_empty() {
            true => t("optionsNone"),
            false => lines.join(" · ").into(),
        }
    };
    match group {
        Group::Java => match options.java.as_ref() {
            None => t("javaAutomatic"),
            Some(JavaChoice::Automatic { vendor }) => java::automatic(*vendor),
            Some(JavaChoice::Managed { vendor, major }) => java::managed(*vendor, *major),
            Some(JavaChoice::Path { path }) => path.clone().into(),
        },
        Group::Memory => memory::summary(options.max_memory),
        Group::Arguments => typed(&[&options.jvm_args, &options.game_args]),
        Group::Environment => match options.env.as_deref().unwrap_or_default() {
            [] => t("optionsNone"),
            env => {
                let names: Vec<_> = env.iter().map(|each| each.name.as_str()).collect();
                names.join(", ").into()
            }
        },
        Group::Commands => typed(&[&options.wrapper, &options.pre_launch, &options.post_exit]),
        Group::Window => match options.window.unwrap_or_default() {
            GameWindow::Default => t("windowDefault"),
            GameWindow::Size { width, height } => format!("{width} × {height}").into(),
            GameWindow::Fullscreen => t("windowFullscreen"),
        },
        Group::QuickPlay => t("quickPlayTitle"),
        Group::Graphics => match options.graphics.unwrap_or_default() {
            GraphicsChoice::Default => t("graphicsDefault"),
            GraphicsChoice::Zink => "Zink".into(),
        },
    }
}

/// A text field whose changes `edited` hears of.
fn input(
    edited: impl Fn(&mut OptionsForm, &mut Context<OptionsForm>) + 'static,
    window: &mut Window,
    cx: &mut Context<OptionsForm>,
) -> (Entity<InputState>, Subscription) {
    let input = cx.new(|cx| InputState::new(window, cx));
    let events = cx.subscribe(&input, move |this, _, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
            edited(this, cx);
        }
    });
    (input, events)
}

/// Shows `text` in `input`, unless that is what it shows.
fn show(input: &Entity<InputState>, text: &str, window: &mut Window, cx: &mut App) {
    if input.read(cx).value() != text {
        input.update(cx, |input, cx| {
            input.set_value(text.to_string(), window, cx)
        });
    }
}
