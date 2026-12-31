//! The Log tab: what the instance's games printed, the last one as it prints,
//! older ones and the reports of crashes, to search, copy and share.
//!
//! The run on show stays until another is picked or a new game starts. What it
//! says is read once; the lines a running game prints meanwhile are added.
//!
//! The same view fills the window that a log can have of its own
//! (`log_window`).

mod op;
#[cfg(feature = "screenshot")]
mod preview;
mod recordings;
mod runs;
mod share;
mod shared;
#[cfg(test)]
mod tests;

use std::{path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use gpui::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    rems,
};
use gpui_component::{
    Icon, h_flex,
    input::{Input, InputEvent, InputState},
    menu::DropdownMenu as _,
    v_flex,
};
use quadrant_core::{
    events::{HostEvent, InstanceChange, InstanceEvent},
    launcher::logs::{Run, RunKind},
    models::{LogLevel, LogLine},
};
use quadrant_host::launcher::{InstanceState, LAST_RUN};

use self::runs::{Fate, Row, RunPicker};
use crate::{
    assets::MdIcon,
    backend::Backend,
    events::HostEvents,
    game_crash::{CrashId, CrashNote, Place},
    i18n::{t, t_count, t_with},
    instances::{self, Instances},
    launcher,
    loadable::{Loadable, Reload},
    log_window,
    pages::modpacks::menu::{button as menu_button, entry},
    prefs::Prefs,
    theme::{self, Tone},
    widgets::{self, Button, LogText, Round},
};

/// How many lines of a running game are kept.
const KEPT: usize = 5000;
/// How long the copy button says that it copied.
const COPIED: Duration = Duration::from_millis(1500);

pub struct LogTab {
    id: String,
    instances: Entity<Instances>,
    runs: Loadable<Vec<Arc<Run>>>,
    reading_runs: Reload,
    picker: RunPicker,
    /// The picker is behind. The next frame catches up, which has the window
    /// for it.
    stale: bool,
    /// The name of the run on show.
    shown: Option<String>,
    /// The run to open once they are read, instead of the first.
    wanted: Option<String>,
    /// How many lines it has, once they are in `text`.
    lines: Loadable<usize>,
    reading: Task<()>,
    /// Printed since the read in flight began, which may have some of them.
    meanwhile: Option<Vec<LogLine>>,
    text: Entity<LogText>,
    search: Entity<InputState>,
    errors_only: bool,
    /// Of the note and the log, in a window too low for both.
    scroll: ScrollHandle,
    /// Why the run on show crashed, if it did.
    note: Option<Note>,
    /// Waits for the end of [`COPIED`].
    copied: Option<Task<()>>,
    /// It fills a window of its own, and offers none.
    is_window: bool,
}

struct Note {
    id: CrashId,
    report: Option<String>,
    view: Entity<CrashNote>,
}

