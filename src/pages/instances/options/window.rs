//! The game's window, and where the game goes by itself.

use gpui::{
    App, Context, Div, Entity, InteractiveElement as _, ParentElement as _, Styled as _,
    Subscription, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, input::InputState, v_flex};
use quadrant_core::models::{GameWindow, QuickPlay};

use super::{OptionsForm, Subject, input, show};
use crate::{
    backend::Backend,
    i18n::t,
    instances::Group,
    pages::instances::ui,
    widgets::{Choice, Picker},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Default,
    Size,
    Fullscreen,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Goal {
    TitleScreen,
    World,
    Server,
}

pub struct WindowFields {
    kind: Picker<Kind>,
    width: Entity<InputState>,
    height: Entity<InputState>,
    goal: Picker<Goal>,
    /// Chosen, though it may lack its world or server.
    chosen_goal: Goal,
    world: Picker<String>,
    /// The worlds the instance has.
    worlds: Vec<String>,
    server: Entity<InputState>,
    _events: [Subscription; 3],
}

/// Has `form` do `then` with what is picked.
fn on_pick<V: 'static>(
    cx: &mut Context<OptionsForm>,
    then: impl Fn(&mut OptionsForm, V, &mut Context<OptionsForm>) + 'static,
) -> impl Fn(V, &mut App) + 'static {
    let form = cx.weak_entity();
    move |value, cx| {
        let _ = form.update(cx, |form, cx| then(form, value, cx));
    }
}

/// What can be read as a side of the game's window.
fn side(input: &Entity<InputState>, cx: &App) -> Option<u32> {
    let side = input.read(cx).value().trim().parse().ok()?;
    (1..=16384).contains(&side).then_some(side)
}

impl WindowFields {
    pub fn new(window: &mut Window, cx: &mut Context<OptionsForm>) -> Self {
        let kinds = vec![
            Choice::translated("windowDefault", Kind::Default),
            Choice::translated("windowSize", Kind::Size),
            Choice::translated("windowFullscreen", Kind::Fullscreen),
        ];
        let kind = on_pick(cx, |form, kind, cx| form.window_picked(kind, cx));
        let kind = Picker::new(kinds, &Kind::Default, kind, window, cx);
        let goals = vec![
            Choice::translated("quickPlayTitle", Goal::TitleScreen),
            Choice::translated("quickPlayWorld", Goal::World),
            Choice::translated("quickPlayServer", Goal::Server),
        ];
        let goal = on_pick(cx, |form, goal, cx| form.goal_picked(goal, cx));
        let goal = Picker::new(goals, &Goal::TitleScreen, goal, window, cx);
        let world = on_pick(cx, |form, folder, cx| form.world_picked(folder, cx));
        let world = Picker::searchable(Vec::new(), &String::new(), world, window, cx);
        let sized = |form: &mut OptionsForm, cx: &mut Context<OptionsForm>| {
            form.window_picked(Kind::Size, cx)
        };
        let (width, width_events) = input(sized, window, cx);
        let (height, height_events) = input(sized, window, cx);
        let (server, server_events) = input(OptionsForm::server_edited, window, cx);
        Self {
            kind,
            width,
            height,
            goal,
            chosen_goal: Goal::TitleScreen,
            world,
            worlds: Vec::new(),
            server,
            _events: [width_events, height_events, server_events],
        }
    }
}

