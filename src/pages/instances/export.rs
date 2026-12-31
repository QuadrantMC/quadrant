//! The dialog that asks what goes into an export for Prism Launcher.

use std::{cell::Cell, collections::BTreeSet};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, accesskit::Toggled, div, rems,
};
use gpui_component::{
    WindowExt as _, h_flex,
    scroll::{Scrollbar, ScrollbarMode},
    v_flex,
};
use quadrant_core::{
    error::ErrorCode,
    fs::file_name_for,
    launcher::{
        instance::Instance,
        to_prism::{ExportChoice, ExportChoices, ExportPart, LostSetting},
    },
};
use quadrant_host::launcher::GiveUp;

use super::ui;
use crate::{
    backend::Backend,
    dialog::{Ask, Ready},
    i18n::{describe, t, t_with},
    instances::Op,
    loadable::Loadable,
    ops::InFlight,
    pages::{dialog_choice, installed_content::format_size},
    snackbar::{self, SnackbarKind},
    widgets,
};

pub struct ExportForm {
    id: String,
    name: String,
    choices: Loadable<ExportChoices>,
    ticked: BTreeSet<ExportPart>,
    _looking: Task<()>,
    /// Dropping the task leaves the host at it.
    stop_looking: GiveUp,
    /// Of the form, which has it at first: on a tick or on Cancel, Enter would
    /// press that one instead of confirming.
    focus: FocusHandle,
    rows: Vec<FocusHandle>,
    /// The row the keyboard was last on.
    reached: Option<usize>,
    scroll: ScrollHandle,
}

impl ExportForm {
    fn new(instance: &Instance, cx: &mut Context<Self>) -> Self {
        let id = instance.id().to_string();
        let stop_looking = GiveUp::default();
        let (asked, stop) = (id.clone(), stop_looking.clone());
        let task = Backend::global(cx).run(cx, |host| async move {
            host.launcher().export_choices(&asked, stop).await
        });
        cx.on_app_quit(|this, _| {
            this.stop_looking.now();
            async {}
        })
        .detach();
        Self {
            id,
            name: instance.name.clone(),
            choices: Loadable::Loading,
            ticked: BTreeSet::new(),
            _looking: cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| this.found(result, cx));
            }),
            stop_looking,
            focus: cx.focus_handle(),
            rows: Vec::new(),
            reached: None,
            scroll: ScrollHandle::new(),
        }
    }

    fn found(&mut self, result: anyhow::Result<ExportChoices>, cx: &mut Context<Self>) {
        self.choices = Loadable::from_result(result);
        let usual = self.parts().iter().map(|choice| &choice.part);
        self.ticked = usual.filter(|part| part.is_usual()).cloned().collect();
        let rows = self.parts().iter();
        self.rows = rows.map(|_| cx.focus_handle().tab_stop(true)).collect();
        cx.notify();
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
    pub(super) fn sum(&self) -> SharedString {
        let ticked = self.parts().iter();
        let ticked = ticked.filter(|choice| self.ticked.contains(&choice.part));
        let size = format_size(ticked.map(|choice| choice.bytes).sum());
        t_with("exportSize", &[("size", &size)])
    }

    fn render_row(&self, ix: usize, choice: &ExportChoice, cx: &mut Context<Self>) -> AnyElement {
        let part = choice.part.clone();
        let (label, hint) = words(&part);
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
                    .children(hint.map(ui::hint)),
            )
            .children(size)
            .into_any_element()
    }

    fn render_parts(
        &self,
        choices: &ExportChoices,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = choices.parts.len();
        let every = (count > 1).then(|| {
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
            widgets::tick_row("every", label, state)
                .on_click(cx.listener(|this, _, _, cx| this.tick_all(cx)))
                .debug_selector(|| "export-every".into())
                .child(title)
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::BOLD)
                        .child(self.sum()),
                )
        });
        let parts = choices.parts.iter().enumerate();
        let rows: Vec<_> = parts
            .map(|(ix, choice)| self.render_row(ix, choice, cx))
            .collect();
        // The heading, what is lost and the buttons stay in a small window.
        let rem = window.rem_size();
        let around = rems(22. + 5. * choices.loses.len() as f32).to_pixels(rem);
        let room = window.viewport_size().height - around;
        let rows = v_flex()
            .id("export-parts")
            .debug_selector(|| "export-parts".into())
            .max_h(room.clamp(rems(6.).to_pixels(rem), rems(26.).to_pixels(rem)))
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .pr_3()
            .children(rows);
        // It stays, because a list that ends between two rows looks like all of it.
        let bar = Scrollbar::vertical(&self.scroll)
            .id("export-scrollbar")
            .mode(ScrollbarMode::Always)
            .viewport_from_layout();
        let bar = div().absolute().inset_0().child(bar);
        v_flex()
            .children(every.map(|every| div().pr_3().child(every)))
            .child(div().relative().child(rows).child(bar))
            .into_any_element()
    }
}

