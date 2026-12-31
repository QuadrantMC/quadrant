//! Finding out what is slow: a start that Java records, and where the programs
//! are that look into a running game. The Settings page has only these.

use std::path::Path;

use chrono::{DateTime, Local};
use gpui::{
    Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::launcher::recording::Recorded;
use quadrant_host::launcher::{InstanceState, PlayOptions, Profiler};

use super::ui;
use crate::{
    assets::MdIcon,
    backend::Backend,
    events::{HostEvents, SettingsChanged},
    i18n::{t, t_with},
    instances::{self, Instances, Op, play},
    loadable::Reload,
    ops::{self, Ended, InFlight},
    pages::{dialog_choice, installed_content::format_size, setting_rows},
    theme::Tone,
    while_playing, widgets,
};

/// The game whose starts are recorded.
struct Recorder {
    id: String,
    /// The modpack that is played with it on this page.
    pack: Option<String>,
    last: Option<Recorded>,
}

/// A program that the user chose.
struct Program {
    path: String,
    is_there: bool,
}

pub struct Performance {
    recorder: Option<Recorder>,
    /// As in [`Profiler::ALL`].
    programs: [Option<Program>; Profiler::ALL.len()],
    is_open: bool,
    reading: Reload,
}

impl Performance {
    pub fn of_settings(cx: &mut Context<Self>) -> Self {
        Self::new(None, cx)
    }

    /// Of the instance `id`, on the page of the modpack `pack` if it has one.
    pub fn of_game(id: String, pack: Option<String>, cx: &mut Context<Self>) -> Self {
        let last = None;
        Self::new(Some(Recorder { id, pack, last }), cx)
    }

    fn new(recorder: Option<Recorder>, cx: &mut Context<Self>) -> Self {
        let ops = InFlight::<Op>::follow(cx);
        cx.subscribe(&ops, |this, _, ended: &Ended<Op>, cx| {
            if matches!(ended.op, Op::ProfilerAt(..)) {
                this.read(cx);
            }
        })
        .detach();
        cx.subscribe(
            &HostEvents::global(cx),
            |this, _, _: &SettingsChanged, cx| this.read(cx),
        )
        .detach();
        let mut this = Self {
            recorder,
            programs: [None, None],
            is_open: false,
            reading: Reload::default(),
        };
        this.read(cx);
        this
    }

    /// Looks for the programs and the last recording again.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        let id = self.recorder.as_ref().map(|recorder| recorder.id.clone());
        let task = Backend::global(cx).run(cx, |host| async move {
            let values = host.config_values()?;
            let programs = Profiler::ALL.map(|profiler| {
                let path = profiler.setting().read(&values)?;
                let is_there = profiler.is_at(Path::new(&path));
                Some(Program { path, is_there })
            });
            let last = match id {
                Some(id) => host.launcher().recordings(&id)?.into_iter().next(),
                None => None,
            };
            Ok((programs, last))
        });
        self.reading.start(cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| match found {
                Ok((programs, last)) => {
                    this.programs = programs;
                    if let Some(recorder) = &mut this.recorder {
                        recorder.last = last;
                    }
                    cx.notify();
                }
                Err(error) => log::warn!("Couldn't look for recordings: {error:#}"),
            });
        }));
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.is_open = !self.is_open;
        cx.notify();
    }

    fn choose(&mut self, profiler: Profiler, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            // On macOS either is an app, which is a file to this dialog.
            files: profiler == Profiler::VisualVm || cfg!(target_os = "macos"),
            directories: profiler == Profiler::JProfiler,
            multiple: false,
            prompt: Some(profiler.name().into()),
        };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn(async move |_, cx| {
            let paths = dialog_choice(chosen.await);
            cx.update(|cx| match paths {
                Ok(paths) => {
                    if let Some(path) = paths.into_iter().flatten().next() {
                        let path = path.to_string_lossy().into_owned();
                        Instances::change(Op::ProfilerAt(profiler, Some(path)), cx);
                    }
                }
                Err(error) => instances::fail(error, cx),
            });
        })
        .detach();
    }

    fn render_recorder(&self, recorder: &Recorder, cx: &mut Context<Self>) -> Div {
        let how = PlayOptions {
            record: true,
            ..Default::default()
        };
        let play = Op::Play {
            id: recorder.id.clone(),
            how: how.clone(),
        };
        let is_busy = InFlight::<Op>::is_any(cx, |running| ops::Op::waits_for(&play, running));
        let instances = Instances::global(cx);
        let info = instances.read(cx).get(&recorder.id);
        let is_idle = info.is_some_and(|info| info.state == InstanceState::Idle);
        let (id, pack) = (recorder.id.clone(), recorder.pack.clone());
        let record = widgets::pill_button(
            "play-and-record",
            Tone::Control,
            t("playAndRecord"),
            Some(MdIcon::FiberManualRecord),
            cx,
        )
        .debug_selector(|| "play-and-record".into())
        .loading(is_busy && is_idle)
        .map(widgets::disabled_when(!is_idle))
        .on_click(move |_, window, cx| {
            let (id, how) = (id.clone(), how.clone());
            match pack.clone() {
                Some(pack) => play::play_modpack(pack, Some(id), how, window, cx),
                None => play::play_with(id, how, window, cx),
            }
        });
        let last = recorder.last.as_ref().map(|last| {
            let made = DateTime::<Local>::from(last.made);
            let made = made.format("%Y-%m-%d %H:%M");
            let about = format!("{made} · {}", format_size(last.bytes));
            let path = last.path.clone();
            let show = widgets::pill_button(
                "show-recording",
                Tone::Control,
                t("showFile"),
                Some(MdIcon::Folder),
                cx,
            )
            .debug_selector(|| "show-recording".into())
            .on_click(move |_, _, cx| cx.reveal_path(&path));
            ui::row(t("lastRecording"), Some(widgets::hint(about)), show)
        });
        v_flex()
            .gap_3()
            .child(ui::row(
                "Flight Recorder".into(),
                Some(widgets::hint(t("flightRecorderHint"))),
                record,
            ))
            .children(last)
    }

    fn render_program(&self, profiler: Profiler, cx: &mut Context<Self>) -> Div {
        let style = match self.recorder {
            Some(_) => ui::Style::Cards,
            None => ui::Style::Settings,
        };
        let name = profiler.name();
        let program = self.programs[profiler as usize].as_ref();
        let place = match program {
            Some(program) => SharedString::from(program.path.clone()),
            None => t(match profiler {
                Profiler::VisualVm => "visualvmWhere",
                Profiler::JProfiler => "jprofilerWhere",
            }),
        };
        let id = |what: &str| SharedString::from(format!("{what}-{name}"));
        let browse = id("choose");
        let choose = widgets::pill_button(browse.clone(), Tone::Control, t("browse"), None, cx)
            .debug_selector(move || browse.to_string())
            .accessibility_label(t_with("chooseProgram", &[("name", name)]))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(profiler, cx)));
        let forget = program.is_some().then(|| {
            let forget = id("forget");
            widgets::pill_button(forget.clone(), Tone::Control, t("profilerForget"), None, cx)
                .debug_selector(move || forget.to_string())
                .on_click(move |_, _, cx| Instances::change(Op::ProfilerAt(profiler, None), cx))
        });
        let missing = program.filter(|program| !program.is_there).map(|_| {
            let missing = id("missing");
            widgets::note(t_with("profilerNotThere", &[("name", name)]))
                .debug_selector(move || missing.to_string())
        });
        let buttons = h_flex().flex_none().gap_2().children(forget).child(choose);
        v_flex()
            .gap_2()
            .child(style.row(name.into(), Some(style.hint(place)), buttons))
            .children(missing)
    }

    fn render_body(&self, cx: &mut Context<Self>) -> Div {
        let recorder = self.recorder.as_ref();
        let recorder = recorder.map(|recorder| self.render_recorder(recorder, cx));
        // What is in the Flatpak can't reach either program.
        let programs = (!while_playing::is_flatpak()).then(|| {
            v_flex()
                .gap_3()
                .children(Profiler::ALL.map(|profiler| self.render_program(profiler, cx)))
                .child(widgets::hint(t("profilersHint")))
        });
        ui::card().children(recorder).children(programs)
    }
}

impl Render for Performance {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.recorder.is_none() && while_playing::is_flatpak() {
            return div();
        }
        if self.recorder.is_none() {
            let (title, hint) = (t("profilers"), t("profilersHint"));
            let fold = setting_rows::fold("performance", title, hint, self.is_open)
                .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)));
            let programs = self.is_open.then(|| {
                let programs = Profiler::ALL.map(|profiler| self.render_program(profiler, cx));
                let rows = programs.map(Div::into_any_element);
                setting_rows::below().child(setting_rows::stack(rows))
            });
            return v_flex().child(fold).children(programs);
        }
        let fold = ui::fold(
            "performance",
            t("profilers"),
            t("performanceHint"),
            self.is_open,
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)));
        let body = self.is_open.then(|| self.render_body(cx));
        v_flex().gap_4().child(fold).children(body)
    }
}
