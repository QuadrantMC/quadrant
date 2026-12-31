//! Adding what the user chose, whatever each file becomes.

use gpui::{AnyWindowHandle, App, SharedString, Window};
use quadrant_core::{
    give_up::GiveUp,
    identify::FileKind,
    install::modpack::PackImport,
    local_files::{Added, FoundFile},
    modpacks::items::PackItem,
    pack_file::PackFile,
};
use quadrant_host::{MadePack, QuadrantHost};

use crate::{
    i18n::{describe, t_count, t_with},
    local_packs::LocalPacks,
    ops::Op,
    pages::{is_installing, mod_install::missing, target::Target},
    snackbar::{self, SnackbarKind},
    taskbar::{self, Job},
};

/// How many files a snackbar names.
const NAMED: usize = 4;

#[derive(Clone, Default)]
pub struct Chosen {
    pub parts: Vec<FoundFile>,
    pub worlds: Vec<FoundFile>,
    /// The packs, and the folder of the world they go into.
    pub data_packs: Vec<FoundFile>,
    pub world: Option<String>,
    pub modpacks: Vec<NewPack>,
    /// Exported from Prism Launcher.
    pub instances: Vec<FoundFile>,
}

#[derive(Clone)]
pub struct NewPack {
    pub pack: PackFile,
    /// `None` for the pack's own name, with a number if that is taken.
    pub name: Option<String>,
    /// In MB. `None` for what the modpack asks for.
    pub memory: Option<u64>,
    pub turn_on_optional: bool,
}

#[derive(Clone)]
pub struct Add {
    target: Option<(Target, SharedString)>,
    chosen: Chosen,
    give_up: GiveUp,
    window: AnyWindowHandle,
}

/// What came of it. A file that can't be added keeps none of the others out.
#[derive(Default)]
pub struct Report {
    /// The names of the files that are in the modpack or its game now.
    pub added: Vec<String>,
    pub packs: Vec<MadePack>,
    /// The ids of the instances that were made.
    pub instances: Vec<String>,
    failed: Vec<(String, SharedString)>,
    /// What the added mods need that isn't there.
    lacking: Vec<String>,
}

impl Report {
    /// Whether nothing was added.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.packs.is_empty() && self.instances.is_empty()
    }

    fn fail(&mut self, name: String, error: anyhow::Error) {
        self.failed.push((name, describe(error)));
    }
}

impl Add {
    pub fn new(
        target: Option<Target>,
        chosen: Chosen,
        give_up: GiveUp,
        window: &Window,
        cx: &mut App,
    ) -> Self {
        Self {
            target: target.map(|target| {
                let name = target.name(cx);
                (target, name)
            }),
            chosen,
            give_up,
            window: window.window_handle(),
        }
    }

    /// The name that a modpack it makes will have, where that was chosen.
    fn new_names(&self) -> impl Iterator<Item = String> {
        let names = self.chosen.modpacks.iter();
        names.filter_map(|new| new.name.as_ref().map(|name| name.to_lowercase()))
    }

    async fn add_parts(&self, host: &QuadrantHost, report: &mut Report) {
        let files = self.chosen.parts.clone();
        if files.is_empty() {
            return;
        }
        let target = self.target.as_ref().map(|(target, _)| target);
        let modpack = target.and_then(Target::modpack);
        let location = target.and_then(Target::location);
        let added = host.add_files(files.clone(), modpack, location.as_deref());
        let added = match added.await {
            Ok(added) => added,
            Err(error) => {
                report.fail(names(&files), error);
                return;
            }
        };
        let mut mods = Vec::new();
        for (file, added) in files.into_iter().zip(added) {
            match added.result {
                Ok(added) => {
                    if file.kind == FileKind::Mod {
                        mods.push(item_of(&file, &added));
                    }
                    report.added.push(file.name);
                }
                Err(error) => report.fail(file.name, error),
            }
        }
        if let Some(modpack) = modpack.filter(|_| !mods.is_empty()) {
            match host.mod_needs(modpack).await {
                Ok(needs) => {
                    let lacking = needs.lacking(&mods);
                    let off = lacking.off.into_iter().map(|related| related.name);
                    let missing = lacking.missing.into_iter().map(|need| need.id);
                    report.lacking = off.chain(missing).collect();
                }
                Err(error) => log::warn!("Can't say what the added mods need: {error:#}"),
            }
        }
    }

