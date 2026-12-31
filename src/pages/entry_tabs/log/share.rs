//! Sharing a log as a link: what that means, and word for word what is sent,
//! before anything is.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Task, Toggled,
    Window, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{WindowExt as _, v_flex};
use quadrant_core::launcher::{logs, share::Preview};

use super::op::Op;
use crate::{
    backend::Backend,
    dialog::{Ask, Ready},
    i18n::{t, t_count},
    loadable::Loadable,
    ops::InFlight,
    pages::muted,
    theme::{self, Tone},
    widgets::{self, LogText},
};

/// Asks whether to share the instance's `run`. `has_report` is whether there is
/// the report of a crash to send along.
pub fn open(id: String, run: String, has_report: bool, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| ShareForm::new(id, run, has_report, cx));
    let (body, ready, sent) = (form.clone(), form.clone(), form);
    Ask::new(t("shareLogTitle"), t("shareLogConfirm"))
        .of_launcher()
        .open_form(
            move |_, _| body.clone(),
            move |cx| ready.read(cx).ready(cx),
            move |dialog, window, cx| {
                let form = sent.read(cx);
                let Loadable::Ready(preview) = &form.preview else {
                    return;
                };
                let op = Op::Share {
                    id: form.id.clone(),
                    run: form.run.clone(),
                    preview: preview.clone(),
                };
                let handle = window.window_handle();
                let close = move |result: &Result<_, _>, cx: &mut App| {
                    if result.is_ok() {
                        let _ = handle.update(cx, |_, window, cx| {
                            window.close_dialog_by_id(dialog, cx);
                        });
                    }
                };
                InFlight::start_then(op, close, cx);
            },
            window,
            cx,
        );
}

pub struct ShareForm {
    id: String,
    run: String,
    has_report: bool,
    with_report: bool,
    /// What is sent, as the host has cleaned it.
    preview: Loadable<Arc<Preview>>,
    reading: Task<()>,
    /// Whether that is on show, in `text`.
    is_open: bool,
    text: Entity<LogText>,
}

impl ShareForm {
    fn new(id: String, run: String, has_report: bool, cx: &mut Context<Self>) -> Self {
        InFlight::<Op>::follow(cx);
        let mut this = Self {
            id,
            run,
            has_report,
            with_report: has_report,
            preview: Loadable::Loading,
            reading: Task::ready(()),
            is_open: false,
            text: cx.new(LogText::new),
        };
        this.read(cx);
        this
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        // What was read before isn't what would be sent now.
        self.preview = Loadable::Loading;
        let (id, run, with_report) = (self.id.clone(), self.run.clone(), self.with_report);
        let task = Backend::global(cx).run(cx, move |host| async move {
            let preview = host.launcher().preview_share(&id, &run, with_report);
            let preview = preview.await?;
            let lines = logs::lines(preview.text());
            Ok((Arc::new(preview), lines))
        });
        self.reading = cx.spawn(async move |this, cx| {
            let read = task.await;
            let _ = this.update(cx, |this, cx| {
                this.preview = Loadable::from_result(read.map(|(preview, lines)| {
                    this.text.update(cx, |text, cx| text.show_start(lines, cx));
                    preview
                }));
                cx.notify();
            });
        });
    }

    fn ready(&self, cx: &App) -> Ready {
        if InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Share { .. })) {
            return Ready::Working;
        }
        match &self.preview {
            Loadable::Ready(preview) if !preview.is_empty() => Ready::Yes,
            _ => Ready::No,
        }
    }

    fn render_sent(&self, window: &Window) -> impl IntoElement + use<> {
        let p = theme::palette();
        // The rest of the dialog has to fit the window as well.
        let rem = window.rem_size();
        let free = window.viewport_size().height - rems(27.) * rem;
        let height = free.max(rems(6.) * rem).min(rems(15.) * rem);
        let about = match &self.preview {
            Loadable::Ready(preview) => {
                let facts = preview.facts().iter();
                let facts: Vec<_> = facts
                    .map(|fact| format!("{} {}", fact.label, fact.value))
                    .collect();
                let mut about = facts.join(" · ");
                if preview.left_out() > 0 {
                    let left_out = t_count("shareLogLeftOut", preview.left_out(), &[]);
                    about.push_str(&format!(" · {left_out}"));
                }
                about
            }
            _ => String::new(),
        };
        v_flex()
            .gap_2()
            .child(muted(about).min_h(rems(1.25)))
            .child(
                div()
                    .debug_selector(|| "share-preview".into())
                    .h(height)
                    .py_2()
                    .overflow_hidden()
                    .rounded(theme::radius_tile())
                    .bg(p.page)
                    .child(self.text.clone()),
            )
    }
}

impl Render for ShareForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_sharing = self.ready(cx) == Ready::Working;
        let report = self.has_report.then(|| {
            let state = Toggled::from(self.with_report);
            widgets::tick_row("share-report", t("shareLogReport"), state)
                .debug_selector(|| "share-report".into())
                .mx(px(-8.))
                .w_auto()
                .child(t("shareLogReport"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !is_sharing {
                        this.with_report = !this.with_report;
                        this.read(cx);
                        cx.notify();
                    }
                }))
        });
        let label = match self.is_open {
            true => t("shareLogHide"),
            false => t("shareLogShow"),
        };
        let see = widgets::small_pill_button("see-sent", Tone::Control, label, None, cx)
            .debug_selector(|| "see-sent".into())
            .on_click(cx.listener(|this, _, _, cx| {
                this.is_open = !this.is_open;
                cx.notify();
            }));
        let problem = match &self.preview {
            Loadable::Failed(error) => Some(error.clone()),
            Loadable::Ready(preview) if preview.is_empty() => Some(t("shareLogEmpty")),
            _ => None,
        };
        let problem = problem.map(|problem| {
            div()
                .text_color(theme::palette().text_danger)
                .child(problem)
        });
        v_flex()
            .gap_4()
            .child(t("shareLogText"))
            // What is sent says it better, and needs the room.
            .when(!self.is_open, |form| {
                form.child(muted(t("shareLogPrivacy")))
            })
            .children(report)
            .children(problem)
            .child(div().flex().child(see))
            .when(self.is_open, |form| form.child(self.render_sent(window)))
    }
}
