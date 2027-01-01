//! The dialog that takes a modpack to another Minecraft version or loader, as a
//! copy. Once a version is picked it lists what there is for it (`found`), and
//! while the copy is made (`op`) it stays and shows how far that is. Cancel then
//! gives it up, which leaves nothing behind.

use std::{sync::Arc, time::Duration};

use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    IndexPath, WindowExt as _, h_flex, input::InputState, select::SelectState, v_flex,
};
use quadrant_core::{
    events::HostEvent,
    install::moving::{MovePlan, MoveTarget, Moved, WithoutFile},
    models::{LocalModpack, ModLoader, stated_version},
};

use super::form::{self, VersionField};
use crate::{
    app,
    backend::Backend,
    dialog::{self, Ask, Ready},
    events::HostEvents,
    i18n::{describe, t, t_with},
    installs::clash_text,
    loadable::Loadable,
    local_packs::LocalPacks,
    ops::InFlight,
    pages::pack_ui::{field, muted, name_field},
    widgets::{self, Choice},
};

mod found;
mod op;
#[cfg(feature = "screenshot")]
pub mod preview;
#[cfg(test)]
mod tests;

use found::Found;
use op::Move;

/// How long nothing is typed before a version counts as typed.
const TYPED: Duration = Duration::from_millis(600);

pub struct MoveForm {
    pack: Arc<LocalModpack>,
    from: MoveTarget,
    packs: Entity<LocalPacks>,
    version: VersionField,
    loader: Entity<SelectState<Vec<Choice<ModLoader>>>>,
    name: Entity<InputState>,
    /// The name that came with the target. Another one is the user's.
    suggested: SharedString,
    _sanitizes: Subscription,
    /// What was picked last, unless it is what the modpack is for already.
    target: Option<MoveTarget>,
    found: Loadable<Entity<Found>>,
    asking: Task<()>,
    without_file: WithoutFile,
    /// While it runs.
    making: Option<Move>,
    /// In percent.
    progress: Option<u8>,
    scroll: ScrollHandle,
}

