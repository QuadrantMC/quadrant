//! What goes into a server with a modpack: its mods, with who says where each
//! runs, parts of the game's folder, and how much memory it takes.
//!
//! Where nobody says whether a server needs a mod, the mod comes first in the
//! list and the user decides. Agreeing to Minecraft's EULA stays with the user
//! as well, so the dialog only says where that is done.

use std::{cell::Cell, path::PathBuf};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, accesskit::Toggled, div, rems,
};
use gpui_component::{WindowExt as _, v_flex};
use quadrant_core::{
    fs::file_name_for,
    launcher::server_pack::{
        Destination, ExportPart, Reason, ServerMod, ServerOptions, ServerPlan, Verdict,
    },
    providers::Provider,
};

use super::{
    RUNNING, failed, is_exporting, is_low,
    op::{Export, Server, What},
    prism, render_running, started, waiting,
};
use crate::{
    backend::Backend,
    dialog::{self, Ask, Ready},
    i18n::{describe, t, t_with},
    loadable::Loadable,
    ops::InFlight,
    pages::{dialog_choice, installed_content::format_size, pack_ui::field, pack_ui::muted},
    snackbar::{self, SnackbarKind},
    widgets,
    widgets::{Choice, Picker},
};

/// What a server is offered, in GB.
const GIGABYTES: [u64; 9] = [2, 3, 4, 5, 6, 8, 10, 12, 16];

pub struct ServerForm {
    modpack: String,
    plan: Loadable<ServerPlan>,
    /// What the user wants of the plan, once there is one.
    options: ServerOptions,
    memory: Option<Picker<u64>>,
    is_zip: bool,
    _looking: Task<()>,
    /// Of each thing that can be ticked, in the order of the dialog.
    rows: Vec<FocusHandle>,
    /// The row the keyboard was last on.
    reached: Option<usize>,
    /// Of the dialog, which has it at first.
    focus: FocusHandle,
    scroll: ScrollHandle,
}

/// What a row ticks.
#[derive(Clone)]
enum Tick {
    /// A mod, by the name of its file.
    Mod(String),
    Part(ExportPart),
}