impl OptionsForm {
    /// Looks for the instance's worlds again.
    pub fn read_worlds(&mut self, cx: &mut Context<Self>) {
        let Subject::Instance(id) = &self.subject else {
            return;
        };
        let id = id.clone();
        let worlds = Backend::global(cx).run(cx, |host| async move { host.launcher().worlds(&id) });
        cx.spawn(async move |form, cx| {
            // Without them there is nothing to pick, which is said.
            let worlds = worlds.await.unwrap_or_default();
            let _ = form.update(cx, |form, cx| {
                form.window.worlds = worlds;
                // World was chosen before there was one.
                if form.window.chosen_goal == Goal::World && form.own.quick_play.is_none() {
                    form.goal_picked(Goal::World, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn fill_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = match self.own.window.unwrap_or_default() {
            GameWindow::Default => Kind::Default,
            GameWindow::Size { .. } => Kind::Size,
            GameWindow::Fullscreen => Kind::Fullscreen,
        };
        self.window.kind.select(&kind, window, cx);
        let (width, height) = match self.own.window {
            Some(GameWindow::Size { width, height }) => (width, height),
            _ => (1280, 720),
        };
        show(&self.window.width, &width.to_string(), window, cx);
        show(&self.window.height, &height.to_string(), window, cx);

        let goal = match &self.own.quick_play {
            None => Goal::TitleScreen,
            Some(QuickPlay::World { .. }) => Goal::World,
            Some(QuickPlay::Server { address }) => {
                show(&self.window.server, address, window, cx);
                Goal::Server
            }
        };
        self.window.chosen_goal = goal;
        self.window.goal.select(&goal, window, cx);
    }

    fn window_picked(&mut self, kind: Kind, cx: &mut Context<Self>) {
        cx.notify();
        if !self.has_own(Group::Window) {
            return;
        }
        let chosen = match kind {
            Kind::Default => GameWindow::Default,
            Kind::Fullscreen => GameWindow::Fullscreen,
            Kind::Size => {
                let sides = side(&self.window.width, cx).zip(side(&self.window.height, cx));
                let Some((width, height)) = sides else { return };
                GameWindow::Size { width, height }
            }
        };
        self.change(Group::Window, |options| options.window = Some(chosen), cx);
    }

    pub(super) fn render_window(&self, cx: &Context<Self>) -> Div {
        let kind = self.window.kind.selected(cx);
        let sizes = (kind == Some(&Kind::Size)).then(|| {
            let sides = [
                ("window-width", "windowWidth", &self.window.width),
                ("window-height", "windowHeight", &self.window.height),
            ];
            let is_wrong = sides.iter().any(|(_, _, input)| side(input, cx).is_none());
            let sides =
                sides.map(|(name, label, input)| ui::text_field(name, label, input).w(rems(9.)));
            v_flex()
                .gap_2()
                .child(h_flex().flex_wrap().gap_4().children(sides))
                .when(is_wrong, |this| {
                    this.child(ui::problem(t("windowSizeWrong")))
                })
        });
        let picker = self.window.kind.field();
        v_flex()
            .gap_4()
            .child(picker.debug_selector(|| "window-kind".into()))
            .children(sizes)
    }

    fn goal_picked(&mut self, goal: Goal, cx: &mut Context<Self>) {
        self.window.chosen_goal = goal;
        match goal {
            Goal::TitleScreen => {
                self.change(Group::QuickPlay, |options| options.quick_play = None, cx);
            }
            Goal::World => {
                if let Some(world) = self.window.worlds.first().cloned() {
                    self.world_picked(world, cx);
                }
            }
            Goal::Server => self.server_edited(cx),
        }
        cx.notify();
    }

    fn world_picked(&mut self, folder: String, cx: &mut Context<Self>) {
        let world = Some(QuickPlay::World { folder });
        self.change(Group::QuickPlay, |options| options.quick_play = world, cx);
    }

    fn server_edited(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let address = self.window.server.read(cx).value().trim().to_string();
        if self.window.chosen_goal != Goal::Server || !is_address(&address) {
            return;
        }
        let server = Some(QuickPlay::Server { address });
        self.change(Group::QuickPlay, |options| options.quick_play = server, cx);
    }

    pub(super) fn render_quick_play(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let more = match self.window.chosen_goal {
            Goal::TitleScreen => None,
            Goal::World => {
                let chosen = match &self.own.quick_play {
                    Some(QuickPlay::World { folder }) => folder.clone(),
                    _ => String::new(),
                };
                let mut worlds = self.window.worlds.clone();
                if !chosen.is_empty() && !worlds.contains(&chosen) {
                    worlds.push(chosen.clone());
                }
                let is_empty = worlds.is_empty();
                let choices = worlds
                    .into_iter()
                    .map(|world| Choice::new(world.clone(), world))
                    .collect();
                self.window.world.offer(choices, &chosen, window, cx);
                Some(if is_empty {
                    ui::hint(t("quickPlayNoWorlds"))
                } else {
                    let picker = self.window.world.field();
                    ui::field(t("quickPlayWorldName"), picker)
                        .child(ui::hint(t("quickPlayWorldHint")))
                })
            }
            Goal::Server => {
                let address = self.window.server.read(cx).value();
                let is_wrong = !is_address(address.trim());
                Some(
                    ui::text_field("server", "quickPlayAddress", &self.window.server).child(
                        if is_wrong {
                            ui::problem(t("quickPlayAddressWrong"))
                        } else {
                            ui::hint(t("quickPlayServerHint"))
                        },
                    ),
                )
            }
        };
        let picker = self.window.goal.field();
        v_flex()
            .gap_4()
            .child(picker.debug_selector(|| "quick-play".into()))
            .children(more.map(|more| div().child(more)))
    }
}

fn is_address(typed: &str) -> bool {
    !typed.is_empty() && !typed.contains(char::is_whitespace)
}
