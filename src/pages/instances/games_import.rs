//! The part of the Settings page that copies the games of Prism Launcher and
//! Minecraft Launcher into Quadrant's instances: which there are, how much room
//! each takes, and the import of the ticked ones. [`offer`] asks for the same in
//! a dialog.

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, accesskit::Toggled, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::{
    error::ErrorCode,
    events::{HostEvent, ImportProgress},
    launcher::instance::{GameId, Instance},
};
use quadrant_host::launcher::{GameChoice, GiveUp};

use crate::{
    backend::Backend,
    dialog::{self, Ask, Ready},
    events::HostEvents,
    i18n::{t, t_count, t_with},
    instances::{Import, mismatch},
    launcher,
    loadable::{Loadable, Reload},
    ops::{self, Ended, InFlight},
    pages::{installed_content::format_size, setting_rows},
    theme::{self, Tone},
    widgets,
};

/// Folded until it is asked for: most people import once, and to measure the
/// instances takes a while.
pub struct GamesImport {
    is_open: bool,
    list: Loadable<Vec<GameChoice>>,
    reading: Reload,
    /// By id. Those that are missing haven't been measured yet.
    sizes: HashMap<GameId, Loadable<u64>>,
    measuring: Task<()>,
    /// Dropping the task leaves the host at it.
    stop_measuring: GiveUp,
    ticked: HashSet<GameId>,
    ops: Entity<InFlight<Import>>,
    /// Of the running import, once it copies.
    progress: Option<ImportProgress>,
}

impl GamesImport {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let ops = InFlight::follow(cx);
        cx.subscribe(&ops, |this: &mut Self, _, ended: &Ended<Import>, cx| {
            this.progress = None;
            if let Ok(imported) = &ended.result {
                let made = imported.made.iter().filter_map(Instance::copy_of);
                for id in made {
                    this.ticked.remove(&id);
                }
            }
            this.refresh(cx);
        })
        .detach();
        cx.subscribe(&HostEvents::global(cx), |this, _, event: &HostEvent, cx| {
            if let HostEvent::GameImport(progress) = event {
                this.progress = Some(progress.clone());
                cx.notify();
            }
        })
        .detach();
        // The process ends only once the host is done with it.
        cx.on_app_quit(|this, _| {
            this.stop_measuring();
            async {}
        })
        .detach();
        cx.on_release(|this, _| this.stop_measuring()).detach();
        Self {
            is_open: false,
            list: Loadable::Idle,
            reading: Reload::default(),
            sizes: HashMap::new(),
            measuring: Task::ready(()),
            stop_measuring: GiveUp::default(),
            ticked: HashSet::new(),
            ops,
            progress: None,
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.is_open = !self.is_open;
        if self.is_open {
            self.refresh(cx);
        } else {
            self.stop_measuring();
        }
        cx.notify();
    }

