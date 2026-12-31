//! The dialog that makes a Minecraft without a modpack.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window,
    div, rems,
};
use gpui_component::{input::InputState, scroll::ScrollableElement as _, v_flex};
use quadrant_core::launcher::{instance::NewInstance, options::InstanceOptions};

use super::{dialogs::close_when_done, game::GameForm, ui};
use crate::{
    dialog::{Ask, Ready},
    i18n::t,
    instances::{Op, Outcome},
    ops::InFlight,
    pages::{
        entry_tabs::name,
        modpacks::{Tab, in_page},
    },
    sign_in, widgets,
};

pub struct CreateForm {
    name: Entity<InputState>,
    pub(super) game: Entity<GameForm>,
    scroll: ScrollHandle,
}

impl CreateForm {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let game = cx.new(|cx| GameForm::new(None, window, cx));
        // The name it gets by itself follows the version.
        cx.observe(&game, |_, _, cx| cx.notify()).detach();
        Self {
            name: cx.new(|cx| InputState::new(window, cx)),
            game,
            scroll: ScrollHandle::new(),
        }
    }

    fn read(&self, cx: &App) -> Option<Op> {
        let typed = self.name.read(cx).value();
        let form = self.game.read(cx);
        // The one it gets while none is typed.
        let name = if typed.trim().is_empty() {
            name(&form.suggested_name())?
        } else {
            name(&typed)?
        };
        let game = form.chosen()?;
        Some(Op::Create(Box::new(NewInstance {
            name,
            minecraft_version: game.minecraft_version,
            loader: game.loader,
            options: InstanceOptions::default(),
        })))
    }
}

impl Render for CreateForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let suggested = self.game.read(cx).suggested_name();
        self.name.update(cx, |name, cx| {
            name.set_placeholder(suggested, window, cx);
        });
        // The heading and the buttons stay in a small window.
        let room = window.viewport_size().height - rems(15.).to_pixels(window.rem_size());
        div()
            .relative()
            .child(
                div()
                    .id("create-form")
                    .max_h(room.max(rems(10.).to_pixels(window.rem_size())))
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .pr_3()
                            .gap_4()
                            .child(ui::text_field("instance-name", "name", &self.name))
                            .child(self.game.clone())
                            .child(
                                widgets::hint(t("newMinecraftLoaderHint"))
                                    .debug_selector(|| "loader-hint".into()),
                            ),
                    ),
            )
            .vertical_scrollbar(&self.scroll)
    }
}

/// Opens the dialog, and what it made once it is there.
pub fn open(window: &mut Window, cx: &mut App) {
    if sign_in::asks_first(window, cx) {
        return;
    }
    let form = cx.new(|cx| CreateForm::new(window, cx));
    open_with(form, window, cx);
}

fn open_with(form: Entity<CreateForm>, window: &mut Window, cx: &mut App) {
    let shown = form.clone();
    let read = Rc::new(move |cx: &App| form.read(cx).read(cx));
    let ready = {
        let read = read.clone();
        move |cx: &App| {
            if InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Create(_))) {
                Ready::Working
            } else if read(cx).is_some() {
                Ready::Yes
            } else {
                Ready::No
            }
        }
    };
    let create = move |dialog, window: &mut Window, cx: &mut App| {
        let Some(op) = read(cx) else { return };
        let done = close_when_done(dialog, window, |outcome, window, cx| {
            if let Outcome::Made(id) = outcome {
                let id = id.clone();
                in_page(window, cx, |page, window, cx| {
                    page.open_instance(id, Tab::Worlds, window, cx)
                });
            }
        });
        InFlight::start_then(op, done, cx);
    };
    Ask::new(t("newEntryMinecraft"), t("createInstanceConfirm"))
        .of_launcher()
        .open_form(move |_, _| shown.clone(), ready, create, window, cx);
}