/// Asks what a server with `modpack` has and where it goes, then makes it.
pub fn open(modpack: &str, window: &mut Window, cx: &mut App) -> Entity<ServerForm> {
    let title = t_with("serverPackTitle", &[("name", modpack)]);
    let form = cx.new(|cx| ServerForm::new(modpack, cx));
    let (shown, asked, asks) = (form.clone(), form.clone(), form.clone());
    let opening = Cell::new(true);
    Ask::new(title, t("serverPackMake"))
        .of_launcher()
        .open_form(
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
                let name = form.read(cx).file_name();
                let chosen = cx.prompt_for_new_path(&folder, Some(&name));
                let (window, form) = (window.window_handle(), form.clone());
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

impl ServerForm {
    fn new(modpack: &str, cx: &mut Context<Self>) -> Self {
        InFlight::<Export>::follow(cx);
        InFlight::<crate::instances::Op>::follow(cx);
        let mut this = Self {
            modpack: modpack.to_string(),
            plan: Loadable::Loading,
            options: ServerOptions {
                mods: Default::default(),
                parts: Default::default(),
                memory: 0,
            },
            memory: None,
            is_zip: false,
            _looking: Task::ready(()),
            rows: Vec::new(),
            reached: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        };
        this.look(cx);
        this
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let modpack = self.modpack.clone();
        let task = Backend::global(cx).run(cx, |host| async move {
            host.launcher().plan_server_pack(&modpack).await
        });
        self.plan = Loadable::Loading;
        cx.notify();
        self._looking = cx.spawn(async move |this, cx| {
            let result = Loadable::from_result(task.await);
            let _ = this.update(cx, |this, cx| this.show(result, cx));
        });
    }

    pub fn show(&mut self, plan: Loadable<ServerPlan>, cx: &mut Context<Self>) {
        if let Loadable::Ready(plan) = &plan {
            self.options = plan.usual();
            let rows = plan.mods.len() + plan.parts.len();
            let rows = (0..rows).map(|_| cx.focus_handle().tab_stop(true));
            self.rows = rows.collect();
        }
        self.memory = None;
        self.plan = plan;
        cx.notify();
    }

    fn ready(&self, cx: &App) -> Ready {
        match matches!(self.plan, Loadable::Ready(_)) && !is_exporting(cx) {
            true => Ready::Yes,
            false => Ready::No,
        }
    }

    fn file_name(&self) -> String {
        let ending = if self.is_zip {
            "-server.zip"
        } else {
            "-server"
        };
        file_name_for(&self.modpack, ending)
    }

    /// Starts to make the server and answers whether it runs.
    fn start(&mut self, to: PathBuf, cx: &mut Context<Self>) -> bool {
        let Loadable::Ready(plan) = &self.plan else {
            return false;
        };
        let server = Server {
            plan: plan.clone(),
            options: self.options.clone(),
            is_zip: self.is_zip,
        };
        // Told while the dialog is there, so that another place can be chosen.
        if let Err(error) = Destination::check(&server.destination(to.clone())) {
            snackbar::show(cx, SnackbarKind::Error, describe(error));
            return false;
        }
        let export = Export::new(What::Server(Box::new(server)), to);
        started(InFlight::start(export, cx), cx)
    }

    fn tick(&mut self, what: &Tick, cx: &mut Context<Self>) {
        let options = &mut self.options;
        match what {
            Tick::Mod(file) => {
                if !options.mods.remove(file) {
                    options.mods.insert(file.clone());
                }
            }
            Tick::Part(part) => {
                if !options.parts.remove(part) {
                    options.parts.insert(part.clone());
                }
            }
        }
        cx.notify();
    }

    fn make_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let usual = self.options.memory;
        let mut amounts: Vec<_> = GIGABYTES.iter().map(|amount| amount * 1024).collect();
        if let Err(place) = amounts.binary_search(&usual) {
            amounts.insert(place, usual);
        }
        let choices = amounts.into_iter().map(|amount| {
            let title = match amount % 1024 {
                0 => format!("{} GB", amount / 1024),
                _ => format!("{amount} MB"),
            };
            Choice::new(title, amount)
        });
        let this = cx.weak_entity();
        let pick = move |memory, cx: &mut App| {
            let _ = this.update(cx, |this, _| this.options.memory = memory);
        };
        self.memory = Some(Picker::new(choices.collect(), &usual, pick, window, cx));
    }

    fn render_row(
        &self,
        ix: usize,
        tick: Tick,
        label: SharedString,
        hint: Option<SharedString>,
        bytes: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_in = match &tick {
            Tick::Mod(file) => self.options.mods.contains(file),
            Tick::Part(part) => self.options.parts.contains(part),
        };
        let selector = match &tick {
            Tick::Mod(file) => format!("server-{file}"),
            Tick::Part(part) => format!("server-{part:?}"),
        };
        let title = div()
            .font_weight(FontWeight::BOLD)
            .truncate()
            .child(label.clone());
        let size = (bytes > 0).then(|| div().flex_shrink_0().child(format_size(bytes)));
        let row = widgets::tick_row(("server-row", ix), label, Toggled::from(is_in))
            .on_click(cx.listener(move |this, _, _, cx| this.tick(&tick, cx)))
            .debug_selector(move || selector)
            .track_focus(&self.rows[ix])
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(title)
                    .children(hint.map(muted)),
            )
            .children(size);
        // The ticks line up with the title.
        div().mx(rems(-0.5)).child(row).into_any_element()
    }

    /// Everything that is known of the server, and where each row is in it.
    fn render_plan(
        &self,
        plan: &ServerPlan,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<usize>) {
        let (mut parts, mut places) = (Vec::new(), Vec::new());
        let java = plan.java.to_string();
        let needs = t_with(
            "serverPackNeeds",
            &[
                ("version", &plan.minecraft_version),
                (
                    "loader",
                    &format!("{} {}", plan.mod_loader, plan.loader_version),
                ),
                ("java", &java),
            ],
        );
        parts.push(widgets::hint(needs).into_any_element());
        for note in self.notes(plan) {
            parts.push(div().pt_3().child(note).into_any_element());
        }
        let mods = |is_it: fn(&Verdict) -> bool| {
            let mods = plan.mods.iter().filter(move |it| is_it(&it.verdict));
            mods.collect::<Vec<_>>()
        };
        let groups = [
            (
                "serverPackUnsaid",
                Some("serverPackUnsaidHint"),
                mods(|it| *it == Verdict::NobodySays),
            ),
            (
                "serverPackPlayers",
                Some("serverPackPlayersHint"),
                mods(|it| matches!(it, Verdict::ClientOnly(_))),
            ),
            (
                "serverPackServers",
                None,
                mods(|it| matches!(it, Verdict::Runs(_))),
            ),
        ];
        let groups = groups.into_iter().filter(|(_, _, mods)| !mods.is_empty());
        for (title, hint, mods) in groups {
            parts.push(heading(t(title), hint.map(t)).into_any_element());
            for it in mods {
                let (ix, tick) = (places.len(), Tick::Mod(it.file_name.clone()));
                places.push(parts.len());
                parts.push(self.render_row(ix, tick, name(it), because(&it.verdict), it.size, cx));
            }
        }
        if !plan.parts.is_empty() {
            parts.push(heading(t("serverPackFolder"), None).into_any_element());
        }
        for choice in &plan.parts {
            let (ix, tick) = (places.len(), Tick::Part(choice.part.clone()));
            let (label, hint) = prism::words(&choice.part);
            places.push(parts.len());
            parts.push(self.render_row(ix, tick, label, hint, choice.bytes, cx));
        }
        let memory = self.memory.as_ref().map(|it| it.field());
        let memory = field(t("packMemory"), div().children(memory));
        parts.push(div().pt_4().child(memory).into_any_element());
        parts.push(self.render_ways(cx).into_any_element());
        let eula = widgets::note(t("serverPackEula"));
        parts.push(div().pt_4().child(eula).into_any_element());
        (parts, places)
    }

    /// What the user has to know of the mods before the list of them.
    fn notes(&self, plan: &ServerPlan) -> Vec<Div> {
        let unmet = plan.unmet(&self.options).into_iter().map(|unmet| {
            let needs = unmet.needs.join(", ");
            let values = [("name", &unmet.name[..]), ("needs", &needs)];
            let note = widgets::note_of_names(t_with("serverPackUnmet", &values));
            note.debug_selector(|| "server-unmet".into())
        });
        let missing = (!plan.missing.is_empty()).then(|| {
            let names = plan.missing.join(", ");
            widgets::note_of_names(t_with("serverPackMissing", &[("names", &names)]))
        });
        let silent = plan
            .silent
            .iter()
            .map(|site| widgets::note(t_with("serverPackSilent", &[("site", site_name(*site))])));
        unmet.chain(missing).chain(silent).collect()
    }

    fn render_ways(&self, cx: &mut Context<Self>) -> Div {
        let way = |id: &'static str, label, hint, is_zip: bool| {
            widgets::radio_row(
                id,
                self.is_zip == is_zip,
                t(label),
                Some(t(hint)),
                cx.listener(move |this, _, _, cx| {
                    this.is_zip = is_zip;
                    cx.notify();
                }),
            )
        };
        v_flex()
            .pt_4()
            .mx(rems(-0.5))
            .child(way(
                "server-folder",
                "serverPackAsFolder",
                "serverPackAsFolderHint",
                false,
            ))
            .child(way(
                "server-zip",
                "serverPackAsZip",
                "serverPackAsZipHint",
                true,
            ))
    }
}