    /// Reads the games again, which may have changed in their launchers.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.is_open && launcher::is_shown(cx) && self.reading.ask() {
            self.start_read(cx);
        }
    }

    /// The same for the instances of another folder.
    pub fn start_over(&mut self, cx: &mut Context<Self>) {
        self.list = Loadable::Idle;
        self.sizes.clear();
        self.ticked.clear();
        self.stop_measuring();
        self.reading = Reload::default();
        self.refresh(cx);
        cx.notify();
    }

    fn start_read(&mut self, cx: &mut Context<Self>) {
        self.list.reload();
        let task = Backend::global(cx).run(cx, |host| async move { host.launcher().other_games() });
        self.reading.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.list = Loadable::from_result(result);
                let can = this.importable();
                this.ticked.retain(|id| can.contains(id));
                this.sizes.retain(|id, _| can.contains(id));
                if this.is_open {
                    this.measure(cx);
                }
                cx.notify();
                if this.reading.landed() {
                    this.start_read(cx);
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn all(&self) -> &[GameChoice] {
        match &self.list {
            Loadable::Ready(list) => list,
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => &[],
        }
    }

    /// The ids of those that can be ticked.
    fn importable(&self) -> HashSet<GameId> {
        let can = self.all().iter().filter(|each| can_import(each));
        can.map(|each| each.id.clone()).collect()
    }

    fn stop_measuring(&mut self) {
        self.stop_measuring.now();
        self.measuring = Task::ready(());
    }

    /// Finds out the sizes one after the other, as the disk is what takes time.
    fn measure(&mut self, cx: &mut Context<Self>) {
        self.stop_measuring();
        self.stop_measuring = GiveUp::default();
        let stop = self.stop_measuring.clone();
        let can = self.all().iter().filter(|each| can_import(each));
        let ids: Vec<_> = can.map(|each| each.id.clone()).collect();
        self.measuring = cx.spawn(async move |this, cx| {
            for id in ids {
                let (asked, stop) = (id.clone(), stop.clone());
                let task = this.update(cx, |_, cx| {
                    Backend::global(cx).run(cx, move |host| async move {
                        host.launcher().other_game_size(&asked, stop).await
                    })
                });
                let Ok(task) = task else {
                    return;
                };
                let size = Loadable::from_result(task.await);
                let _ = this.update(cx, |this, cx| {
                    this.sizes.insert(id, size);
                    cx.notify();
                });
            }
        });
    }

    fn tick(&mut self, id: GameId, cx: &mut Context<Self>) {
        if !self.ticked.remove(&id) {
            self.ticked.insert(id);
        }
        cx.notify();
    }

    fn tick_all(&mut self, cx: &mut Context<Self>) {
        let all = self.importable();
        self.ticked = if self.ticked == all {
            HashSet::new()
        } else {
            all
        };
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let ticked = self.all().iter().map(|each| each.id.clone());
        let ids: Vec<_> = ticked.filter(|id| self.ticked.contains(id)).collect();
        if !ids.is_empty() {
            let give_up = GiveUp::default();
            InFlight::start(Import { ids, give_up }, cx);
        }
    }

    /// What the size of the instance `id` is as text, or none while it is
    /// measured.
    pub(super) fn size(&self, id: &GameId) -> Option<SharedString> {
        match self.sizes.get(id)? {
            Loadable::Ready(size) => Some(format_size(*size).into()),
            Loadable::Failed(_) => Some(t("gamesImportSizeUnknown")),
            Loadable::Idle | Loadable::Loading => None,
        }
    }

    /// How many are ticked and what they take together, as far as it is known.
    pub(super) fn sum(&self) -> SharedString {
        let sizes = self.ticked.iter().map(|id| self.sizes.get(id));
        let sizes: Vec<_> = sizes.collect();
        let known = sizes.iter().filter_map(|size| match size {
            Some(Loadable::Ready(size)) => Some(*size),
            _ => None,
        });
        let known_count = known.clone().count();
        let mut size = format_size(known.sum());
        if known_count < sizes.len() {
            size.push_str(" + …");
        }
        t_count("gamesImportChosen", sizes.len(), &[("size", &size)])
    }

    fn render_row(&self, choice: &GameChoice, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette();
        let game = &choice.game;
        let id = choice.id.clone();
        let can = can_import(choice);
        let facts = game.minecraft_version.as_ref().map(|version| {
            let loader = game.loader.as_ref().map(|loader| loader.kind);
            mismatch::game(loader, version)
        });
        let part = |text: SharedString| div().max_w_full().truncate().child(text);
        let modpack = game.modpack.as_ref();
        let modpack = modpack.map(|name| t_with("instanceModpack", &[("name", name)]));
        let facts = h_flex()
            .flex_wrap()
            .gap_x_3()
            .text_sm()
            .text_color(p.text_muted)
            .children(facts.map(part))
            .children(modpack.map(part))
            .child(part(match &choice.id {
                GameId::Prism(_) => "Prism Launcher".into(),
                GameId::Minecraft(_) => "Minecraft Launcher".into(),
            }))
            .children(choice.is_imported.then(|| {
                part(t("gamesImportedBefore"))
                    .text_color(p.text)
                    .debug_selector({
                        let id = id.clone();
                        move || format!("imported-before-{id}")
                    })
            }));
        let text = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .truncate()
                    .child(game.name.clone()),
            )
            .child(facts)
            .children(game.obstacle().map(|obstacle| {
                widgets::hint(match obstacle {
                    ErrorCode::GameVersionMissing => t("gamesImportNoVersion"),
                    other => t(other.key()),
                })
            }))
            .children(
                game.sharing_with
                    .as_ref()
                    .filter(|_| can)
                    .map(|other| widgets::hint(t_with("gamesImportShares", &[("name", other)]))),
            )
            .when(can && game.loses_parts, |this| {
                this.child(widgets::note(t("gamesImportLosesParts")))
            });
        if !can {
            // As far in as the names of those with a tick.
            return h_flex()
                .pl(rems(2.5))
                .pr_2()
                .py_2()
                .child(text)
                .into_any_element();
        }
        let size = match self.size(&id) {
            Some(size) => div()
                .flex_shrink_0()
                .text_sm()
                .child(size)
                .debug_selector({
                    let id = id.clone();
                    move || format!("size-{id}")
                })
                .into_any_element(),
            None => widgets::spinner().into_any_element(),
        };
        let state = Toggled::from(self.ticked.contains(&id));
        let selector = id.to_string();
        let row = SharedString::from(format!("instance-{id}"));
        widgets::tick_row(row, game.name.clone().into(), state)
            .on_click(cx.listener(move |this, _, _, cx| this.tick(id.clone(), cx)))
            .debug_selector(move || selector)
            .child(text)
            .child(size)
            .into_any_element()
    }

    /// The games with a tick each, or that there are none.
    fn render_choices(&self, list: &[GameChoice], cx: &mut Context<Self>) -> AnyElement {
        if list.is_empty() {
            return widgets::hint(t("gamesImportNone"))
                .debug_selector(|| "games-none".into())
                .into_any_element();
        }
        let count = list.iter().filter(|each| can_import(each)).count();
        let every = (count > 1).then(|| {
            let state = match self.ticked.len() {
                0 => Toggled::False,
                ticked if ticked < count => Toggled::Mixed,
                _ => Toggled::True,
            };
            let label = t("installedContentSelectAll");
            let title = div().font_weight(FontWeight::BOLD).child(label.clone());
            widgets::tick_row("every", label, state)
                .on_click(cx.listener(|this, _, _, cx| this.tick_all(cx)))
                .debug_selector(|| "games-every".into())
                .child(title)
        });
        let rows: Vec<_> = list.iter().map(|each| self.render_row(each, cx)).collect();
        // The ticks line up with the text above, and the rows reach out around
        // them.
        v_flex()
            .mx(rems(-0.5))
            .children(every)
            .children(rows)
            .into_any_element()
    }

    fn render_start(&self, cx: &mut Context<Self>) -> AnyElement {
        let start = widgets::pill_button(
            "import-games",
            Tone::Positive,
            t("gamesImportStart"),
            None,
            cx,
        )
        .debug_selector(|| "import-games".into())
        .px_6();
        let start = ops::opener(
            start,
            |_: &Import| true,
            |this: &mut Self, _, cx| this.start(cx),
            cx,
        )
        .map(widgets::disabled_when(self.ticked.is_empty()));
        h_flex()
            .flex_wrap()
            .justify_end()
            .gap_4()
            .when(!self.ticked.is_empty(), |this| {
                this.child(div().font_weight(FontWeight::BOLD).child(self.sum()))
            })
            .child(start)
            .into_any_element()
    }

    /// Shows `list` with a tick at all that most people want: what wasn't
    /// imported yet, and each world once.
    fn start_ticked(&mut self, list: Vec<GameChoice>, cx: &mut Context<Self>) {
        self.is_open = true;
        let usual = list.iter().filter(|each| is_usual(each));
        self.ticked = usual.map(|each| each.id.clone()).collect();
        self.list = Loadable::Ready(list);
        self.measure(cx);
    }

    /// Ticks all, or has them copied if `progress` says how far that is.
    #[cfg(feature = "screenshot")]
    pub fn preview(&mut self, progress: Option<ImportProgress>, cx: &mut Context<Self>) {
        self.ticked = self.importable();
        let import = progress.is_some().then(|| Import {
            ids: self.ticked.iter().cloned().collect(),
            give_up: GiveUp::default(),
        });
        self.progress = progress;
        self.ops.update(cx, |ops, cx| ops.preview(import, cx));
        cx.notify();
    }

    /// How far the running import is, with the way out of it.
    pub fn render_progress(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ops = self.ops.read(cx);
        let give_up = ops.iter().next()?.give_up.clone();
        let (text, percent) = match &self.progress {
            None => (t("gamesImportPreparing"), 0),
            Some(progress) => {
                let values = [
                    ("name", progress.name.as_str()),
                    ("done", &format_size(progress.bytes_done)),
                    ("size", &format_size(progress.bytes)),
                ];
                let text = t_with("gamesImporting", &values);
                (text, i32::from(progress.progress().percent()))
            }
        };
        let is_asked = give_up.is_asked();
        let cancel = widgets::pill_button("cancel-import", Tone::Control, t("cancel"), None, cx)
            .debug_selector(|| "cancel-import".into())
            .px_4()
            .map(widgets::disabled_when(is_asked))
            .on_click(cx.listener(move |_, _, _, cx| {
                give_up.now();
                cx.notify();
            }));
        let bar = v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(div().truncate().child(text))
            .child(widgets::progress_bar("import-progress", percent));
        let card = h_flex()
            .debug_selector(|| "import-progress".into())
            .w_full()
            .gap_4()
            .py_3()
            .text_sm()
            .child(bar)
            .child(cancel);
        Some(card.into_any_element())
    }
}

