//! The dialog that makes a modpack of a file, or an instance of one from Prism
//! Launcher.

use gpui::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{WindowExt as _, h_flex, input::InputState, v_flex};
use quadrant_core::{
    events::HostEvent, give_up::GiveUp, local_files::FoundFile, pack_file::PackFile,
};

use super::{
    look::{is_without_game, pack_facts},
    op::{Add, Chosen, NewPack, Report},
};
#[cfg(feature = "launcher")]
use crate::pages::EntryTab;
use crate::{
    app,
    dialog::{self, Ask, Ready},
    events::HostEvents,
    i18n::{t, t_count, t_with},
    local_packs::LocalPacks,
    ops::InFlight,
    pages::pack_server,
    pages::pack_ui::{field, find_free_name, memory_picker, muted, name_field},
    widgets::{self, Picker},
};

pub enum Source {
    Modpack(Box<PackFile>),
    /// One that was exported from Prism Launcher.
    Instance(Box<FoundFile>),
}

pub struct Import {
    source: Source,
    packs: Entity<LocalPacks>,
    name: Entity<InputState>,
    /// In MB. Only an instance has it.
    memory: Option<Picker<Option<u64>>>,
    turn_on_optional: bool,
    /// While it runs.
    importing: Option<GiveUp>,
    /// In percent.
    progress: Option<u8>,
    scroll: ScrollHandle,
}

/// Asks what the new modpack or instance is called and opens it once it is
/// there.
pub fn open(source: Source, window: &mut Window, cx: &mut App) {
    let import = cx.new(|cx| Import::new(source, window, cx));
    open_with(import, window, cx);
}

pub fn open_with(import: Entity<Import>, window: &mut Window, cx: &mut App) {
    let name = import.read(cx).source.name();
    let (shown, asked, cancelled) = (import.clone(), import.clone(), import.clone());
    let noted = import.clone();
    let title = t_with("importFileTitle", &[("name", name)]);
    Ask::new(title, t("gamesImportStart"))
        .on_cancel(move |_, cx| cancelled.read(cx).stop())
        .notes(move |cx| noted.read(cx).notes(cx))
        .open_form(
            move |_, _| shown.clone(),
            move |cx| asked.read(cx).ready(cx),
            move |dialog, window, cx| {
                let op = import.update(cx, |import, cx| import.op(window, cx));
                let Some(op) = op else { return };
                let waiting = import.clone();
                let (window, import) = (window.window_handle(), import.clone());
                let then = move |result: &Result<Report, SharedString>, cx: &mut App| {
                    let made = result.as_ref().ok().filter(|report| !report.is_empty());
                    let _ = window.update(cx, |_, window, cx| match made {
                        None => import.update(cx, |import, cx| import.stay(cx)),
                        Some(_) => window.close_dialog_by_id(dialog, cx),
                    });
                    if let Some(made) = made {
                        show(made, cx);
                    }
                };
                if !InFlight::start_then(op, then, cx) {
                    waiting.update(cx, |import, cx| import.stay(cx));
                }
            },
            window,
            cx,
        );
}

/// Opens what was made.
fn show(made: &Report, cx: &mut App) {
    if let Some(made) = made.packs.first() {
        app::show_modpack(made.pack.name.clone(), cx);
    }
    #[cfg(feature = "launcher")]
    if let Some(id) = made.instances.first().filter(|_| made.packs.is_empty()) {
        app::show_instance(id.clone(), EntryTab::Worlds, cx);
    }
}

impl Source {
    fn name(&self) -> &str {
        match self {
            Self::Modpack(pack) => &pack.name,
            Self::Instance(file) => file.name.strip_suffix(".zip").unwrap_or(&file.name),
        }
    }
}

