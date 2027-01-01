//! The dialog that exports a [`Target`]: for Modrinth, for CurseForge, for Prism
//! Launcher with all that is in the instance, or as Quadrant's own archive with
//! every mod in it.
//!
//! For the first two it says beforehand what can only go in as a copy, by the
//! host's [`ExportPlan`]. It is made once per format, when that is picked.
//!
//! [`server`] asks what goes into a server with the modpack, in a dialog of its own.
//!
//! [`op`] runs what the dialog started. There is one export at a time, and while
//! it runs the dialog offers to cancel it.

use std::{cell::Cell, path::PathBuf};

use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Rems, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, accesskit::Role, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    WindowExt as _, h_flex,
    input::{Input, InputState},
    v_flex,
};
use quadrant_core::{
    error::ErrorCode,
    fs::file_name_for,
    models::PackServer,
    modpacks::export::Extras,
    pack_export::{ExportFormat, ExportOptions, ExportPlan, PlannedFile, Way},
    providers::Provider,
};

use crate::{
    backend::Backend,
    dialog::{self, Ask, Ready},
    i18n::{describe, t, t_count, t_with},
    loadable::Loadable,
    local_packs::LocalPacks,
    ops::InFlight,
    pages::{content_words, dialog_choice, pack_server, pack_ui::muted, target::Target},
    snackbar::{self, SnackbarKind},
    theme::{self, Colors, Tone},
    widgets::{self, Glow},
};

mod op;
#[cfg(feature = "screenshot")]
mod preview;
#[cfg(feature = "launcher")]
mod prism;
#[cfg(feature = "launcher")]
mod server;

use op::{Export, What};
#[cfg(feature = "screenshot")]
pub use preview::preview_running;
#[cfg(feature = "launcher")]
pub use server::open as open_server;
#[cfg(all(feature = "launcher", feature = "screenshot"))]
pub use server::{ServerForm, preview::plan as sample_server};

/// How high the row about an export that runs is.
const RUNNING: Rems = rems(2.75);

/// How many of the files that can't be links are named.
const NAMED: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Site(ExportFormat),
    #[cfg(feature = "launcher")]
    Prism,
    Quadrant,
}

impl Format {
    /// Those that `target` can be exported in.
    fn of(target: &Target) -> Vec<Self> {
        let mut formats = Vec::new();
        if target.modpack().is_some() {
            formats.push(Self::Site(ExportFormat::Modrinth));
            if Provider::CurseForge.is_available() {
                formats.push(Self::Site(ExportFormat::CurseForge));
            }
        }
        #[cfg(feature = "launcher")]
        if target.instance().is_some() {
            formats.push(Self::Prism);
        }
        if target.modpack().is_some() {
            formats.push(Self::Quadrant);
        }
        formats
    }

    fn name(self) -> &'static str {
        match self {
            Self::Site(ExportFormat::Modrinth) => "Modrinth",
            Self::Site(ExportFormat::CurseForge) => "CurseForge",
            #[cfg(feature = "launcher")]
            Self::Prism => "Prism Launcher",
            Self::Quadrant => "Quadrant",
        }
    }

    fn hint(self, has_packs: bool) -> SharedString {
        t(match self {
            Self::Site(ExportFormat::Modrinth) => "exportModrinthHint",
            Self::Site(ExportFormat::CurseForge) => "exportCurseForgeHint",
            #[cfg(feature = "launcher")]
            Self::Prism => "exportPrismHint",
            Self::Quadrant if has_packs => "exportQuadrantFilesHint",
            Self::Quadrant => "exportQuadrantHint",
        })
    }

    /// What the name of its file ends with.
    fn ending(self) -> &'static str {
        match self {
            Self::Site(ExportFormat::Modrinth) => ".mrpack",
            Self::Quadrant => ".quadrantExport.zip",
            _ => ".zip",
        }
    }
}