fn can_import(choice: &GameChoice) -> bool {
    choice.game.obstacle().is_none()
}

fn is_usual(choice: &GameChoice) -> bool {
    can_import(choice) && !choice.is_imported && choice.game.sharing_with.is_none()
}

/// Asks which of `list` to import, unless there is nothing new in it. `started`
/// runs once the import does.
pub fn offer(
    list: Vec<GameChoice>,
    started: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    if !list.iter().any(is_usual) {
        return;
    }
    let import = cx.new(|cx| {
        let mut import = GamesImport::new(cx);
        import.start_ticked(list, cx);
        import
    });
    let (shown, summed, asked, left) = (
        import.clone(),
        import.clone(),
        import.clone(),
        import.clone(),
    );
    let scroll = ScrollHandle::new();
    Ask::new(t("gamesImportOffer"), t("gamesImportStart"))
        .of_launcher()
        .on_cancel(move |_, cx| left.update(cx, |import, _| import.stop_measuring()))
        .open_form(
            move |window, cx| {
                let choices =
                    shown.update(cx, |import, cx| import.render_choices(import.all(), cx));
                let sum = summed.read(cx).sum();
                let list = div()
                    .id("games-offer")
                    .debug_selector(|| "games-offer".into())
                    // Leaves room for the text over it and the sum.
                    .max_h(dialog::room(window) - rems(8.).to_pixels(window.rem_size()))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .px_2()
                    .child(choices);
                v_flex()
                    .gap_3()
                    .child(t("gamesImportOfferText"))
                    .child(list)
                    .child(div().font_weight(FontWeight::BOLD).child(sum))
            },
            move |cx| match asked.read(cx).ticked.is_empty() {
                true => Ready::No,
                false => Ready::Yes,
            },
            move |dialog, window, cx| {
                import.update(cx, |import, cx| {
                    import.stop_measuring();
                    import.start(cx);
                });
                window.close_dialog_by_id(dialog, cx);
                started(window, cx);
            },
            window,
            cx,
        );
}

impl Render for GamesImport {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, hint) = (t("gamesImport"), t("gamesImportHint"));
        let fold = setting_rows::fold("games-import", title, hint, self.is_open)
            .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)));
        let list = self.is_open.then(|| {
            let list = match &self.list {
                Loadable::Idle | Loadable::Loading => h_flex()
                    .justify_center()
                    .child(widgets::spinner())
                    .into_any_element(),
                Loadable::Failed(error) => widgets::note(error.clone()).into_any_element(),
                Loadable::Ready(list) => v_flex()
                    .gap_4()
                    .child(self.render_choices(list, cx))
                    .when(!list.is_empty(), |this| this.child(self.render_start(cx)))
                    .into_any_element(),
            };
            setting_rows::below()
                .child(setting_rows::hint(t("gamesImportStays")))
                .child(list)
        });
        v_flex()
            .child(fold)
            .children(list)
            .children(self.render_progress(cx))
    }
}