/// Asks where to take `pack`, with `target` picked already if there is one.
pub fn open(
    pack: Arc<LocalModpack>,
    target: Option<MoveTarget>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<MoveForm> {
    let title = t_with("moveTitle", &[("name", &pack.name)]);
    let form = cx.new(|cx| MoveForm::new(pack, target, window, cx));
    let opened = form.clone();
    let (shown, asked, noted, cancelled) = (form.clone(), form.clone(), form.clone(), form.clone());
    Ask::new(title, t("moveStart"))
        .on_cancel(move |_, cx| cancelled.read(cx).stop())
        .notes(move |cx| noted.read(cx).notes(cx))
        .open_form(
            move |_, _| shown.clone(),
            move |cx| asked.read(cx).ready(cx),
            move |dialog, window, cx| {
                let Some(op) = form.update(cx, |form, cx| form.start(cx)) else {
                    return;
                };
                let (window, making) = (window.window_handle(), form.clone());
                let then = move |result: &Result<Option<Moved>, SharedString>, cx: &mut App| {
                    let Ok(Some(moved)) = result else {
                        return making.update(cx, |form, cx| form.stay(cx));
                    };
                    let _ = window.update(cx, |_, window, cx| {
                        window.close_dialog_by_id(dialog, cx);
                    });
                    app::show_modpack(moved.name.clone(), cx);
                };
                if !InFlight::start_then(op, then, cx) {
                    form.update(cx, |form, cx| form.stay(cx));
                }
            },
            window,
            cx,
        );
    opened
}

impl MoveForm {
    fn new(
        pack: Arc<LocalModpack>,
        target: Option<MoveTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let from = MoveTarget {
            minecraft: stated_version(&pack.version)
                .unwrap_or_default()
                .to_string(),
            loader: pack.mod_loader,
        };
        let shown = target.as_ref().unwrap_or(&from);
        let version = form::version_field(Some(&shown.minecraft), window, cx);
        match &version {
            VersionField::Pick(select) => cx.observe_in(select, window, |this, _, window, cx| {
                this.picked(Duration::ZERO, window, cx);
            }),
            VersionField::Type(input) => cx.observe_in(input, window, |this, _, window, cx| {
                this.picked(TYPED, window, cx);
            }),
        }
        .detach();
        let row = ModLoader::KNOWN.iter().position(|it| *it == shown.loader);
        let row = row.map(|row| IndexPath::default().row(row));
        let loaders = ModLoader::KNOWN.map(|loader| Choice::new(loader.to_string(), loader));
        let loader = cx.new(|cx| SelectState::new(loaders.to_vec(), row, window, cx));
        cx.observe_in(&loader, window, |this, _, window, cx| {
            this.picked(Duration::ZERO, window, cx);
        })
        .detach();
        let (name, sanitizes) = form::folder_name(pack.name.clone(), window, cx);
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        let packs = LocalPacks::global(cx);
        cx.observe(&packs, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            this.heard(event, cx)
        })
        .detach();
        let mut form = Self {
            suggested: pack.name.clone().into(),
            pack,
            from,
            packs,
            version,
            loader,
            name,
            _sanitizes: sanitizes,
            target: None,
            found: Loadable::Idle,
            asking: Task::ready(()),
            without_file: WithoutFile::Off,
            making: None,
            progress: None,
            scroll: ScrollHandle::new(),
        };
        form.picked(Duration::ZERO, window, cx);
        form
    }

    /// What the fields say, unless the modpack is for that already.
    fn says(&self, cx: &App) -> Option<MoveTarget> {
        let version = self.version.value(cx);
        let target = MoveTarget {
            minecraft: stated_version(&version)?.to_string(),
            loader: *self.loader.read(cx).selected_value()?,
        };
        (target != self.from).then_some(target)
    }

    /// Looks for another target's files `after` a while, if it is another.
    fn picked(&mut self, after: Duration, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.says(cx);
        if target != self.target {
            self.target = target;
            self.look(after, window, cx);
        }
    }

    fn look(&mut self, after: Duration, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(target) = self.target.clone() else {
            self.found = Loadable::Idle;
            self.asking = Task::ready(());
            return;
        };
        self.found = Loadable::Loading;
        let pack = self.pack.clone();
        self.asking = cx.spawn_in(window, async move |this, cx| {
            if !after.is_zero() {
                cx.background_executor().timer(after).await;
            }
            let asked = this.update(cx, |_, cx| {
                let backend = Backend::global(cx);
                let (named, to) = (pack.clone(), target.clone());
                let name = backend.run(
                    cx,
                    move |host| async move { host.name_for_moved(&named, &to) },
                );
                let plan = backend.run(cx, move |host| async move {
                    host.plan_move(&pack.name, &target).await
                });
                (name, plan)
            });
            let Ok((name, plan)) = asked else { return };
            if let Ok(name) = name.await {
                let _ = this.update_in(cx, |this, window, cx| this.suggest(name, window, cx));
            }
            let plan = plan.await;
            let _ = this.update(cx, |this, cx| {
                this.found = match plan {
                    Ok(plan) => Loadable::Ready(cx.new(|_| Found::new(Arc::new(plan)))),
                    Err(error) => Loadable::Failed(describe(error)),
                };
                cx.notify();
            });
        });
    }

    fn suggest(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.name.read(cx).value();
        let is_the_users = typed != self.suggested;
        self.suggested = name.into();
        if !is_the_users {
            let name = self.suggested.clone();
            self.name
                .update(cx, |input, cx| input.set_value(name, window, cx));
        }
    }

    fn plan<'a>(&self, cx: &'a App) -> Option<&'a Arc<MovePlan>> {
        match &self.found {
            Loadable::Ready(found) => Some(found.read(cx).plan()),
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => None,
        }
    }

    fn typed_name(&self, cx: &App) -> Result<String, SharedString> {
        self.packs
            .read(cx)
            .name_for_new(&self.name.read(cx).value())
    }

    fn ready(&self, cx: &App) -> Ready {
        if self.making.is_some() {
            Ready::Working
        } else if self.plan(cx).is_some() && self.typed_name(cx).is_ok() {
            Ready::Yes
        } else {
            Ready::No
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) -> Option<Move> {
        let op = Move::new(
            self.pack.name.clone(),
            self.typed_name(cx).ok()?,
            self.plan(cx)?.clone(),
            self.without_file,
        );
        self.making = Some(op.clone());
        self.progress = None;
        cx.notify();
        Some(op)
    }

    fn stay(&mut self, cx: &mut Context<Self>) {
        self.making = None;
        self.progress = None;
        cx.notify();
    }

    fn stop(&self) {
        if let Some(making) = &self.making {
            making.stop();
        }
    }

    fn heard(&mut self, event: &HostEvent, cx: &mut Context<Self>) {
        if let (Some(making), HostEvent::ModpackDownloadProgress { modpack, progress }) =
            (&self.making, event)
            && *modpack == making.name
        {
            self.progress = Some(progress.percent());
            cx.notify();
        }
    }

    /// What the files for the target say of each other.
    fn notes(&self, cx: &App) -> Vec<Div> {
        let Some(plan) = self.plan(cx) else {
            return Vec::new();
        };
        let named = |key, names: Vec<&str>| {
            let names = names.join(", ");
            (!names.is_empty()).then(|| widgets::note_of_names(t_with(key, &[("names", &names)])))
        };
        let missing = plan.missing.iter().map(|it| it.name.as_str()).collect();
        let missing = named("moveMissing", missing);
        let missing = missing.map(|note| note.debug_selector(|| "move-missing".into()));
        let clashes = plan.clashes.iter().map(clash_text);
        let clashes = clashes.map(widgets::note_of_names);
        let unchecked = plan.unchecked.iter().map(String::as_str).collect();
        let unchecked = named("moveUnchecked", unchecked);
        missing
            .into_iter()
            .chain(clashes)
            .chain(unchecked)
            .collect()
    }

    fn render_found(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let again = |cx: &mut Context<Self>| {
            widgets::try_again("move-again", cx)
                .debug_selector(|| "move-again".into())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.look(Duration::ZERO, window, cx);
                }))
        };
        let found = match &self.found {
            Loadable::Idle => return div().child(muted(t("movePick"))),
            Loadable::Loading => {
                return div()
                    .h(rems(9.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .debug_selector(|| "move-looks".into())
                    .child(widgets::spinner());
            }
            Loadable::Failed(error) => {
                let note = widgets::note(error.clone());
                return widgets::note_with(note, Some(again(cx)));
            }
            Loadable::Ready(found) => found,
        };
        let (is_incomplete, lacks) = {
            let plan = found.read(cx).plan();
            (plan.is_incomplete(), found.read(cx).lacks())
        };
        // What stands around the list, and the edges of the window.
        let room = dialog::room(window) - rems(17.).to_pixels(window.rem_size());
        found.update(cx, |found, _| found.set_room(room));
        let incomplete = is_incomplete
            .then(|| widgets::note_with(widgets::note(t("moveIncomplete")), Some(again(cx))));
        v_flex()
            .gap_4()
            .child(found.clone())
            .children(incomplete)
            .when(lacks, |this| this.child(self.render_without_file(cx)))
    }

    /// What becomes of what has no file.
    fn render_without_file(&self, cx: &mut Context<Self>) -> Div {
        let choice = |id: &'static str, label, choice| {
            let label = t(label);
            let press = || {
                cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                    this.without_file = choice;
                    cx.notify();
                })
            };
            h_flex()
                .id(id)
                .debug_selector(move || id.into())
                .gap_3()
                .cursor_pointer()
                .on_click(press())
                // Of its own for the keyboard, which is on it.
                .child(
                    widgets::radio("choice", self.without_file == choice, label.clone())
                        .on_click(press()),
                )
                .child(div().min_w_0().child(label))
        };
        let choices = h_flex()
            .flex_wrap()
            .gap_x_6()
            .gap_y_2()
            .child(choice("move-off", "moveTurnOff", WithoutFile::Off))
            .child(choice(
                "move-leave-out",
                "moveLeaveOut",
                WithoutFile::LeftOut,
            ));
        field(t("moveWithoutFile"), choices)
    }
}

impl Render for MoveForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = t_with("moveHint", &[("name", &self.pack.name)]);
        let found = self.render_found(window, cx);
        let wrong_name = self.typed_name(cx).err();
        let wrong_name = wrong_name.filter(|_| self.making.is_none());
        let form = v_flex()
            .gap_4()
            .child(muted(hint))
            .child(form::version_and_loader(&self.version, &self.loader))
            .child(found)
            .when(self.target.is_some(), |this| {
                let name = name_field(&self.name);
                this.child(name.children(wrong_name.map(widgets::note)))
            });
        let bar = self.progress.filter(|_| self.making.is_some());
        let bar = bar.map(|percent| widgets::progress_bar("move-progress", percent.into()));
        let mut room = dialog::room(window);
        if bar.is_some() {
            room -= rems(2.).to_pixels(window.rem_size());
        }
        v_flex()
            .debug_selector(|| "move-form".into())
            .gap_4()
            .child(dialog::scrolling("move-form", &self.scroll, room, [form]))
            .children(bar)
    }
}