/// The plan for a website's format.
struct Plan {
    format: ExportFormat,
    found: Loadable<ExportPlan>,
    _asking: Task<()>,
}

pub struct ExportForm {
    target: Target,
    /// Whether the modpack has resource packs or shaders.
    has_packs: bool,
    format: Format,
    formats: Vec<Format>,
    plans: Vec<Plan>,
    name: Entity<InputState>,
    version: Entity<InputState>,
    with_settings: bool,
    with_content: bool,
    with_off: bool,
    with_blocked: bool,
    /// The server of the modpack, and whether its address goes along.
    server: Option<PackServer>,
    with_server: bool,
    #[cfg(feature = "launcher")]
    parts: Option<Entity<prism::PrismParts>>,
    /// Of the dialog, which has it at first: on a switch or on Cancel, Enter
    /// would press that one instead of confirming.
    focus: FocusHandle,
    scroll: ScrollHandle,
}

/// Asks how to export `target` and where to, then exports it.
pub fn open(target: Target, window: &mut Window, cx: &mut App) -> Entity<ExportForm> {
    let title = t_with("exportInstanceTitle", &[("name", target.name())]);
    let form = cx.new(|cx| ExportForm::new(target, window, cx));
    let asks = form.clone();
    let (shown, asked) = (form.clone(), form.clone());
    let opening = Cell::new(true);
    #[cfg(feature = "launcher")]
    let of_launcher = matches!(form.read(cx).target, Target::Instance { .. });
    let ask = Ask::new(title, t("export"));
    #[cfg(feature = "launcher")]
    let ask = if of_launcher { ask.of_launcher() } else { ask };
    ask.open_form(
        move |window, cx| {
            if opening.take() {
                let focus = shown.read(cx).focus.clone();
                focus.focus(window, cx);
            }
            shown.clone()
        },
        move |cx| asked.read(cx).ready(cx),
        move |dialog, window, cx| {
            let folder = dirs::download_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_default();
            let name = form.read(cx).file_name(cx);
            let chosen = cx.prompt_for_new_path(&folder, Some(&name));
            let (window, form) = (window.window_handle(), form.clone());
            // The dialog stays while the place is chosen, so that a change of
            // mind loses nothing.
            cx.spawn(async move |cx| {
                let chosen = dialog_choice(chosen.await);
                let _ = window.update(cx, |_, window, cx| match chosen {
                    Ok(Some(to)) => {
                        if form.update(cx, |form, cx| form.start(to, cx)) {
                            window.close_dialog_by_id(dialog, cx);
                        }
                    }
                    Ok(None) => {}
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                });
            })
            .detach();
        },
        window,
        cx,
    );
    asks
}

impl ExportForm {
    fn new(target: Target, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let formats = Format::of(&target);
        let format = formats.first().copied().unwrap_or(Format::Quadrant);
        let mut field = |text: SharedString| {
            let field = cx.new(|cx| InputState::new(window, cx).default_value(text));
            cx.observe(&field, |_, _, cx| cx.notify()).detach();
            field
        };
        let name = target.name().to_string();
        let (name, version) = (field(name.into()), field("1.0.0".into()));
        InFlight::<Export>::follow(cx);
        #[cfg(feature = "launcher")]
        InFlight::<crate::instances::Op>::follow(cx);
        let packs = LocalPacks::global(cx);
        let pack = target.modpack().and_then(|name| packs.read(cx).named(name));
        let has_packs = pack.is_some_and(|pack| content_words::holds_packs(pack));
        let server = pack.and_then(|pack| pack_server::of(pack, cx)).cloned();
        let mut this = Self {
            target,
            has_packs,
            format,
            formats,
            plans: Vec::new(),
            name,
            version,
            with_settings: true,
            with_content: true,
            with_off: false,
            with_blocked: false,
            server,
            with_server: true,
            #[cfg(feature = "launcher")]
            parts: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        };
        this.pick(format, cx);
        this
    }