impl LogTab {
    /// The tab for the instance `id`, with its last game open.
    pub fn new(id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&HostEvents::global(cx), Self::heard).detach();
        let instances = Instances::global(cx);
        cx.observe(&instances, |this, _, cx| this.follow(cx))
            .detach();
        // While the launcher was hidden, nobody followed the games.
        launcher::observe_in(window, cx, |this, _, cx| this.read_runs(cx));
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("search"))
                .clean_on_escape()
        });
        cx.subscribe(&search, Self::searched).detach();
        // The placeholder follows a language change.
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            this.search.update(cx, |search, cx| {
                search.set_placeholder(t("search"), window, cx);
            });
        })
        .detach();
        let text = cx.new(LogText::new);
        cx.observe(&text, |_, _, cx| cx.notify()).detach();
        let picker = RunPicker::new(|this: &mut Self, name, cx| this.show(name, cx), window, cx);
        let mut this = Self {
            id,
            instances,
            runs: Loadable::Loading,
            reading_runs: Reload::default(),
            picker,
            stale: false,
            shown: None,
            wanted: None,
            lines: Loadable::Loading,
            reading: Task::ready(()),
            meanwhile: None,
            text,
            search,
            errors_only: false,
            scroll: ScrollHandle::new(),
            note: None,
            copied: None,
            is_window: false,
        };
        this.read_runs(cx);
        this
    }

    /// The tab as all there is in a window, with the run `name` open if there
    /// is one. Its lines have the keyboard.
    pub fn for_window(
        id: String,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = Self::new(id, window, cx);
        this.text
            .clone()
            .update(cx, |text, cx| text.focus(window, cx));
        Self {
            is_window: true,
            wanted: name,
            ..this
        }
    }

    /// Shows the run `name`, unless it is on show.
    pub fn open_run(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.shown.as_deref() != Some(name) {
            self.show(name.to_string(), cx);
        }
    }

    /// Where the note and the lines are scrolled to.
    pub fn place(&self, cx: &App) -> (Pixels, (usize, Pixels)) {
        // The wheel takes it past the start until the next frame.
        let scrolled = self.scroll.offset().y.min(Pixels::ZERO);
        (scrolled, self.text.read(cx).place())
    }

    /// For Ctrl+F.
    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    fn heard(&mut self, _: Entity<HostEvents>, event: &HostEvent, cx: &mut Context<Self>) {
        let HostEvent::Instance(InstanceEvent { instance, change }) = event else {
            return;
        };
        if *instance != self.id {
            return;
        }
        match change {
            InstanceChange::Printed(lines) => self.add(lines, cx),
            // Its first lines may have come before this.
            InstanceChange::Started(_) => {
                self.read_runs(cx);
                self.show(LAST_RUN.to_string(), cx);
            }
            // The lines are all here. When it ended and whether there is a
            // report is not.
            InstanceChange::Ended(_) => {
                self.read_runs(cx);
                self.complete(cx);
            }
            InstanceChange::Installing(_) | InstanceChange::NotInstalling => {}
        }
    }

    fn is_running(&self, cx: &App) -> bool {
        let info = self.instances.read(cx).get(&self.id);
        info.is_some_and(|info| matches!(info.state, InstanceState::Running { .. }))
    }

    fn read_runs(&mut self, cx: &mut Context<Self>) {
        if !self.reading_runs.ask() {
            return;
        }
        let id = self.id.clone();
        let task =
            Backend::global(cx).run(cx, |host| async move { host.launcher().runs(&id).await });
        self.reading_runs.start(cx.spawn(async move |this, cx| {
            let runs = task.await;
            let _ = this.update(cx, |this, cx| {
                let runs = runs.map(|runs| runs.into_iter().map(Arc::new).collect());
                this.runs = Loadable::from_result(runs);
                this.keep_showing(cx);
                this.follow(cx);
                if this.reading_runs.landed() {
                    this.read_runs(cx);
                }
            });
        }));
    }

    /// Opens the first run when none is, or the one that was is gone.
    fn keep_showing(&mut self, cx: &mut Context<Self>) {
        let Loadable::Ready(runs) = &self.runs else {
            return;
        };
        if self.shown_run().is_some() {
            return;
        }
        // One that prints nothing yet is not listed.
        if self.shown.as_deref() == Some(LAST_RUN) && self.is_running(cx) {
            return;
        }
        let wanted = self.wanted.take();
        let wanted = wanted.and_then(|name| runs.iter().find(|run| run.name == name));
        match wanted.or(runs.first()).map(|run| run.name.clone()) {
            Some(first) => self.show(first, cx),
            None => self.shown = None,
        }
    }

    fn shown_run(&self) -> Option<&Arc<Run>> {
        let Loadable::Ready(runs) = &self.runs else {
            return None;
        };
        let shown = self.shown.as_ref()?;
        runs.iter().find(|run| run.name == *shown)
    }

    fn row(&self, run: &Arc<Run>, cx: &App) -> Row {
        let is_last = run.kind == RunKind::Last;
        let end = self.instances.read(cx).last_end(&self.id);
        let crashed = run.is_report()
            || run.report.is_some()
            || is_last && end.is_some_and(|end| end.is_crash());
        let fate = match () {
            () if is_last && self.is_running(cx) => Fate::Running,
            () if crashed => Fate::Crashed,
            () => Fate::Ended,
        };
        Row {
            run: run.clone(),
            fate,
        }
    }

    /// Has the picker and the note follow what is known now.
    fn follow(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        self.follow_crash(cx);
        cx.notify();
    }

    fn offer_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Loadable::Ready(runs) = &self.runs else {
            return;
        };
        let rows = runs.iter().map(|run| self.row(run, cx)).collect();
        self.picker.offer(rows, self.shown.as_deref(), window, cx);
    }

    fn follow_crash(&mut self, cx: &mut Context<Self>) {
        let crashed = self.shown_run().map(|run| self.row(run, cx));
        let crashed = crashed.filter(|row| row.fate == Fate::Crashed);
        let Some(Row { run, .. }) = crashed else {
            self.note = None;
            return;
        };
        let id = CrashId {
            instance: self.id.clone(),
            run: run.name.clone(),
        };
        let is_known = |note: &Note| note.id == id && note.report == run.report;
        if self.note.as_ref().is_some_and(is_known) {
            return;
        }
        let tab = cx.weak_entity();
        let open_report = run.report.clone().map(|report| {
            let open = move |_: &mut Window, cx: &mut App| {
                let _ = tab.update(cx, |tab, cx| tab.show(report.clone(), cx));
            };
            Rc::new(open) as Rc<dyn Fn(&mut Window, &mut App)>
        });
        self.note = Some(Note {
            id: id.clone(),
            report: run.report.clone(),
            view: CrashNote::new(id, Place::Log { open_report }, cx),
        });
    }

    /// Opens the run `name`. The lines on show stay until its own are read.
    fn show(&mut self, name: String, cx: &mut Context<Self>) {
        let is_running = name == LAST_RUN && self.is_running(cx);
        self.shown = Some(name.clone());
        self.meanwhile = (name == LAST_RUN).then(Vec::new);
        self.lines.reload();
        let id = self.id.clone();
        let task = Backend::global(cx).run(cx, move |host| async move {
            let launcher = host.launcher();
            match is_running {
                true => launcher.log(&id),
                false => launcher.read_run(&id, &name).await,
            }
        });
        self.reading = cx.spawn(async move |this, cx| {
            let lines = task.await;
            let _ = this.update(cx, |this, cx| {
                let meanwhile = this.meanwhile.take().unwrap_or_default();
                this.lines = Loadable::from_result(lines.map(|mut lines| {
                    append(&mut lines, &meanwhile);
                    if this.shows_report() {
                        // Lines without a level are drawn as less than others.
                        for line in &mut lines {
                            line.level.get_or_insert(LogLevel::Info);
                        }
                    }
                    let count = lines.len();
                    this.narrow(cx);
                    // A report says at its start what happened.
                    let is_report = this.shows_report();
                    this.text.update(cx, |text, cx| match is_report {
                        true => text.show_start(lines, cx),
                        false => text.show(lines, cx),
                    });
                    count
                }));
                cx.notify();
            });
        });
        self.follow(cx);
    }

    fn add(&mut self, new: &[LogLine], cx: &mut Context<Self>) {
        let is_listed = match &self.runs {
            Loadable::Ready(runs) => runs.iter().any(|run| run.kind == RunKind::Last),
            _ => true,
        };
        if !is_listed {
            self.read_runs(cx);
        }
        if self.shown.as_deref() != Some(LAST_RUN) {
            return;
        }
        if let Some(meanwhile) = &mut self.meanwhile {
            meanwhile.extend_from_slice(new);
        } else if let Loadable::Ready(count) = &mut self.lines {
            *count += new.len();
            self.text.update(cx, |text, cx| text.add(new, cx));
        }
        cx.notify();
    }

    /// Of a long game only the end was kept while it ran. The file has all of
    /// it, unless the user is busy with what is on show.
    fn complete(&mut self, cx: &mut Context<Self>) {
        let is_cut = matches!(self.lines, Loadable::Ready(KEPT..));
        let is_last = self.shown.as_deref() == Some(LAST_RUN);
        if is_cut && is_last && self.text.read(cx).is_following() {
            self.show(LAST_RUN.to_string(), cx);
        }
    }

    fn searched(&mut self, search: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                let wanted = search.read(cx).value();
                self.text.update(cx, |text, cx| text.search(&wanted, cx));
                if !wanted.is_empty() {
                    self.scroll.scroll_to_bottom();
                }
                cx.notify();
            }
            InputEvent::PressEnter { shift, .. } => self.go_to_match(!shift, cx),
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    fn go_to_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.text
            .update(cx, |text, cx| text.go_to_match(forward, cx));
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn shows_report(&self) -> bool {
        self.shown_run().is_some_and(|run| run.is_report())
    }

    /// A report has no lines that are errors and others that aren't.
    fn narrow(&mut self, cx: &mut Context<Self>) {
        let errors_only = self.errors_only && !self.shows_report();
        self.text
            .update(cx, |text, cx| text.show_errors_only(errors_only, cx));
    }

    fn toggle_errors(&mut self, cx: &mut Context<Self>) {
        self.errors_only = !self.errors_only;
        self.narrow(cx);
        cx.notify();
    }

    /// Copies the selection, or all that is on show: with only the errors
    /// shown, only them.
    fn copy(&mut self, cx: &mut Context<Self>) {
        self.text.update(cx, |text, cx| text.copy_shown(cx));
        self.copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_copy(&self, cx: &mut Context<Self>) -> Button {
        let text = self.text.read(cx);
        let is_narrowed = self.errors_only && !self.shows_report();
        let (icon, label) = match self.copied {
            Some(_) => (MdIcon::Check, t("copied")),
            None if text.has_selection() => (MdIcon::ContentCopy, t("copySelected")),
            None if is_narrowed => (MdIcon::ContentCopy, t("copyErrors")),
            None => (MdIcon::ContentCopy, t("copyLog")),
        };
        let has_lines = matches!(self.lines, Loadable::Ready(_)) && !text.is_empty();
        widgets::round_button("copy-log", Tone::Control, icon, Round::Window, cx)
            .debug_selector(|| "copy-log".into())
            .accessibility_label(label.clone())
            .tooltip(label)
            .map(widgets::disabled_when(!has_lines))
            .on_click(cx.listener(|this, _, _, cx| this.copy(cx)))
    }

    fn render_open_window(&self, cx: &App) -> Button {
        let (id, run) = (self.id.clone(), self.shown.clone());
        let (icon, label) = (MdIcon::OpenInNew, t("logInWindow"));
        widgets::round_button("log-window", Tone::Control, icon, Round::Window, cx)
            .debug_selector(|| "log-window".into())
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(move |_, _, cx| match run.clone() {
                Some(run) => log_window::open_run(id.clone(), run, cx),
                None => log_window::open(id.clone(), cx),
            })
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let run = self.shown_run().cloned();
        let has_lines = matches!(self.lines, Loadable::Ready(1..));
        let search = Input::new(&self.search)
            .appearance(false)
            .aria_label(t("searchLog"))
            .prefix(
                Icon::new(MdIcon::Search)
                    .size_4()
                    .text_color(theme::palette().text_muted),
            )
            .h_10()
            .pl_3p5()
            .pr_3()
            .rounded(theme::radius_pill())
            .map(theme::field)
            .text_sm();
        let is_narrowed = self.errors_only && !self.shows_report();
        let tone = if is_narrowed {
            Tone::Primary
        } else {
            Tone::Control
        };
        let errors = widgets::small_pill_button("log-errors", tone, t("logErrorsOnly"), None, cx)
            .debug_selector(|| "log-errors".into())
            .h_10()
            .flex_shrink_0()
            .toggled(is_narrowed)
            .map(widgets::disabled_when(self.shows_report()))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_errors(cx)));
        let share = widgets::small_pill_button("share-log", Tone::Primary, t("shareLog"), None, cx)
            .debug_selector(|| "share-log".into())
            .h_10()
            .map(widgets::disabled_when(run.is_none() || !has_lines))
            .on_click({
                let (id, run) = (self.id.clone(), run.clone());
                move |_, window, cx| {
                    if let Some(run) = &run {
                        let has_report = run.report.is_some();
                        share::open(id.clone(), run.name.clone(), has_report, window, cx);
                    }
                }
            });
        h_flex()
            .flex_wrap()
            .gap_2()
            .child(self.picker.element())
            .child(
                div()
                    .debug_selector(|| "search-log".into())
                    .flex_1()
                    .min_w(rems(6.))
                    .child(search),
            )
            .child(errors)
            .child(share)
            .child(self.render_menu(run, cx))
    }

    fn render_menu(
        &self,
        run: Option<Arc<Run>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = self.id.clone();
        menu_button("log-menu", Tone::Control, None, false, cx)
            .debug_selector(|| "log-menu".into())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let run = run.clone();
                let (of_folder, of_recordings) = (id.clone(), id.clone());
                menu.item(entry(
                    "menu-log-folder",
                    "openGameFolder",
                    MdIcon::Folder,
                    move |_, cx| open_folder(of_folder.clone(), run.clone(), cx),
                ))
                .separator()
                .item(entry(
                    "menu-shared-logs",
                    "sharedLogsMenu",
                    MdIcon::Share,
                    shared::open,
                ))
                .item(entry(
                    "menu-recordings",
                    "recordingsMenu",
                    MdIcon::Computer,
                    move |window, cx| recordings::open(of_recordings.clone(), window, cx),
                ))
            })
    }

    /// What the log is of or what a search found, and what can be done with
    /// all of it. It is always there, so that the log doesn't move.
    fn render_about(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let matches = self.text.read(cx).matches();
        let about = match (matches, self.shown_run()) {
            (Some((_, 0)), _) => t("logNoMatch").to_string(),
            (Some((0, count)), _) => t_count("logMatches", count, &[]).to_string(),
            (Some((at, count)), _) => t_with(
                "logMatch",
                &[("at", &at.to_string()), ("count", &count.to_string())],
            )
            .to_string(),
            (None, Some(run)) => {
                let row = self.row(run, cx);
                let lines = match self.lines {
                    // It would count without end.
                    Loadable::Ready(count) if row.fate != Fate::Running => {
                        Some(t_count("logLines", count, &[]))
                    }
                    _ => None,
                };
                let parts = [Some(row.date()), row.length(), lines];
                let parts: Vec<_> = parts.into_iter().flatten().collect();
                parts.join(" · ")
            }
            (None, None) => String::new(),
        };
        let steps = matches.is_some_and(|(_, count)| count > 0).then(|| {
            let step = |name: &'static str, label: &str, forward: bool| {
                let turn = if forward { 0. } else { std::f32::consts::PI };
                let icon = Icon::new(MdIcon::ExpandMore).rotate(gpui::radians(turn));
                widgets::round_button(name, Tone::Control, icon, Round::Window, cx)
                    .debug_selector(move || name.into())
                    .accessibility_label(t(label))
                    .tooltip(t(label))
                    .on_click(cx.listener(move |this, _, _, cx| this.go_to_match(forward, cx)))
            };
            h_flex()
                .gap_1()
                .child(step("match-before", "logMatchBefore", false))
                .child(step("match-next", "logMatchNext", true))
        });
        h_flex()
            .h_8()
            .pl_4()
            .pr_3()
            .gap_3()
            .flex_shrink_0()
            .text_sm()
            .text_color(theme::palette().text_muted)
            .child(
                div()
                    .debug_selector(|| "log-about".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(about),
            )
            .children(steps)
            .child(
                h_flex()
                    .gap_1()
                    .child(self.render_copy(cx))
                    .children((!self.is_window).then(|| self.render_open_window(cx))),
            )
    }

    /// The log, or why there is none.
    fn render_lines(&self, cx: &mut Context<Self>) -> AnyElement {
        let failed = match (&self.runs, &self.lines) {
            (Loadable::Failed(error), _) | (_, Loadable::Failed(error)) => Some(error.clone()),
            _ => None,
        };
        if let Some(error) = failed {
            return self.render_failure(error, cx);
        }
        let nothing = |title: &str, hint: SharedString| {
            widgets::empty_state(MdIcon::Description, t(title), hint).size_full()
        };
        let is_none = matches!(self.runs, Loadable::Ready(_)) && self.shown.is_none();
        if is_none || matches!(self.lines, Loadable::Ready(0)) {
            return nothing("logNone", t("logEmpty"))
                .debug_selector(|| "no-log".into())
                .into_any_element();
        }
        if !matches!(self.lines, Loadable::Ready(_)) {
            return div().into_any_element();
        }
        let text = self.text.read(cx);
        if text.is_empty() {
            return nothing("logNoErrors", t("logNoErrorsHint"))
                .debug_selector(|| "no-errors".into())
                .into_any_element();
        }
        let newest = (!text.is_following() && !self.shows_report()).then(|| {
            let icon = Some(MdIcon::ExpandMore);
            let button =
                widgets::small_pill_button("follow-log", Tone::Control, t("followLog"), icon, cx)
                    .debug_selector(|| "follow-log".into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.text.update(cx, |text, cx| text.follow(cx));
                        cx.notify();
                    }));
            div().absolute().bottom_3().right_6().child(button)
        });
        div()
            .relative()
            .size_full()
            .child(self.text.clone())
            .children(newest)
            .into_any_element()
    }

    fn render_failure(&self, error: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let again = widgets::try_again("log-again", cx).on_click(cx.listener(|this, _, _, cx| {
            this.runs.reload();
            this.lines = Loadable::Loading;
            if let Some(shown) = this.shown.clone() {
                this.show(shown, cx);
            }
            this.read_runs(cx);
            cx.notify();
        }));
        widgets::failed_state(&error)
            .size_full()
            .child(again)
            .into_any_element()
    }
}