fn heading(title: SharedString, hint: Option<SharedString>) -> Div {
    let title = div().font_weight(FontWeight::BOLD).text_base().child(title);
    v_flex()
        .pt_4()
        .pb_1()
        .child(title)
        .children(hint.map(muted))
}

fn name(it: &ServerMod) -> SharedString {
    it.name.clone().into()
}

/// Who says where a mod runs, unless nobody does.
fn because(verdict: &Verdict) -> Option<SharedString> {
    let (is_in, reason) = match verdict {
        Verdict::Runs(reason) => (true, reason),
        Verdict::ClientOnly(reason) => (false, reason),
        Verdict::NobodySays => return None,
    };
    Some(match reason {
        Reason::Jar => t("serverPackByJar"),
        Reason::Site(site) => t_with("serverPackBySite", &[("site", site_name(*site))]),
        Reason::Mod(name) => {
            let key = match is_in {
                true => "serverPackNeededBy",
                false => "serverPackNeedsMod",
            };
            t_with(key, &[("name", name)])
        }
    })
}

fn site_name(site: Provider) -> &'static str {
    match site {
        Provider::CurseForge => "CurseForge",
        Provider::Modrinth => "Modrinth",
    }
}

impl Render for ServerForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.memory.is_none() && matches!(self.plan, Loadable::Ready(_)) {
            self.make_memory(window, cx);
        }
        let running = render_running(cx);
        let mut room = dialog::room(window);
        if running.is_some() {
            room -= (RUNNING + rems(1.)).to_pixels(window.rem_size());
        }
        let form = match &self.plan {
            Loadable::Idle | Loadable::Loading => waiting(is_low(window)),
            // Asking again changes nothing about the loader.
            Loadable::Failed(error) if *error == t("errorServerLoaderUnsupported") => {
                widgets::note(error.clone())
            }
            Loadable::Failed(error) => {
                failed(error, cx.listener(|this, _, _, cx| this.look(cx)), cx)
            }
            Loadable::Ready(plan) => {
                let plan = plan.clone();
                let (parts, places) = self.render_plan(&plan, cx);
                // Tab goes on to rows that are out of view.
                let reached = self.rows.iter().position(|row| row.is_focused(window));
                if std::mem::replace(&mut self.reached, reached) != reached
                    && let Some(row) = reached
                {
                    self.scroll.scroll_to_item(places[row]);
                }
                dialog::scrolling("server-form", &self.scroll, room, parts)
            }
        };
        v_flex()
            .debug_selector(|| "server-form".into())
            .track_focus(&self.focus)
            .gap_4()
            .child(form)
            .children(running)
    }
}

#[cfg(any(test, feature = "screenshot"))]
pub mod preview;
#[cfg(test)]
mod tests;