    pub fn pick(&mut self, format: Format, cx: &mut Context<Self>) {
        self.format = format;
        match format {
            Format::Site(site) => {
                let is_known = self
                    .plans
                    .iter()
                    .any(|plan| plan.format == site && !matches!(plan.found, Loadable::Failed(_)));
                if !is_known {
                    self.plan(site, cx);
                }
            }
            #[cfg(feature = "launcher")]
            Format::Prism => {
                if let Some(id) = self.target.instance().filter(|_| self.parts.is_none()) {
                    let parts = cx.new(|cx| prism::PrismParts::new(id, self.target.modpack(), cx));
                    cx.observe(&parts, |_, _, cx| cx.notify()).detach();
                    self.parts = Some(parts);
                }
            }
            Format::Quadrant => {}
        }
        cx.notify();
    }

    fn plan(&mut self, format: ExportFormat, cx: &mut Context<Self>) {
        let Some(modpack) = self.target.modpack().map(ToString::to_string) else {
            return;
        };
        let task = Backend::global(cx).run(cx, move |host| async move {
            host.plan_export(&modpack, format).await
        });
        let asking = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let mut plans = this.plans.iter_mut();
                if let Some(plan) = plans.find(|plan| plan.format == format) {
                    plan.found = Loadable::from_result(result);
                    cx.notify();
                }
            });
        });
        self.plans.retain(|plan| plan.format != format);
        self.plans.push(Plan {
            format,
            found: Loadable::Loading,
            _asking: asking,
        });
        cx.notify();
    }

    fn found(&self) -> &Loadable<ExportPlan> {
        let Format::Site(format) = self.format else {
            return &Loadable::Idle;
        };
        let plan = self.plans.iter().find(|plan| plan.format == format);
        plan.map_or(&Loadable::Idle, |plan| &plan.found)
    }

    fn options(&self, cx: &App) -> ExportOptions {
        let text = |field: &Entity<InputState>| field.read(cx).value().trim().to_string();
        ExportOptions {
            name: text(&self.name),
            version: text(&self.version),
            with_settings: self.with_settings,
            with_content: self.with_content,
            with_off: self.with_off,
            with_blocked: self.with_blocked,
        }
    }

    fn ready(&self, cx: &App) -> Ready {
        let is_ready = match self.format {
            Format::Site(_) => {
                let options = self.options(cx);
                let is_named = !options.name.is_empty() && !options.version.is_empty();
                is_named && matches!(self.found(), Loadable::Ready(_))
            }
            #[cfg(feature = "launcher")]
            Format::Prism => {
                let parts = self.parts.as_ref();
                parts.is_some_and(|parts| parts.read(cx).is_ready())
            }
            Format::Quadrant => true,
        };
        if is_ready && !is_exporting(cx) {
            Ready::Yes
        } else {
            Ready::No
        }
    }

    fn file_name(&self, cx: &App) -> String {
        let name = match self.format {
            Format::Site(_) => self.options(cx).name,
            _ => self.name.read(cx).value().to_string(),
        };
        file_name_for(&name, self.format.ending())
    }

    /// Starts the export and answers whether it runs.
    fn start(&mut self, to: PathBuf, cx: &mut Context<Self>) -> bool {
        let what = match self.format {
            Format::Site(_) => {
                let Loadable::Ready(plan) = self.found() else {
                    return false;
                };
                What::Planned(Box::new(plan.clone()), self.options(cx))
            }
            #[cfg(feature = "launcher")]
            Format::Prism => {
                let Some(parts) = &self.parts else {
                    return false;
                };
                let op = parts.read(cx).op(to);
                return started(InFlight::start(op, cx), cx);
            }
            Format::Quadrant => {
                let Some(modpack) = self.target.modpack() else {
                    return false;
                };
                What::Whole {
                    modpack: modpack.to_string(),
                    extras: Extras {
                        off: self.with_off,
                        server: self.with_server && self.server.is_some(),
                    },
                }
            }
        };
        started(InFlight::start(Export::new(what, to), cx), cx)
    }

    fn render_format(
        &self,
        format: Format,
        is_low: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = theme::palette();
        let is_picked = format == self.format;
        let card = v_flex()
            .id(format.name())
            .role(Role::RadioButton)
            .aria_label(format.name())
            .aria_toggled(is_picked.into())
            .tab_index(0)
            .debug_selector(move || format!("format-{}", format.name()))
            .min_w_0()
            .px_4()
            .map(|card| if is_low { card.py_1() } else { card.py_2() })
            .rounded(theme::radius_tile())
            .border_2()
            .border_color(if is_picked { p.primary } else { p.card_border })
            .focus_visible(|card| card.bg(p.control))
            .cursor_pointer();
        widgets::glow(card, Colors::new(p.card, p.control, p.text))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(format, cx)))
            .child(div().font_weight(FontWeight::BOLD).child(format.name()))
            .when(!is_low, |card| {
                card.child(muted(format.hint(self.has_packs)))
            })
    }

    fn render_name(&self) -> Div {
        let field = |field: &Entity<InputState>, label: &str| {
            theme::field(
                Input::new(field)
                    .aria_label(t(label))
                    .appearance(false)
                    .h_10()
                    .rounded(theme::radius_pill()),
            )
        };
        h_flex()
            .gap_2()
            .child(div().flex_1().min_w_0().child(field(&self.name, "name")))
            .child(
                div()
                    .w(rems(10.))
                    .flex_shrink_0()
                    .child(field(&self.version, "packVersion")),
            )
    }

    fn render_plan(&self, plan: &ExportPlan, is_low: bool, cx: &Context<Self>) -> Div {
        let options = self.options(cx);
        let count = |is_it: &dyn Fn(&PlannedFile) -> bool| {
            plan.files.iter().filter(|file| is_it(file)).count()
        };
        let content = count(&|file| !file.is_mod);
        let off = count(&|file| !file.is_on);
        let copies = count(&|file| file.way == Way::Inside && options.takes(file));
        let blocked: Vec<_> = plan
            .files
            .iter()
            .filter(|file| file.way == Way::Blocked)
            .filter(|file| options.takes(file) || options.keeps_back(file))
            .collect();
        let switches = switches()
            .when(plan.settings > 0, |this| {
                let hint = t_count("exportSettingsFiles", plan.settings, &[]);
                this.child(switch(
                    "export-settings",
                    t("exportConfig"),
                    Some(hint),
                    self.with_settings,
                    cx.listener(|this, _, _, cx| {
                        this.with_settings = !this.with_settings;
                        cx.notify();
                    }),
                ))
            })
            .when(content > 0, |this| {
                this.child(switch(
                    "export-content",
                    t("exportContent"),
                    Some(content.to_string().into()),
                    self.with_content,
                    cx.listener(|this, _, _, cx| {
                        this.with_content = !this.with_content;
                        cx.notify();
                    }),
                ))
            })
            .when(off > 0, |this| {
                this.child(self.render_off(t_count("exportOff", off, &[]), None, cx))
            });
        v_flex()
            .gap_4()
            // First, since it is what the user has to decide.
            .when(!blocked.is_empty(), |this| {
                this.child(self.render_blocked(plan.format, &blocked, is_low, cx))
            })
            .when(plan.settings + content + off > 0, |this| {
                this.child(switches)
            })
            .when(copies > 0, |this| {
                this.child(muted(t_count("exportCopies", copies, &[])))
            })
    }

    fn render_off(
        &self,
        label: SharedString,
        hint: Option<SharedString>,
        cx: &Context<Self>,
    ) -> Glow {
        let press = cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| {
            this.with_off = !this.with_off;
            cx.notify();
        });
        switch("export-off", label, hint, self.with_off, press)
    }

    fn render_blocked(
        &self,
        format: ExportFormat,
        blocked: &[&PlannedFile],
        is_low: bool,
        cx: &Context<Self>,
    ) -> Div {
        let p = theme::palette();
        let elsewhere = match format {
            ExportFormat::Modrinth => "CurseForge",
            ExportFormat::CurseForge => "Modrinth",
        };
        let mut names: Vec<_> = blocked.iter().map(|file| file.name.as_str()).collect();
        names.truncate(NAMED);
        let mut names = names.join(", ");
        if blocked.len() > NAMED {
            names.push_str(", …");
        }
        let choice = |id: &'static str, label: &'static str, puts_in: bool| {
            let label = t(label);
            let press = || {
                cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                    this.with_blocked = puts_in;
                    cx.notify();
                })
            };
            h_flex()
                .id(id)
                .debug_selector(move || id.into())
                .gap_3()
                .cursor_pointer()
                .on_click(press())
                // Of its own for the keyboard, which is on it.
                .child(
                    widgets::radio("choice", self.with_blocked == puts_in, label.clone())
                        .on_click(press()),
                )
                .child(div().min_w_0().child(label))
        };
        let title = t_count("exportBlocked", blocked.len(), &[("site", elsewhere)]);
        v_flex()
            .debug_selector(|| "export-blocked".into())
            .map(|this| {
                if is_low {
                    this.gap_2().px_4().py_2()
                } else {
                    this.gap_3().p_4()
                }
            })
            .rounded(theme::radius_tile())
            .map(theme::card)
            .bg(p.card)
            .child(
                v_flex()
                    .child(div().font_weight(FontWeight::BOLD).child(title))
                    .child(muted(names)),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_6()
                    .gap_y_2()
                    .child(choice("leave-out", "exportBlockedOut", false))
                    .child(choice("put-in", "exportBlockedIn", true)),
            )
            .when(self.with_blocked, |this| {
                this.child(widgets::note(t("exportBlockedNote")))
            })
    }

    fn render_what(&self, is_low: bool, cx: &mut Context<Self>) -> Div {
        match self.format {
            Format::Site(site) => {
                let plan = match self.found() {
                    Loadable::Idle | Loadable::Loading => waiting(is_low),
                    Loadable::Failed(error) => failed(
                        error,
                        cx.listener(move |this, _, _, cx| this.plan(site, cx)),
                        cx,
                    ),
                    Loadable::Ready(plan) => self.render_plan(plan, is_low, cx),
                };
                gaps(is_low).child(self.render_name()).child(plan)
            }
            #[cfg(feature = "launcher")]
            Format::Prism => div(),
            Format::Quadrant => {
                let off = match self.has_packs {
                    true => "exportOffAnyFile",
                    false => "exportOffAny",
                };
                let server = self.server.as_ref().map(|server| {
                    let press = cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| {
                        this.with_server = !this.with_server;
                        cx.notify();
                    });
                    let address = Some(pack_server::in_words(server));
                    let label = t("includeServer");
                    switch("export-server", label, address, self.with_server, press)
                });
                let hint = (self.server.is_some() && self.with_server)
                    .then(|| div().px_2().child(widgets::hint(t("exportServerHint"))));
                switches()
                    .child(self.render_off(t(off), Some(t("exportOffStays")), cx))
                    .children(server)
                    .children(hint)
            }
        }
    }
}