impl Render for LogTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.stale) {
            self.offer_runs(window, cx);
        }
        let log = v_flex()
            .flex_1()
            .min_h(rems(12.))
            .py_2()
            .gap_1()
            .overflow_hidden()
            .rounded(theme::radius_card())
            .map(theme::card)
            .bg(theme::palette().surface)
            .child(self.render_about(cx))
            .child(div().flex_1().min_h_0().child(self.render_lines(cx)));
        v_flex()
            .debug_selector(|| "log-tab".into())
            .size_full()
            .gap_3()
            .child(self.render_bar(cx))
            .child(
                v_flex()
                    .id("log-scroll")
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(self.note.as_ref().map(|note| note.view.clone()))
                    .child(log),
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

/// Opens the folder with the game's logs, or the one that the crash report on
/// show is in.
fn open_folder(id: String, run: Option<Arc<Run>>, cx: &mut App) {
    let task = Backend::global(cx).run(cx, |host| async move {
        let game = host.launcher().game_folder(&id)?;
        let of_run = run.filter(|run| run.kind != RunKind::Last);
        let of_run = of_run.and_then(|run| Some(run.path.parent()?.to_path_buf()));
        let folder: PathBuf = of_run.unwrap_or_else(|| game.join("logs"));
        // The game makes it at its first start.
        Ok(if folder.is_dir() { folder } else { game })
    });
    cx.spawn(async move |cx| {
        let folder = task.await;
        cx.update(|cx| match folder {
            Ok(folder) => cx.open_with_system(&folder),
            Err(error) => instances::fail(error, cx),
        });
    })
    .detach();
}
