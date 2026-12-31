//! The part of the Settings page that copies Prism Launcher's instances into
//! Quadrant's: which there are, how much room each takes, and the import of the
//! ticked ones.

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    Window, accesskit::Toggled, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{
    events::{HostEvent, ImportProgress},
    launcher::instance::Instance,
};
use quadrant_host::launcher::{GiveUp, PrismChoice};

use super::ui;
use crate::{
    backend::Backend,
    events::HostEvents,
    i18n::{t, t_count, t_with},
    instances::{Import, mismatch},
    launcher,
    loadable::{Loadable, Reload},
    ops::{self, Ended, InFlight},
    pages::installed_content::format_size,
    theme::{self, Tone},
    widgets,
};

/// Folded until it is asked for: most people import once, and to measure the
/// instances takes a while.
pub struct PrismImport {
    is_open: bool,
    list: Loadable<Vec<PrismChoice>>,
    reading: Reload,
    /// By id. Those that are missing haven't been measured yet.
    sizes: HashMap<String, Loadable<u64>>,
    measuring: Task<()>,
    /// Dropping the task leaves the host at it.
    stop_measuring: GiveUp,
    ticked: HashSet<String>,
    ops: Entity<InFlight<Import>>,
    /// Of the running import, once it copies.
    progress: Option<ImportProgress>,
}

impl PrismImport {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let ops = InFlight::follow(cx);
        cx.subscribe(&ops, |this: &mut Self, _, ended: &Ended<Import>, cx| {
            this.progress = None;
            if let Ok(imported) = &ended.result {
                let made = imported.made.iter().filter_map(Instance::prism_instance);
                for id in made {
                    this.ticked.remove(id);
                }
            }
            this.refresh(cx);
        })
        .detach();
        cx.subscribe(&HostEvents::global(cx), |this, _, event: &HostEvent, cx| {
            if let HostEvent::PrismImport(progress) = event {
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

    /// Reads the instances again, which may have changed in Prism Launcher.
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
        let task =
            Backend::global(cx).run(cx, |host| async move { host.launcher().prism_instances() });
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

    pub(super) fn all(&self) -> &[PrismChoice] {
        match &self.list {
            Loadable::Ready(list) => list,
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => &[],
        }
    }

    /// The ids of those that can be ticked.
    fn importable(&self) -> HashSet<String> {
        let can = self.all().iter().filter(|each| can_import(each));
        can.map(|each| each.game.id.clone()).collect()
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
        let ids: Vec<_> = can.map(|each| each.game.id.clone()).collect();
        self.measuring = cx.spawn(async move |this, cx| {
            for id in ids {
                let (asked, stop) = (id.clone(), stop.clone());
                let task = this.update(cx, |_, cx| {
                    Backend::global(cx).run(cx, move |host| async move {
                        host.launcher().prism_size(&asked, stop).await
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

    fn tick(&mut self, id: String, cx: &mut Context<Self>) {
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
        let ticked = self.all().iter().map(|each| each.game.id.clone());
        let ids: Vec<_> = ticked.filter(|id| self.ticked.contains(id)).collect();
        if !ids.is_empty() {
            let give_up = GiveUp::default();
            InFlight::start(Import { ids, give_up }, cx);
        }
    }

    /// What the size of the instance `id` is as text, or none while it is
    /// measured.
    pub(super) fn size(&self, id: &str) -> Option<SharedString> {
        match self.sizes.get(id)? {
            Loadable::Ready(size) => Some(format_size(*size).into()),
            Loadable::Failed(_) => Some(t("prismImportSizeUnknown")),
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
        t_count("prismImportChosen", sizes.len(), &[("size", &size)])
    }

    fn render_row(&self, choice: &PrismChoice, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette();
        let game = &choice.game;
        let id = game.id.clone();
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
            .children(choice.is_imported.then(|| {
                part(t("prismImportedBefore"))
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
            .when(!can, |this| {
                this.child(widgets::hint(t("prismImportNoVersion")))
            })
            .when(can && game.loses_parts, |this| {
                this.child(widgets::note(t("prismImportLosesParts")))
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
                    move || format!("prism-size-{id}")
                })
                .into_any_element(),
            None => widgets::spinner().into_any_element(),
        };
        let state = Toggled::from(self.ticked.contains(&id));
        let selector = format!("prism-{id}");
        let row = SharedString::from(format!("instance-{id}"));
        widgets::tick_row(row, game.name.clone().into(), state)
            .on_click(cx.listener(move |this, _, _, cx| this.tick(id.clone(), cx)))
            .debug_selector(move || selector)
            .child(text)
            .child(size)
            .into_any_element()
    }

    fn render_list(&self, list: &[PrismChoice], cx: &mut Context<Self>) -> AnyElement {
        if list.is_empty() {
            return widgets::hint(t("prismImportNone"))
                .debug_selector(|| "prism-none".into())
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
                .debug_selector(|| "prism-every".into())
                .child(title)
        });
        let start = widgets::pill_button(
            "import-prism",
            Tone::Positive,
            t("prismImportStart"),
            None,
            cx,
        )
        .debug_selector(|| "import-prism".into())
        .px_6();
        let start = ops::opener(
            start,
            |_: &Import| true,
            |this: &mut Self, _, cx| this.start(cx),
            cx,
        )
        .map(widgets::disabled_when(self.ticked.is_empty()));
        let rows: Vec<_> = list.iter().map(|each| self.render_row(each, cx)).collect();
        v_flex()
            .gap_4()
            // The ticks line up with the text above, and the rows reach out
            // around them.
            .child(v_flex().mx(rems(-0.5)).children(every).children(rows))
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_4()
                    .when(!self.ticked.is_empty(), |this| {
                        this.child(div().font_weight(FontWeight::BOLD).child(self.sum()))
                    })
                    .child(start),
            )
            .into_any_element()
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
            None => (t("prismImportPreparing"), 0),
            Some(progress) => {
                let values = [
                    ("name", progress.name.as_str()),
                    ("done", &format_size(progress.bytes_done)),
                    ("size", &format_size(progress.bytes)),
                ];
                let text = t_with("prismImporting", &values);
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
            .p_5()
            .rounded(theme::radius_card())
            .map(theme::card)
            .bg(theme::palette().surface)
            .child(bar)
            .child(cancel);
        Some(card.into_any_element())
    }
}

/// Quadrant can't make an instance without a Minecraft version.
fn can_import(choice: &PrismChoice) -> bool {
    choice.game.minecraft_version.is_some()
}

impl Render for PrismImport {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        let (title, hint) = (t("prismImport"), t("prismImportHint"));
        let fold = ui::fold("prism-import", title, hint, self.is_open)
            .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)));
        let list = self.is_open.then(|| {
            let list = match &self.list {
                Loadable::Idle | Loadable::Loading => h_flex()
                    .justify_center()
                    .child(widgets::spinner())
                    .into_any_element(),
                Loadable::Failed(error) => widgets::note(error.clone()).into_any_element(),
                Loadable::Ready(list) => self.render_list(list, cx),
            };
            v_flex()
                .w_full()
                .gap_4()
                .p_5()
                .rounded(theme::radius_card())
                .map(theme::card)
                .bg(p.surface)
                .child(widgets::hint(t("prismImportStays")))
                .child(list)
        });
        v_flex()
            .my_4()
            .gap_4()
            .child(fold)
            .children(list)
            .children(self.render_progress(cx))
    }
}
