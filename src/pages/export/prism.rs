//! What goes into an export for Prism Launcher, which can have all that is in
//! the instance's folder.

use std::{collections::BTreeSet, path::PathBuf};

use gpui::{
    AnyElement, App, Context, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, Window, accesskit::Toggled, div, rems,
};
use gpui_component::{
    scroll::{Scrollbar, ScrollbarMode},
    v_flex,
};
use quadrant_core::{
    error::ErrorCode,
    launcher::to_prism::{ExportChoice, ExportChoices, ExportPart, LostSetting},
};
use quadrant_host::launcher::GiveUp;

use crate::{
    backend::Backend,
    i18n::{describe, t, t_with},
    instances::{Instances, Op, Outcome},
    loadable::Loadable,
    ops::InFlight,
    pages::{installed_content::format_size, pack_server, pack_ui::muted},
    theme, widgets,
};

pub struct PrismParts {
    id: String,
    /// The modpack that is exported, whose mods the instance has to have.
    pack: Option<String>,
    choices: Loadable<ExportChoices>,
    ticked: BTreeSet<ExportPart>,
    _looking: Task<()>,
    /// Dropping the task leaves the host at it.
    stop_looking: GiveUp,
    rows: Vec<FocusHandle>,
    /// The row the keyboard was last on.
    reached: Option<usize>,
    scroll: ScrollHandle,
}

/// Gives up the export for Prism Launcher that runs, if one does.
pub fn running(cx: &App) -> Option<GiveUp> {
    let mut found = None;
    InFlight::<Op>::is_any(cx, |op| {
        if let Op::Export { give_up, .. } = op {
            found = Some(give_up.clone());
        }
        found.is_some()
    });
    found
}

impl PrismParts {
    /// Of the instance `id`, which gets the mods of the modpack `pack` first if
    /// another one that is played with it was last.
    pub fn new(id: &str, pack: Option<&str>, cx: &mut Context<Self>) -> Self {
        let stop_looking = GiveUp::default();
        cx.on_app_quit(|this, _| {
            this.stop_looking.now();
            async {}
        })
        .detach();
        let mut this = Self {
            id: id.to_string(),
            pack: pack.map(str::to_string),
            choices: Loadable::Loading,
            ticked: BTreeSet::new(),
            _looking: Task::ready(()),
            stop_looking,
            rows: Vec::new(),
            reached: None,
            scroll: ScrollHandle::new(),
        };
        this.begin(cx);
        this
    }

    /// Also what "Try again" does: what failed can be the first step.
    fn begin(&mut self, cx: &mut Context<Self>) {
        let instances = Instances::global(cx);
        let info = instances.read(cx).get(&self.id);
        let has = info.and_then(|info| info.modpack.clone());
        match self.pack.clone().filter(|_| has != self.pack) {
            Some(pack) => self.place(pack, cx),
            None => self.look(cx),
        }
    }