impl Import {
    pub fn new(source: Source, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = source.name().to_string();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(name));
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        let packs = LocalPacks::global(cx);
        cx.observe(&packs, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            this.heard(event, cx)
        })
        .detach();
        find_free_name(&name, source.name().to_string(), window, cx);
        Self {
            memory: match source {
                Source::Modpack(_) => memory_picker(window, cx),
                Source::Instance(_) => None,
            },
            source,
            packs,
            name,
            turn_on_optional: false,
            importing: None,
            progress: None,
            scroll: ScrollHandle::new(),
        }
    }

    fn heard(&mut self, event: &HostEvent, cx: &mut Context<Self>) {
        if self.importing.is_none() {
            return;
        }
        let progress = match event {
            HostEvent::ModpackDownloadProgress { progress, .. } => *progress,
            #[cfg(feature = "launcher")]
            HostEvent::GameImport(event) => event.progress(),
            _ => return,
        };
        self.progress = Some(progress.percent());
        cx.notify();
    }

    fn typed_name(&self, cx: &App) -> Result<String, SharedString> {
        let typed = self.name.read(cx).value();
        self.packs.read(cx).name_for_new(&typed)
    }

    fn ready(&self, cx: &App) -> Ready {
        let has_name = || matches!(self.source, Source::Instance(_)) || self.typed_name(cx).is_ok();
        if self.importing.is_some() {
            Ready::Working
        } else if has_name() {
            Ready::Yes
        } else {
            Ready::No
        }
    }

    fn op(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Add> {
        let mut chosen = Chosen::default();
        match &self.source {
            Source::Instance(file) => chosen.instances.push(FoundFile::clone(file)),
            Source::Modpack(pack) => {
                let memory = self.memory.as_ref();
                chosen.modpacks.push(NewPack {
                    pack: PackFile::clone(pack),
                    name: Some(self.typed_name(cx).ok()?),
                    memory: memory.and_then(|memory| memory.selected(cx).copied().flatten()),
                    turn_on_optional: self.turn_on_optional,
                });
            }
        }
        let give_up = GiveUp::default();
        self.importing = Some(give_up.clone());
        self.progress = None;
        cx.notify();
        Some(Add::new(None, chosen, give_up, window))
    }

    fn stay(&mut self, cx: &mut Context<Self>) {
        self.importing = None;
        self.progress = None;
        cx.notify();
    }

    fn stop(&self) {
        if let Some(importing) = &self.importing {
            importing.now();
        }
    }

    /// What Quadrant can't vouch for.
    fn notes(&self, cx: &App) -> Vec<Div> {
        let Source::Modpack(pack) = &self.source else {
            return Vec::new();
        };
        let sites = pack.other_sites();
        let sites = (!sites.is_empty()).then(|| {
            let text = t_with("packOtherSites", &[("sites", &sites.join(", "))]);
            widgets::note_of_names(text)
        });
        let unlisted = (pack.unlisted > 0).then(|| {
            widgets::note(t_count("importFileUnlisted", pack.unlisted, &[]))
                .debug_selector(|| "import-unlisted".into())
        });
        let without_game = is_without_game(pack, cx)
            .then(|| widgets::hint(t("packWithoutGame")).debug_selector(|| "without-game".into()));
        let notes = sites.into_iter().chain(unlisted);
        notes.chain(without_game).collect()
    }

    fn render_modpack(&self, pack: &PackFile, cx: &mut Context<Self>) -> Div {
        let wrong_name = self.typed_name(cx).err();
        let wrong_name = wrong_name.filter(|_| self.importing.is_none());
        let optional = pack.optional_count();
        let makes_game =
            crate::launcher::makes_game(pack.minecraft_version.as_deref(), pack.mod_loader, cx);
        v_flex()
            .gap_4()
            .child(muted(pack_facts(pack)))
            .children(pack_server::received(pack.server.as_ref(), cx))
            .child(name_field(&self.name).children(wrong_name.map(widgets::note)))
            .children(
                self.memory
                    .as_ref()
                    .filter(|_| makes_game)
                    .map(|memory| field(t("packMemory"), memory.field().max_w_full())),
            )
            .when(optional > 0, |this| {
                let label = t_count("filesOptional", optional, &[]);
                this.child(
                    h_flex()
                        .gap_3()
                        .child(
                            widgets::setting_switch("optional", self.turn_on_optional)
                                .aria_label(label.clone())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.turn_on_optional = !this.turn_on_optional;
                                    cx.notify();
                                })),
                        )
                        .child(div().flex_1().min_w_0().child(label)),
                )
            })
            .child(muted(t("importFileWarning")))
    }
}

impl Render for Import {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let about = match &self.source {
            Source::Modpack(pack) => {
                let pack = pack.clone();
                self.render_modpack(&pack, cx)
            }
            Source::Instance(_) => v_flex()
                .gap_4()
                .child(t("filesPrism"))
                .child(muted(t("importFileWarning"))),
        };
        let bar = self.progress.filter(|_| self.importing.is_some());
        let bar = bar.map(|percent| widgets::progress_bar("import-progress", percent.into()));
        v_flex()
            .debug_selector(|| "import-file".into())
            .gap_4()
            .child(dialog::scrolling(
                "import-form",
                &self.scroll,
                dialog::room(window),
                [about],
            ))
            .children(bar)
    }
}