/// Whether the window has no room for more than what has to be decided.
fn is_low(window: &Window) -> bool {
    window.viewport_size().height < rems(40.).to_pixels(window.rem_size())
}

fn gaps(is_low: bool) -> Div {
    v_flex().map(|this| if is_low { this.gap_3() } else { this.gap_4() })
}

/// The labels line up with the title, and the rows reach out around them.
fn switches() -> Div {
    v_flex().mx(rems(-0.5)).gap_1()
}

/// `label` with `hint` beside it, and a switch after them. A press on any of it counts.
pub fn switch(
    id: &'static str,
    label: SharedString,
    hint: Option<SharedString>,
    on: bool,
    press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Glow {
    let p = theme::palette();
    let row = h_flex()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Switch)
        .aria_label(label.clone())
        .aria_toggled(on.into())
        .tab_index(0)
        .focus_visible(|row| row.bg(p.control))
        .gap_4()
        .px_2()
        .py_1()
        .rounded(theme::radius(0.5))
        .cursor_pointer()
        .on_click(press);
    widgets::glow(row, Colors::new(p.control.alpha(0.), p.control, p.text))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .flex_wrap()
                .gap_x_2()
                .child(div().font_weight(FontWeight::BOLD).child(label))
                .children(hint.map(muted)),
        )
        .child(widgets::setting_switch("switch", on))
}