impl Drop for ExportForm {
    fn drop(&mut self) {
        self.stop_looking.now();
    }
}

/// What a part is called, and what the name doesn't say.
fn words(part: &ExportPart) -> (SharedString, Option<SharedString>) {
    let label = match part {
        ExportPart::Settings => return (t("exportSettings"), Some(t("exportSettingsHint"))),
        ExportPart::Commands => return (t("exportCommands"), Some(t("exportCommandsHint"))),
        ExportPart::World(name) => t_with("exportWorld", &[("name", name)]),
        ExportPart::Mods => t("mods"),
        ExportPart::Config => t("exportConfig"),
        ExportPart::ResourcePacks => t("contentResourcePacks"),
        ExportPart::ShaderPacks => t("contentShaders"),
        ExportPart::Screenshots => t("exportScreenshots"),
        ExportPart::GameOptions => t("exportGameOptions"),
        ExportPart::Other(name) => name.clone().into(),
    };
    (label, None)
}

impl Render for ExportForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Tab goes on to rows that are out of view.
        let reached = self.rows.iter().position(|row| row.is_focused(window));
        if std::mem::replace(&mut self.reached, reached) != reached
            && let Some(row) = reached
        {
            self.scroll.scroll_to_item(row);
        }
        let parts = match &self.choices {
            Loadable::Idle | Loadable::Loading => h_flex()
                .justify_center()
                .child(widgets::spinner())
                .into_any_element(),
            Loadable::Failed(error) => widgets::note(error.clone()).into_any_element(),
            Loadable::Ready(choices) => self.render_parts(choices, window, cx),
        };
        v_flex()
            .track_focus(&self.focus)
            .gap_4()
            .child(ui::hint(t("exportInstanceHint")))
            // The ticks line up with the text above, and the rows reach out
            // around them.
            .child(div().mx(rems(-0.5)).child(parts))
    }
}

/// Asks what to export of the instance and where to, then exports it.
pub fn open(instance: &Instance, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| ExportForm::new(instance, cx));
    open_with(form, window, cx);
}

pub(super) fn open_with(form: Entity<ExportForm>, window: &mut Window, cx: &mut App) {
    let title = t_with("exportInstanceTitle", &[("name", &form.read(cx).name)]);
    let (shown, looked, loses) = (form.clone(), form.clone(), form.clone());
    let opening = Cell::new(true);
    let notes = move |cx: &App| {
        let Loadable::Ready(choices) = &loses.read(cx).choices else {
            return Vec::new();
        };
        let lost = choices.loses.iter().map(|lost| match lost {
            LostSetting::GameArguments => t("exportLosesArguments"),
            LostSetting::Java => t("exportLosesJava"),
        });
        lost.map(widgets::note).collect()
    };
    Ask::new(title, t("export"))
        .of_launcher()
        .notes(notes)
        .open_form(
            move |window, cx| {
                if opening.take() {
                    let focus = shown.read(cx).focus.clone();
                    focus.focus(window, cx);
                }
                shown.clone()
            },
            move |cx| match looked.read(cx).choices {
                Loadable::Ready(_) => Ready::Yes,
                Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => Ready::No,
            },
            move |dialog, window, cx| {
                window.close_dialog_by_id(dialog, cx);
                let form = form.read(cx);
                ask_where(form.id.clone(), &form.name, form.ticked.clone(), cx);
            },
            window,
            cx,
        );
}

fn ask_where(id: String, name: &str, parts: BTreeSet<ExportPart>, cx: &App) {
    let folder = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_default();
    let chosen = cx.prompt_for_new_path(&folder, Some(&file_name_for(name, ".zip")));
    cx.spawn(async move |cx| match dialog_choice(chosen.await) {
        Ok(Some(to)) => {
            let export = Op::Export {
                id,
                parts,
                to,
                give_up: GiveUp::default(),
            };
            cx.update(|cx| {
                // The game can have been started while the file was chosen.
                if !InFlight::start(export, cx) {
                    snackbar::show(cx, SnackbarKind::Error, describe(ErrorCode::Busy.into()));
                }
            });
        }
        Ok(None) => {}
        Err(error) => cx.update(|cx| {
            snackbar::show(cx, SnackbarKind::Error, describe(error));
        }),
    })
    .detach();
}