    async fn import(&self, host: &QuadrantHost, new: NewPack) -> anyhow::Result<MadePack> {
        let name = match new.name {
            Some(name) => name,
            None => host.free_pack_name(&new.pack.name)?,
        };
        let memory = new.memory.or(new.pack.memory);
        let import = PackImport {
            pack: new.pack,
            name,
            turn_on_optional: new.turn_on_optional,
        };
        self.give_up.or(host.import_modpack(import, memory)).await
    }

    #[cfg(feature = "launcher")]
    async fn add_to_game(&self, host: &QuadrantHost, report: &mut Report) {
        let launcher = host.launcher();
        let target = self.target.as_ref();
        if let Some(id) = target.and_then(|(target, _)| target.instance()) {
            for file in &self.chosen.worlds {
                if self.give_up.is_asked() {
                    return;
                }
                let result = launcher.import_worlds(id, file.path.clone()).await;
                report.note(file, result);
            }
            for file in &self.chosen.data_packs {
                if self.give_up.is_asked() {
                    return;
                }
                let Some(world) = &self.chosen.world else {
                    break;
                };
                let result = launcher.add_data_pack(id, world, file.path.clone()).await;
                report.note(file, result);
            }
        }
    }

    #[cfg(feature = "launcher")]
    async fn import_instances(&self, host: &QuadrantHost, report: &mut Report) {
        let launcher = host.launcher();
        for file in &self.chosen.instances {
            if self.give_up.is_asked() {
                return;
            }
            let (path, give_up) = (file.path.clone(), self.give_up.clone());
            let made = if path.is_dir() {
                launcher.import_prism_folder(path, give_up).await
            } else {
                launcher.import_prism_archive(path, give_up).await
            };
            match made {
                Ok(instance) => report.instances.push(instance.id().to_string()),
                Err(_) if self.give_up.is_asked() => return,
                Err(error) => report.fail(file.name.clone(), error),
            }
        }
    }
}

impl Report {
    #[cfg(feature = "launcher")]
    fn note<T>(&mut self, file: &FoundFile, result: anyhow::Result<T>) {
        match result {
            Ok(_) => self.added.push(file.name.clone()),
            Err(error) => self.fail(file.name.clone(), error),
        }
    }
}

/// The mod as the modpack has it now.
fn item_of(file: &FoundFile, added: &Added) -> PackItem {
    match &file.known {
        Some(entry) if added.is_listed => PackItem::of(entry),
        _ => PackItem::File(added.file_name.clone()),
    }
}

fn names(files: &[FoundFile]) -> String {
    some_of(files.iter().map(|file| file.name.as_str()))
}

/// The first few, and that there are more.
fn some_of<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut names = names.peekable();
    let named: Vec<_> = names.by_ref().take(NAMED).collect();
    let mut named = named.join(", ");
    if names.peek().is_some() {
        named.push_str(", …");
    }
    named
}

/// The lines after each other. Only one that stands alone does without a period.
fn sentences(lines: Vec<String>) -> String {
    let mut text = String::new();
    for line in lines {
        if !text.is_empty() {
            text.push_str(if text.ends_with('.') { " " } else { ". " });
        }
        text.push_str(&line);
    }
    text
}

impl Op for Add {
    type Done = Report;

    /// The host lets changes to one modpack wait for each other, but two can't
    /// make a modpack of one name.
    fn waits_for(&self, running: &Self) -> bool {
        let taken: Vec<_> = running.new_names().collect();
        self.new_names().any(|name| taken.contains(&name))
    }