/// While a format is looked into. It has the room that most need, so that the
/// buttons under it stay.
fn waiting(is_low: bool) -> Div {
    h_flex()
        .h(rems(if is_low { 5. } else { 9. }))
        .justify_center()
        .child(widgets::spinner())
}

fn failed(
    error: &SharedString,
    again: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let again = widgets::try_again("export-again", cx).on_click(again);
    widgets::note_with(widgets::note(error.clone()), Some(again))
}

/// Whether the export runs, or says why it doesn't: a game was started while the
/// place was chosen, for example.
fn started(runs: bool, cx: &mut App) -> bool {
    if !runs {
        snackbar::show(cx, SnackbarKind::Error, describe(ErrorCode::Busy.into()));
    }
    runs
}

/// Whether an export runs that isn't told to stop here.
fn is_exporting(cx: &App) -> bool {
    #[cfg(feature = "launcher")]
    if prism::running(cx).is_some() {
        return true;
    }
    InFlight::<Export>::is_any(cx, |_| true)
}

/// Ends the export that runs.
fn stop(cx: &App) {
    #[cfg(feature = "launcher")]
    if let Some(export) = prism::running(cx) {
        export.now();
    }
    InFlight::<Export>::is_any(cx, |export| {
        export.stop();
        false
    });
}

