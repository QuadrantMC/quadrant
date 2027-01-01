//! The dialog that takes a modpack to another Minecraft version or loader, as a
//! copy. Once a version is picked it lists what there is for it (`found`, `view`), and
//! while the copy is made (`op`) it stays and shows how far that is. Cancel then
//! gives it up, which leaves nothing behind.

use std::{sync::Arc, time::Duration};

use gpui::{
    App, AppContext as _, Context, Entity, ScrollHandle, SharedString, Subscription, Task, Window,
    rems,
};
use gpui_component::{IndexPath, WindowExt as _, input::InputState, select::SelectState};
use quadrant_core::{
    events::HostEvent,
    install::moving::{MovePlan, MoveTarget, WithoutFile},
    models::{LocalModpack, ModLoader, stated_version},
};

use super::form::{self, VersionField};
use crate::{
    app,
    backend::Backend,
    dialog::{Ask, Ready},
    events::HostEvents,
    i18n::{describe, t, t_with},
    loadable::Loadable,
    local_packs::LocalPacks,
    ops::InFlight,
    pages::mod_grid::HintedList,
    widgets::Choice,
};

mod found;
mod op;
#[cfg(feature = "screenshot")]
pub mod preview;
#[cfg(test)]
mod tests;
mod view;

use found::{Found, ROW};
use op::{Made, Move};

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
    found: Loadable<Found>,
    /// What was found last. Trying again only asks for what it lacks.
    before: Option<Arc<MovePlan>>,
    asking: Task<()>,
    without_file: WithoutFile,
    /// While it runs.
    making: Option<Move>,
    /// In percent.
    progress: Option<u8>,
    scroll: ScrollHandle,
    /// For many rows, with what stands above them as the first.
    list: HintedList,
    listed: Vec<usize>,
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
    let (shown, asked, cancelled) = (form.clone(), form.clone(), form.clone());
    Ask::new(title, t("moveStart"))
        .on_cancel(move |_, cx| cancelled.read(cx).stop())
        .open_form(
            move |_, _| shown.clone(),
            move |cx| asked.read(cx).ready(cx),
            move |dialog, window, cx| {
                let Some(op) = form.update(cx, |form, cx| form.start(cx)) else {
                    return;
                };
                let (window, making) = (window.window_handle(), form.clone());
                let then = move |result: &Result<Made, SharedString>, cx: &mut App| {
                    let moved = match result {
                        Ok(Made::Copy(moved)) => moved,
                        Ok(Made::Changed) => {
                            let _ = window.update(cx, |_, window, cx| {
                                making.update(cx, |form, cx| {
                                    form.stay(cx);
                                    form.look_again(window, cx);
                                });
                            });
                            return;
                        }
                        _ => return making.update(cx, |form, cx| form.stay(cx)),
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
            before: None,
            asking: Task::ready(()),
            without_file: WithoutFile::Off,
            making: None,
            progress: None,
            scroll: ScrollHandle::new(),
            list: HintedList::new(rems(ROW).to_pixels(window.rem_size())),
            listed: Vec::new(),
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
        let (pack, before) = (self.pack.clone(), self.before.clone());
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
                    let before = before.as_deref();
                    host.plan_move(&pack.name, &target, before).await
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
                    Ok(plan) => {
                        let plan = Arc::new(plan);
                        this.before = Some(plan.clone());
                        Loadable::Ready(Found::new(plan))
                    }
                    Err(error) => Loadable::Failed(describe(error)),
                };
                cx.notify();
            });
        });
    }

    fn look_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look(Duration::ZERO, window, cx);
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

    fn plan(&self) -> Option<&Arc<MovePlan>> {
        match &self.found {
            Loadable::Ready(found) => Some(found.plan()),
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
        } else if self.plan().is_some() && self.typed_name(cx).is_ok() {
            Ready::Yes
        } else {
            Ready::No
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) -> Option<Move> {
        let op = Move::new(
            self.pack.name.clone(),
            self.typed_name(cx).ok()?,
            self.plan()?.clone(),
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
}