    fn blocked(&self, cx: &App) -> bool {
        let names = self
            .chosen
            .modpacks
            .iter()
            .filter_map(|new| new.name.as_ref());
        names.into_iter().any(|name| is_installing(name, cx))
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Report> {
        let mut report = Report::default();
        self.add_parts(&host, &mut report).await;
        #[cfg(feature = "launcher")]
        self.add_to_game(&host, &mut report).await;
        for new in self.chosen.modpacks.clone() {
            if self.give_up.is_asked() {
                break;
            }
            let name = new.name.clone().unwrap_or_else(|| new.pack.name.clone());
            match self.import(&host, new).await {
                Ok(made) => report.packs.push(made),
                Err(_) if self.give_up.is_asked() => break,
                Err(error) => report.fail(name, error),
            }
        }
        #[cfg(feature = "launcher")]
        self.import_instances(&host, &mut report).await;
        Ok(report)
    }

    fn ended(&self, result: &Result<Report, SharedString>, cx: &mut App) {
        LocalPacks::changed(cx);
        #[cfg(feature = "launcher")]
        if crate::launcher::is_shown(cx) {
            crate::instances::Instances::changed(cx);
            taskbar::clear(cx, Job::Import);
        }
        taskbar::clear(cx, Job::ModpackDownload);
        let report = match result {
            Ok(report) => report,
            Err(error) => return snackbar::show(cx, SnackbarKind::Error, error.clone()),
        };
        let target = self.target.as_ref().map(|(_, name)| name.clone());
        let lines = report.lines(target);
        if lines.is_empty() {
            return;
        }
        let text = sentences(lines);
        if report.is_empty() {
            snackbar::show(cx, SnackbarKind::Error, text);
        } else if report.failed.is_empty() && report.lacking.is_empty() {
            snackbar::show(cx, SnackbarKind::Success, text);
        } else {
            snackbar::present(cx, snackbar::warning(text.into()));
        }
        let missing = report.packs.iter().map(|made| &made.pack);
        if let Some(pack) = missing.into_iter().find(|pack| !pack.missing.is_empty()) {
            let (name, files) = (pack.name.clone(), pack.missing.clone());
            let opened = self
                .window
                .update(cx, |_, window, cx| missing::open(name, files, window, cx));
            if let Err(error) = opened {
                log::warn!("Can't show what {} misses: {error:#}", pack.name);
            }
        }
    }
}

impl Report {
    fn lines(&self, target: Option<SharedString>) -> Vec<String> {
        let mut lines = Vec::new();
        let mut say = |text: SharedString| lines.push(text.to_string());
        match (&self.added[..], &target) {
            ([], _) => {}
            ([name], Some(target)) => {
                say(t_with("filesAddedOne", &[("name", name), ("to", target)]));
            }
            (added, Some(target)) => {
                say(t_count("filesAdded", added.len(), &[("to", target)]));
            }
            // Resource packs and shaders in Minecraft's own folder.
            (added, None) => {
                let names = some_of(added.iter().map(String::as_str));
                say(t_with(
                    "filesAddedOne",
                    &[("name", &names), ("to", "Minecraft")],
                ));
            }
        }
        if !self.lacking.is_empty() {
            let names = some_of(self.lacking.iter().map(String::as_str));
            say(t_with("filesLacking", &[("names", &names)]));
        }
        for made in &self.packs {
            let pack = &made.pack;
            say(t_with("modpackImported", &[("name", &pack.name)]));
            if !pack.turned_off.is_empty() {
                say(t_count("packOptionalOff", pack.turned_off.len(), &[]));
            }
            if pack.left_out > 0 {
                say(t_count("filesLeftOut", pack.left_out, &[]));
            }
        }
        #[cfg(feature = "launcher")]
        if !self.instances.is_empty() {
            say(t_count("prismImported", self.instances.len(), &[]));
        }
        if !self.failed.is_empty() {
            let names = some_of(self.failed.iter().map(|(name, _)| name.as_str()));
            let mut reasons: Vec<_> = Vec::new();
            for (_, reason) in &self.failed {
                if !reasons.contains(&reason.as_ref()) {
                    reasons.push(reason.as_ref());
                }
            }
            let reasons = reasons.join(" ");
            let values = [("names", names.as_str()), ("error", &reasons)];
            say(t_with("filesFailed", &values));
        }
        lines
    }
}
