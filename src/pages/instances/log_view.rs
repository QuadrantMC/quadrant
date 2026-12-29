//! What the instance's game prints. It follows the newest line until the user
//! scrolls up.

use std::path::PathBuf;

use gpui::{
    AnyElement, ClipboardItem, Context, FollowMode, InteractiveElement as _, IntoElement,
    ListAlignment, ListState, ParentElement as _, Render, Styled as _, Window, div, list,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::{
    events::{HostEvent, InstanceChange, InstanceEvent},
    models::{LogLevel, LogLine},
};

use super::ui;
use crate::{
    assets::MdIcon,
    backend::Backend,
    events::HostEvents,
    i18n::t,
    instances::Instances,
    loadable::Loadable,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets,
};

/// As many as the host keeps.
const KEPT: usize = 5000;

pub struct LogView {
    id: String,
    lines: Loadable<Vec<LogLine>>,
    /// Printed since the read in flight began, which may have some of them.
    meanwhile: Option<Vec<LogLine>>,
    /// The newest one there is, whichever game it is of.
    crash_report: Option<PathBuf>,
    list: ListState,
}

impl LogView {
    pub fn new(id: String, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&HostEvents::global(cx), Self::heard).detach();
        let list = ListState::new(0, ListAlignment::Top, px(400.));
        list.set_follow_mode(FollowMode::Tail);
        let mut this = Self {
            id,
            lines: Loadable::Loading,
            meanwhile: None,
            crash_report: None,
            list,
        };
        this.read(cx);
        this
    }

    fn heard(&mut self, _: gpui::Entity<HostEvents>, event: &HostEvent, cx: &mut Context<Self>) {
        let HostEvent::Instance(InstanceEvent { instance, change }) = event else {
            return;
        };
        if *instance != self.id {
            return;
        }
        match change {
            InstanceChange::Printed(lines) => {
                self.add(lines);
                cx.notify();
            }
            // A new game starts with an empty log, which its first lines may
            // have reached before this.
            InstanceChange::Started(_) | InstanceChange::Ended(_) => self.read(cx),
            InstanceChange::Installing(_) | InstanceChange::NotInstalling => {}
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        self.meanwhile = Some(Vec::new());
        let id = self.id.clone();
        let task = Backend::global(cx).run(cx, |host| async move {
            let launcher = host.launcher();
            Ok((launcher.log(&id)?, launcher.crash_report(&id)?))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((mut lines, crash_report)) => {
                        let meanwhile = this.meanwhile.take().unwrap_or_default();
                        append(&mut lines, &meanwhile);
                        this.crash_report = crash_report;
                        this.show(lines);
                    }
                    Err(error) => this.lines = Loadable::from_result(Err(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn show(&mut self, lines: Vec<LogLine>) {
        let before = self.list.item_count();
        let is_more = matches!(&self.lines, Loadable::Ready(old) if lines.starts_with(old));
        if is_more {
            self.list.splice(before..before, lines.len() - before);
        } else {
            self.list.reset(lines.len());
            self.list.set_follow_mode(FollowMode::Tail);
        }
        self.lines = Loadable::Ready(lines);
    }

    fn add(&mut self, new: &[LogLine]) {
        if let Some(meanwhile) = &mut self.meanwhile {
            meanwhile.extend_from_slice(new);
        }
        let Loadable::Ready(lines) = &mut self.lines else {
            return;
        };
        let end = lines.len();
        lines.extend_from_slice(new);
        self.list.splice(end..end, new.len());
        if let Some(extra @ 1..) = lines.len().checked_sub(KEPT) {
            lines.drain(..extra);
            self.list.splice(0..extra, 0);
        }
    }

    fn line(&self, ix: usize) -> AnyElement {
        let Loadable::Ready(lines) = &self.lines else {
            return div().into_any_element();
        };
        let Some(line) = lines.get(ix) else {
            return div().into_any_element();
        };
        let p = theme::palette();
        let color = match line.level {
            Some(LogLevel::Error) => p.text_danger,
            Some(LogLevel::Warning) => p.warning_text,
            Some(LogLevel::Info) => p.text,
            Some(LogLevel::Debug) | None => p.text_muted,
        };
        div()
            .w_full()
            .px_4()
            .text_color(color)
            .child(line.text.clone())
            .into_any_element()
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if let Loadable::Ready(lines) = &self.lines {
            let lines: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
            cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
            snackbar::show(cx, SnackbarKind::Success, t("logCopied"));
        }
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let instances = Instances::global(cx);
        let crashed = instances.read(cx).last_end(&self.id);
        let crashed = crashed.is_some_and(|end| end.is_crash());
        let has_lines = matches!(&self.lines, Loadable::Ready(lines) if !lines.is_empty());
        let report = self.crash_report.clone().map(|report| {
            let tone = if crashed {
                Tone::Primary
            } else {
                Tone::Neutral
            };
            let icon = Some(MdIcon::OpenInNew);
            widgets::small_pill_button("crash-report", tone, t("openCrashReport"), icon, cx)
                .debug_selector(|| "crash-report".into())
                .on_click(move |_, _, cx| cx.open_with_system(&report))
        });
        let newest = (has_lines && !self.list.is_following_tail()).then(|| {
            let icon = Some(MdIcon::ExpandMore);
            widgets::small_pill_button("follow-log", Tone::Neutral, t("followLog"), icon, cx)
                .debug_selector(|| "follow-log".into())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.list.set_follow_mode(FollowMode::Tail);
                    this.list.scroll_to_end();
                    cx.notify();
                }))
        });
        let copy = widgets::small_pill_button(
            "copy-log",
            Tone::Neutral,
            t("copyLog"),
            Some(MdIcon::ContentCopy),
            cx,
        )
        .debug_selector(|| "copy-log".into())
        .map(widgets::disabled_when(!has_lines))
        .on_click(cx.listener(|this, _, _, cx| this.copy(cx)));
        h_flex()
            .flex_wrap()
            .gap_2()
            .child(copy)
            .children(report)
            .children(newest)
    }
}

impl Render for LogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_empty = !matches!(&self.lines, Loadable::Ready(lines) if !lines.is_empty());
        let content = match &self.lines {
            Loadable::Failed(error) => ui::problem(error.clone()).p_4().into_any_element(),
            _ if is_empty => ui::hint(t("logEmpty")).p_4().into_any_element(),
            _ => list(
                self.list.clone(),
                cx.processor(|this, ix, _, _| this.line(ix)),
            )
            .size_full()
            .into_any_element(),
        };
        v_flex()
            .size_full()
            .gap_3()
            .child(self.render_bar(cx))
            .child(
                div()
                    .id("log")
                    .debug_selector(|| "log".into())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .py_3()
                    .overflow_hidden()
                    .rounded(theme::radius_card())
                    .map(theme::card)
                    .bg(theme::palette().surface)
                    .text_xs()
                    .child(content)
                    .vertical_scrollbar(&self.list),
            )
    }
}

/// Adds `newer` to `lines`, which may end with the first of them already.
fn append(lines: &mut Vec<LogLine>, newer: &[LogLine]) {
    let known = (0..=newer.len())
        .rev()
        .find(|count| lines.ends_with(&newer[..*count]))
        .unwrap_or_default();
    lines.extend_from_slice(&newer[known..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_that_were_read_and_heard_of_are_shown_once() {
        let line = |text: &str| LogLine {
            level: None,
            text: text.to_string(),
        };
        let all = |texts: &str| {
            texts
                .chars()
                .map(|c| line(&c.to_string()))
                .collect::<Vec<_>>()
        };
        for (read, heard, shown) in [
            ("ab", "cd", "abcd"),
            ("abc", "cd", "abcd"),
            ("abcd", "cd", "abcd"),
            ("", "cd", "cd"),
            ("ab", "", "ab"),
        ] {
            let mut lines = all(read);
            append(&mut lines, &all(heard));
            assert_eq!(lines, all(shown), "{read} {heard}");
        }
    }
}