/// The row about the export that runs, which can be ended here.
fn render_running(cx: &App) -> Option<Div> {
    is_exporting(cx).then(|| {
        let cancel =
            widgets::small_pill_button("cancel-export", Tone::Control, t("cancelExport"), None, cx);
        h_flex()
            .debug_selector(|| "export-running".into())
            .h(RUNNING)
            .gap_3()
            .child(widgets::spinner())
            .child(div().flex_1().min_w_0().child(t("exportRunning")))
            .child(
                cancel
                    .debug_selector(|| "cancel-export".into())
                    .on_click(|_, _, cx| stop(cx)),
            )
    })
}

impl Render for ExportForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rem = window.rem_size();
        let is_low = is_low(window);
        let formats = self.formats.iter();
        let formats: Vec<_> = formats
            .map(|format| self.render_format(*format, is_low, cx))
            .collect();
        let formats = (formats.len() > 1).then(|| {
            div()
                .flex_shrink_0()
                .grid()
                .grid_cols(2)
                .gap_2()
                .children(formats)
        });
        let running = render_running(cx);
        let mut room = dialog::room(window);
        if running.is_some() {
            room -= (RUNNING + rems(1.)).to_pixels(rem);
        }
        let form = gaps(is_low).children(formats);
        let form = match self.format {
            // Its parts scroll by themselves, under the formats.
            #[cfg(feature = "launcher")]
            Format::Prism => form
                .max_h(room.max(rems(16.).to_pixels(rem)))
                .children(self.parts.clone())
                .into_any_element(),
            _ => {
                let form = form.child(self.render_what(is_low, cx));
                dialog::scrolling("export-form", &self.scroll, room, [form]).into_any_element()
            }
        };
        v_flex()
            .debug_selector(|| "export-form".into())
            .track_focus(&self.focus)
            .gap_4()
            .child(form)
            .children(running)
    }
}

#[cfg(test)]
mod tests;