    fn place(&mut self, pack: String, cx: &mut Context<Self>) {
        let place = Op::PlaceModpack {
            pack,
            to: Some(self.id.clone()),
            take_game: false,
            bind: None,
        };
        let this = cx.weak_entity();
        let then = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
            let _ = this.update(cx, |this, cx| match result {
                Ok(_) => this.look(cx),
                Err(error) => this.fail(error.clone(), cx),
            });
        };
        self.choices = Loadable::Loading;
        cx.notify();
        if !InFlight::start_then(place, then, cx) {
            self.fail(describe(ErrorCode::Busy.into()), cx);
        }
    }

    fn fail(&mut self, error: SharedString, cx: &mut Context<Self>) {
        self.choices = Loadable::Failed(error);
        cx.notify();
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let (asked, stop) = (self.id.clone(), self.stop_looking.clone());
        let task = Backend::global(cx).run(cx, |host| async move {
            host.launcher().export_choices(&asked, stop).await
        });
        self.choices = Loadable::Loading;
        self._looking = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| this.found(result, cx));
        });
    }

    fn found(&mut self, result: anyhow::Result<ExportChoices>, cx: &mut Context<Self>) {
        self.choices = Loadable::from_result(result);
        let usual = self.parts().iter().map(|choice| &choice.part);
        self.ticked = usual.filter(|part| part.is_usual()).cloned().collect();
        let rows = self.parts().iter();
        self.rows = rows.map(|_| cx.focus_handle().tab_stop(true)).collect();
        cx.notify();
    }

    pub fn is_ready(&self) -> bool {
        matches!(self.choices, Loadable::Ready(_))
    }

    /// The export of the ticked parts.
    pub fn op(&self, to: PathBuf) -> Op {
        Op::Export {
            id: self.id.clone(),
            pack: self.pack.clone(),
            parts: self.ticked.clone(),
            to,
            give_up: GiveUp::default(),
        }
    }

    fn parts(&self) -> &[ExportChoice] {
        match &self.choices {
            Loadable::Ready(choices) => &choices.parts,
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => &[],
        }
    }

    fn tick(&mut self, part: ExportPart, cx: &mut Context<Self>) {
        if !self.ticked.remove(&part) {
            self.ticked.insert(part);
        }
        cx.notify();
    }

    fn tick_all(&mut self, cx: &mut Context<Self>) {
        let all = self.parts().iter().map(|choice| choice.part.clone());
        let all: BTreeSet<_> = all.collect();
        self.ticked = if self.ticked == all {
            BTreeSet::new()
        } else {
            all
        };
        cx.notify();
    }

    /// How much the files of the ticked parts take.
    fn sum(&self) -> SharedString {
        let ticked = self.parts().iter();
        let ticked = ticked.filter(|choice| self.ticked.contains(&choice.part));
        let size = format_size(ticked.map(|choice| choice.bytes).sum());
        t_with("exportSize", &[("size", &size)])
    }

    fn render_row(&self, ix: usize, choice: &ExportChoice, cx: &mut Context<Self>) -> AnyElement {
        let part = choice.part.clone();
        let (label, mut hint) = words(&part);
        if part == ExportPart::ModpackServer
            && let Loadable::Ready(choices) = &self.choices
            && let Some(server) = &choices.server
        {
            let about = t("exportServerHint");
            hint = Some(format!("{}. {about}", pack_server::in_words(server)).into());
        }
        let state = Toggled::from(self.ticked.contains(&part));
        let size = (choice.bytes > 0).then(|| {
            div()
                .flex_shrink_0()
                .text_sm()
                .child(format_size(choice.bytes))
        });
        let selector = format!("export-{part:?}");
        let title = div()
            .font_weight(FontWeight::BOLD)
            .truncate()
            .child(label.clone());
        widgets::tick_row(("part", ix), label, state)
            .on_click(cx.listener(move |this, _, _, cx| this.tick(part.clone(), cx)))
            .debug_selector(move || selector)
            .track_focus(&self.rows[ix])
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(title)
                    .children(hint.map(muted)),
            )
            .children(size)
            .into_any_element()
    }

    fn render_every(&self, count: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = match self.ticked.len() {
            0 => Toggled::False,
            ticked if ticked < count => Toggled::Mixed,
            _ => Toggled::True,
        };
        let label = t("installedContentSelectAll");
        let title = div()
            .flex_1()
            .font_weight(FontWeight::BOLD)
            .child(label.clone());
        let sum = div()
            .flex_shrink_0()
            .font_weight(FontWeight::BOLD)
            .child(self.sum());
        widgets::tick_row("every", label, state)
            .on_click(cx.listener(|this, _, _, cx| this.tick_all(cx)))
            .debug_selector(|| "export-every".into())
            .child(title)
            .child(sum)
    }

    fn render_parts(&self, choices: &ExportChoices, cx: &mut Context<Self>) -> AnyElement {
        let count = choices.parts.len();
        let every = (count > 1).then(|| self.render_every(count, cx));
        let parts = choices.parts.iter().enumerate();
        let rows: Vec<_> = parts
            .map(|(ix, choice)| self.render_row(ix, choice, cx))
            .collect();
        let lost = choices.loses.iter().map(|lost| {
            let text = match lost {
                LostSetting::GameArguments => t("exportLosesArguments"),
                LostSetting::Java => t("exportLosesJava"),
            };
            let text = muted(text).text_color(theme::palette().warning_text);
            text.flex_shrink_0().px_2().pb_2()
        });
        let rows = v_flex()
            .id("export-parts")
            .debug_selector(|| "export-parts".into())
            // It shrinks to what the window has left.
            .min_h_0()
            .max_h(rems(26.))
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .pr_3()
            // At the top, where they are seen however long the list is.
            .children(lost)
            .children(rows);
        // It stays, because a list that ends between two rows looks like all of it.
        let bar = Scrollbar::vertical(&self.scroll)
            .id("export-scrollbar")
            .mode(ScrollbarMode::Always)
            .viewport_from_layout();
        let bar = div().absolute().inset_0().child(bar);
        v_flex()
            // The ticks line up with the title, and the rows reach out around
            // them.
            .mx(rems(-0.5))
            .min_h_0()
            .children(every.map(|every| div().flex_shrink_0().pr_3().child(every)))
            .child(v_flex().relative().min_h_0().child(rows).child(bar))
            .into_any_element()
    }
}

impl Drop for PrismParts {
    fn drop(&mut self) {
        self.stop_looking.now();
    }
}

/// What a part is called, and what the name doesn't say.
pub fn words(part: &ExportPart) -> (SharedString, Option<SharedString>) {
    let label = match part {
        ExportPart::Settings => return (t("exportSettings"), Some(t("exportSettingsHint"))),
        ExportPart::Commands => return (t("exportCommands"), Some(t("exportCommandsHint"))),
        ExportPart::WorldBackups => {
            return (t("exportWorldBackups"), Some(t("exportWorldBackupsHint")));
        }
        ExportPart::World(name) => t_with("exportWorld", &[("name", name)]),
        ExportPart::Mods => t("mods"),
        ExportPart::Config => t("exportConfig"),
        ExportPart::ResourcePacks => t("contentResourcePacks"),
        ExportPart::ShaderPacks => t("contentShaders"),
        ExportPart::Screenshots => t("exportScreenshots"),
        ExportPart::ModpackServer => t("packServerTitle"),
        ExportPart::GameOptions => {
            return (t("exportGameOptions"), Some(t("exportGameOptionsHint")));
        }
        ExportPart::Other(name) => name.clone().into(),
    };
    (label, None)
}

impl Render for PrismParts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Tab goes on to rows that are out of view.
        let reached = self.rows.iter().position(|row| row.is_focused(window));
        if std::mem::replace(&mut self.reached, reached) != reached
            && let Some(row) = reached
        {
            let notes = match &self.choices {
                Loadable::Ready(choices) => choices.loses.len(),
                _ => 0,
            };
            self.scroll.scroll_to_item(notes + row);
        }
        match &self.choices {
            Loadable::Idle | Loadable::Loading => {
                super::waiting(super::is_low(window)).into_any_element()
            }
            Loadable::Failed(error) => {
                super::failed(error, cx.listener(|this, _, _, cx| this.begin(cx)), cx)
                    .into_any_element()
            }
            Loadable::Ready(choices) => self.render_parts(choices, cx),
        }
    }
}
