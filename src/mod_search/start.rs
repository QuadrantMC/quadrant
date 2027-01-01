//! What there is to know and to choose before a search.

use gpui::{
    App, AppContext as _, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, rems,
};
use gpui_component::{WindowExt as _, v_flex};
use quadrant_core::launcher::worlds::World;

use super::{
    op::{Done, Op},
    show,
};
use crate::{
    backend::Backend,
    dialog::{self, Ask, Ready},
    i18n::t,
    loadable::Loadable,
    ops::InFlight,
    widgets,
};

/// Offers to search the mods of the instance `id`, and goes on to the search
/// once that began.
pub fn ask(id: String, title: SharedString, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| StartForm::new(id.clone(), cx));
    let (shown, asked, cancelled) = (form.clone(), form.clone(), form.clone());
    let ready = move |cx: &App| {
        let runs = InFlight::<Op>::is_any(cx, |op| op.id() == id);
        match runs {
            true => Ready::Working,
            false => Ready::Yes,
        }
    };
    Ask::new(title, t("brokenModStart"))
        .of_launcher()
        .on_cancel(move |_, cx| cancelled.update(cx, |form, _| form.is_closed = true))
        .open_form(
            move |_, _| shown.clone(),
            ready,
            move |dialog, window, cx| {
                let (op, form) = (asked.read(cx).op(), asked.clone());
                let handle = window.window_handle();
                let then = move |result: &Result<Done, SharedString>, cx: &mut App| {
                    if result.is_err() || form.read(cx).is_closed {
                        return;
                    }
                    let id = form.read(cx).id.clone();
                    let _ = handle.update(cx, |_, window, cx| {
                        window.close_dialog_by_id(dialog, cx);
                        show(id, window, cx);
                    });
                };
                InFlight::start_then(op, then, cx);
            },
            window,
            cx,
        );
}

struct StartForm {
    /// The instance with the problem.
    id: String,
    worlds: Loadable<Vec<World>>,
    /// The folder of the world to play in.
    world: Option<String>,
    /// The user left while the search began.
    is_closed: bool,
}

impl StartForm {
    fn new(id: String, cx: &mut Context<Self>) -> Self {
        let task = Backend::global(cx).run(cx, {
            let id = id.clone();
            |host| async move { host.launcher().describe_worlds(&id).await }
        });
        cx.spawn(async move |this, cx| {
            let worlds = task.await.map(|mut worlds| {
                worlds.retain(|world| world.is_readable);
                worlds
            });
            let _ = this.update(cx, |this, cx| {
                this.worlds = Loadable::from_result(worlds);
                cx.notify();
            });
        })
        .detach();
        Self {
            id,
            worlds: Loadable::Loading,
            world: None,
            is_closed: false,
        }
    }

    fn op(&self) -> Op {
        Op::Start {
            id: self.id.clone(),
            world: self.world.clone(),
        }
    }

    fn render_worlds(
        &self,
        worlds: &[World],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let choice = |nth: usize, world: Option<&World>| {
            let folder = world.map(|world| world.folder.clone());
            let label = match world {
                Some(world) => world.name.clone().into(),
                None => t("brokenModNoWorld"),
            };
            let hint = world.is_none().then(|| t("brokenModNoWorldHint"));
            let is_chosen = self.world == folder;
            let press = cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                this.world = folder.clone();
                cx.notify();
            });
            widgets::radio_row(format!("search-world-{nth}"), is_chosen, label, hint, press)
        };
        let none = choice(0, None);
        let worlds = worlds.iter().enumerate();
        let worlds: Vec<_> = worlds
            .map(|(nth, world)| choice(nth + 1, Some(world)))
            .collect();
        let list = v_flex()
            .id("search-worlds")
            .mx(rems(-0.5))
            .max_h(dialog::room(window) * 0.45)
            .overflow_y_scroll()
            .child(none)
            .children(worlds);
        v_flex()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(t("brokenModWorld")),
            )
            .child(widgets::hint(t("brokenModWorldHint")))
            .child(list)
    }
}

impl Render for StartForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let worlds = match &self.worlds {
            Loadable::Ready(worlds) if !worlds.is_empty() => {
                Some(self.render_worlds(worlds, window, cx).into_any_element())
            }
            // Nothing to choose, or to choose from.
            Loadable::Ready(_) | Loadable::Failed(_) => None,
            Loadable::Idle | Loadable::Loading => Some(widgets::spinner().into_any_element()),
        };
        v_flex()
            .debug_selector(|| "start-form".into())
            .gap_4()
            .child(t("brokenModText"))
            .children(worlds)
    }
}
