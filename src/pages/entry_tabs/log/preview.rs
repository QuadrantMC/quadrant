//! What the pictures do on the tab in place of the pointer.

use gpui::{Context, Window};

use super::{LogTab, op, recordings, share, shared};

impl LogTab {
    pub fn preview_run(&mut self, run: &str, cx: &mut Context<Self>) {
        self.show(run.to_string(), cx);
    }

    /// Searches for `wanted`, up to its second match.
    pub fn preview_search(&mut self, wanted: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_search(window, cx);
        self.search.update(cx, |search, cx| {
            search.set_value(wanted.to_string(), window, cx)
        });
        self.text.update(cx, |text, cx| text.search(wanted, cx));
        self.go_to_match(true, cx);
        self.go_to_match(true, cx);
    }

    pub fn preview_errors(&mut self, cx: &mut Context<Self>) {
        self.toggle_errors(cx);
    }

    /// Whether the copy button says that it copied, for as long as a picture
    /// takes.
    pub fn preview_copied(&mut self, copied: bool, cx: &mut Context<Self>) {
        self.copied = copied.then(|| gpui::Task::ready(()));
        cx.notify();
    }

    pub fn preview_share(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(run) = self.shown_run() {
            let (run, has_report) = (run.name.clone(), run.report.is_some());
            share::open(self.id.clone(), run, has_report, window, cx);
        }
    }

    pub fn preview_shared(&self, window: &mut Window, cx: &mut Context<Self>) {
        shared::open(window, cx);
    }

    /// The message with the link of a log that was shared just now.
    pub fn preview_link(&self, cx: &mut Context<Self>) {
        op::hand_over("https://mclo.gs/AbC123x", "AbC123x", cx);
    }

    pub fn preview_recordings(&self, window: &mut Window, cx: &mut Context<Self>) {
        recordings::open(self.id.clone(), window, cx);
    }
}
