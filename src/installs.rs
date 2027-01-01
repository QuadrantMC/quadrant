//! Changes to the mods of a modpack: installing, updating, deleting and
//! identifying one, whichever page asked for it, and how far the downloads
//! among them are.
//!
//! Draw [`Installs::running`] or [`Installs::download`] for the modpack picked,
//! because a mod can go into two modpacks side by side.

mod several;

use std::collections::HashMap;

use gpui::{App, AppContext as _, Context, Entity, Global, SharedString};
use quadrant_core::{
    events::{HostEvent, ModProgress, ModStage},
    install::{
        FileChoice, ProjectRef,
        plan::{Clash, InstallPlan, Undo, Wish},
    },
    models::{ContentKind, InstalledMod, LocalModpack, ModSource, ModType},
    providers::Project,
};
use quadrant_host::QuadrantHost;

use crate::{
    app,
    events::HostEvents,
    i18n::{t, t_with},
    local_packs::LocalPacks,
    ops::{Ended, InFlight, Op},
    pages::{is_installing, is_pack, pack_history},
    snackbar::{self, Action, SnackbarKind},
};

pub use several::{AddSeveral, Chosen};

/// Whether something is put into the modpack `name` now.
pub fn is_added_to(name: &str, cx: &App) -> bool {
    InFlight::<ModOp>::is_any(cx, |op| op.modpack() == Some(name))
        || InFlight::<AddSeveral>::is_any(cx, |op| op.modpack == name)
}

/// An install or an update of a mod or a pack.
#[derive(Clone, Debug, PartialEq)]
pub struct InstallRequest {
    pub id: String,
    pub source: ModSource,
    pub mod_type: ModType,
    pub file: FileChoice,
    /// The modpack it goes into. A resource pack or shader without one goes
    /// to the Minecraft folder.
    pub modpack: Option<String>,
    /// A content location a pack goes to instead, from the "Install to"
    /// picker. Never set for a mod.
    pub content_location: Option<String>,
    /// Mods to install along with a mod into its modpack, beside the ones it
    /// needs, which always come along.
    pub extras: Vec<Wish>,
    /// Whether whoever asked for it with others tells the user how all went,
    /// so that nothing is said of each.
    pub one_of_many: bool,
    /// Whether it was one press in a place that doesn't show the modpack. What
    /// is said of it then leads there, and takes it back.
    pub is_quick: bool,
}

impl InstallRequest {
    /// A one-click install from a search result into `target`, the modpack
    /// the search is for. A pack goes to `location` when the user picked one.
    pub fn into_target(item: &Project, target: &LocalModpack, location: Option<String>) -> Self {
        Self {
            id: item.id.clone(),
            source: item.source.clone(),
            mod_type: item.mod_type,
            file: FileChoice::Newest {
                minecraft: target.version.clone(),
                loader: target.mod_loader,
                record: Some(Box::new(item.clone())),
            },
            modpack: Some(target.name.clone()),
            content_location: location.filter(|_| is_pack(item.mod_type)),
            extras: Vec::new(),
            one_of_many: false,
            is_quick: true,
        }
    }

    /// Takes the mod from its own provider, whichever the settings prefer.
    pub fn keeping_source(mut self) -> Self {
        if let FileChoice::Newest { record, .. } = &mut self.file {
            *record = None;
        }
        self
    }

    /// The mod and what is to come with it.
    pub fn wishes(&self) -> anyhow::Result<Vec<Wish>> {
        let project = ProjectRef {
            provider: self.source.provider()?,
            id: self.id.clone(),
        };
        let file = self.file.clone();
        let mut wishes = vec![Wish { project, file }];
        wishes.extend_from_slice(&self.extras);
        Ok(wishes)
    }

    /// Whether it is of the newer file an update check found.
    pub fn is_update(&self) -> bool {
        matches!(self.file, FileChoice::Resolved(_))
    }
}

/// A change to one mod, resource pack or shader.
#[derive(Clone, Debug)]
pub enum ModOp {
    Install(InstallRequest),
    /// Records an unknown file as the mod the user picked for it.
    Register {
        modpack: String,
        id: String,
        source: ModSource,
        mod_type: ModType,
        download_url: String,
    },
}

impl ModOp {
    pub fn id(&self) -> &str {
        match self {
            Self::Install(InstallRequest { id, .. }) | Self::Register { id, .. } => id,
        }
    }

    /// The modpack it changes. A resource pack or shader sent to a content
    /// location changes none.
    pub fn modpack(&self) -> Option<&str> {
        match self {
            Self::Install(request) if request.content_location.is_some() => None,
            Self::Install(request) => request.modpack.as_deref(),
            Self::Register { modpack, .. } => Some(modpack),
        }
    }

    /// Whether it changes the item `id` in `modpack`, or in any without one.
    fn changes(&self, id: &str, modpack: Option<&str>) -> bool {
        self.id() == id
            && (modpack.is_none() || self.modpack().is_none() || self.modpack() == modpack)
    }

    /// Whether it downloads the item `id` into `modpack`, or into any without
    /// one.
    pub fn downloads(&self, id: &str, modpack: Option<&str>) -> bool {
        matches!(self, Self::Install(_)) && self.changes(id, modpack)
    }

    /// The key of what to say once it is done.
    fn done(&self) -> &'static str {
        match self {
            Self::Install(request) => match ContentKind::of(request.mod_type) {
                None => "downloadSuccess",
                Some(ContentKind::ResourcePack) => "resourcePackInstalled",
                Some(ContentKind::ShaderPack) => "shaderInstalled",
            },
            Self::Register { mod_type, .. } => match ContentKind::of(*mod_type) {
                None => "modIdentified",
                Some(_) => "fileIdentified",
            },
        }
    }

    fn place(&self) -> Place {
        (self.id().to_string(), self.modpack().map(str::to_string))
    }
}

/// The id of an item and the modpack it is changed in, as
/// [`ModOp::modpack`] says.
type Place = (String, Option<String>);

impl Op for ModOp {
    /// What a mod brought along, when it went into a modpack.
    type Done = Option<InstallPlan>;

    /// Changes to one mod of one modpack wait for each other.
    fn waits_for(&self, running: &Self) -> bool {
        (self.id(), self.modpack()) == (running.id(), running.modpack())
    }

    fn blocked(&self, cx: &App) -> bool {
        self.modpack().is_some_and(|name| is_installing(name, cx))
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Option<InstallPlan>> {
        match self {
            Self::Install(request) => {
                if let Some(modpack) = &request.modpack
                    && request.content_location.is_none()
                {
                    let wishes = request.wishes()?;
                    return host.install_with_needed(modpack, &wishes).await.map(Some);
                }
                let project = ProjectRef {
                    provider: request.source.provider()?,
                    id: request.id,
                };
                host.install(
                    &project,
                    request.file,
                    request.mod_type,
                    request.modpack.as_deref(),
                    request.content_location.as_deref(),
                )
                .await?;
            }
            Self::Register {
                modpack,
                id,
                source,
                mod_type,
                download_url,
            } => {
                let entry = InstalledMod {
                    mod_type: mod_type.into(),
                    ..InstalledMod::minimal(id, source, download_url)
                };
                host.register_mod(entry, modpack).await?;
            }
        }
        Ok(None)
    }

    fn ended(&self, result: &Result<Option<InstallPlan>, SharedString>, cx: &mut App) {
        LocalPacks::changed(cx);
        if matches!(self, Self::Install(request) if request.one_of_many) {
            return;
        }
        let (kind, text) = match result {
            Ok(brought) => {
                let done = t(self.done());
                match brought {
                    Some(plan) => installed(plan, done),
                    None => (SnackbarKind::Success, done),
                }
            }
            Err(error) => (SnackbarKind::Error, error.clone()),
        };
        let quick = match (self, result) {
            (Self::Install(request), Ok(Some(plan))) if request.is_quick => {
                let see = match is_pack(request.mod_type) {
                    true => "seeModpack",
                    false => "seeMods",
                };
                request.modpack.as_ref().map(|modpack| (modpack, plan, see))
            }
            _ => None,
        };
        let Some((modpack, plan, see)) = quick else {
            // The page shows a new mod, but not the file that it had before.
            let updated = match (self, result) {
                (Self::Install(request), Ok(Some(plan))) if plan.undo().is_none() => {
                    request.modpack.clone().zip(plan.point)
                }
                _ => None,
            };
            let Some((modpack, point)) = updated else {
                return snackbar::show(cx, kind, text);
            };
            let undo = pack_history::undo(modpack, point);
            return snackbar::offer(cx, kind, text, vec![undo]);
        };
        offer_undo(modpack, plan, (kind, text), see, cx);
    }
}

/// Says what `plan` did to `modpack`, with a button that leads there, which the
/// locales call `see`, and one that takes it back.
fn offer_undo(
    modpack: &str,
    plan: &InstallPlan,
    (kind, text): (SnackbarKind, SharedString),
    see: &'static str,
    cx: &mut App,
) {
    let name = modpack.to_string();
    let mut actions = vec![Action::new(see, move |window, cx| {
        app::go_to_modpack(name.clone(), window, cx)
    })];
    if let Some(install) = plan.undo() {
        let undo = UndoInstall {
            modpack: modpack.to_string(),
            install,
        };
        actions.push(Action::new("undo", move |_, cx| {
            InFlight::start(undo.clone(), cx);
        }));
    } else if let Some(point) = plan.point {
        actions.push(pack_history::undo(modpack.to_string(), point));
    }
    snackbar::offer(cx, kind, text, actions);
}

/// Takes back what an install did.
#[derive(Clone, Debug)]
pub struct UndoInstall {
    pub modpack: String,
    install: Undo,
}

impl Op for UndoInstall {
    type Done = ();

    fn waits_for(&self, running: &Self) -> bool {
        self.modpack == running.modpack
    }

    fn blocked(&self, cx: &App) -> bool {
        is_installing(&self.modpack, cx) || is_added_to(&self.modpack, cx)
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<()> {
        host.undo_install(&self.modpack, self.install).await
    }

    fn ended(&self, result: &Result<(), SharedString>, cx: &mut App) {
        LocalPacks::changed(cx);
        match result {
            Ok(()) => snackbar::show(cx, SnackbarKind::Success, t("installUndone")),
            Err(error) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
        }
    }
}

/// How to say that the installs of `plan` are `done`, with what else it did.
pub fn installed(plan: &InstallPlan, done: SharedString) -> (SnackbarKind, SharedString) {
    all_installed([plan], done)
}

/// [`installed`] for several, one after the other.
pub fn all_installed<'a>(
    plans: impl IntoIterator<Item = &'a InstallPlan>,
    done: SharedString,
) -> (SnackbarKind, SharedString) {
    let mut all = Brought::default();
    for brought in plans.into_iter().map(Brought::of) {
        all.came.extend(brought.came);
        all.turned_on.extend(brought.turned_on);
        all.missing.extend(brought.missing);
        all.clashes.extend(brought.clashes);
    }
    all.message(done)
}

/// Says that two mods don't work together.
pub fn clash_text(clash: &Clash) -> SharedString {
    t_with("modClash", &[("name", &clash.name), ("with", &clash.with)])
}

/// What an install did besides what was asked for, by name.
#[derive(Default)]
struct Brought {
    /// Each with the mod that needs it.
    came: Vec<(String, String)>,
    turned_on: Vec<String>,
    missing: Vec<String>,
    /// What doesn't work together with what, in words.
    clashes: Vec<SharedString>,
}

impl Brought {
    fn of(plan: &InstallPlan) -> Self {
        let came = plan.came_along().map(|file| {
            let needer = file.needed_by.first().cloned().unwrap_or_default();
            (file.details.name.clone(), needer)
        });
        Self {
            came: came.collect(),
            turned_on: plan.turned_on.iter().map(|it| it.name.clone()).collect(),
            missing: plan.missing.iter().map(|it| it.name.clone()).collect(),
            clashes: plan.clashes.iter().map(clash_text).collect(),
        }
    }

    fn message(&self, done: SharedString) -> (SnackbarKind, SharedString) {
        let mut says = vec![done.to_string()];
        let mut say = |key, values: &[(&str, &str)]| says.push(t_with(key, values).to_string());
        match self.came.as_slice() {
            [] => {}
            [(name, needer)] => say("cameAlongOne", &[("name", name), ("needer", needer)]),
            several => {
                let names: Vec<_> = several.iter().map(|(name, _)| name.as_str()).collect();
                say("cameAlong", &[("names", &names.join(", "))]);
            }
        }
        if !self.turned_on.is_empty() {
            say("turnedOnToo", &[("names", &self.turned_on.join(", "))]);
        }
        let mut kind = SnackbarKind::Success;
        if !self.missing.is_empty() {
            kind = SnackbarKind::Warning;
            say("couldntComeAlong", &[("names", &self.missing.join(", "))]);
        }
        if !self.clashes.is_empty() {
            kind = SnackbarKind::Warning;
            says.extend(self.clashes.iter().map(ToString::to_string));
        }
        let sentences: Vec<_> = says.iter().map(|it| it.trim_end_matches('.')).collect();
        let text = match sentences.as_slice() {
            [only] => only.to_string(),
            several => format!("{}.", several.join(". ")),
        };
        (kind, text.into())
    }
}

/// How far a download is, out of 100 for each half.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Progress {
    pub download: i32,
    pub install: i32,
}

impl Progress {
    pub const FULL: Self = Self {
        download: 100,
        install: 100,
    };
}

/// What runs on a mod, for its card to show.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Running {
    Download(Progress),
    Register,
}

/// The changes to mods in flight with their progress. Tells its observers
/// when one starts, gets further or ends.
pub struct Installs {
    ops: Entity<InFlight<ModOp>>,
    /// Of the running downloads that reported any.
    progress: HashMap<Place, Progress>,
}

struct GlobalInstalls(Entity<Installs>);

impl Global for GlobalInstalls {}

impl Installs {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(installs) = cx.try_global::<GlobalInstalls>() {
            return installs.0.clone();
        }
        let installs = cx.new(|cx| {
            let ops = InFlight::follow(cx);
            cx.subscribe(&ops, |this: &mut Self, _, ended: &Ended<ModOp>, _| {
                this.progress.remove(&ended.op.place());
            })
            .detach();
            cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
                if let HostEvent::ModProgress(progress) = event {
                    this.record(progress, cx);
                }
            })
            .detach();
            Self {
                ops,
                progress: HashMap::new(),
            }
        });
        cx.set_global(GlobalInstalls(installs.clone()));
        installs
    }

    /// Shows an item as downloaded to so many percent, or nothing running
    /// with `None`. Nothing is installed.
    #[cfg(feature = "screenshot")]
    pub fn preview(&mut self, running: Option<(&Project, i32)>, cx: &mut Context<Self>) {
        self.progress.clear();
        let op = running.map(|(item, download)| {
            let op = ModOp::Install(InstallRequest {
                id: item.id.clone(),
                source: item.source.clone(),
                mod_type: item.mod_type,
                file: FileChoice::Exact(String::new()),
                modpack: None,
                content_location: None,
                extras: Vec::new(),
                one_of_many: false,
                is_quick: false,
            });
            let progress = Progress {
                download,
                ..Progress::default()
            };
            self.progress.insert(op.place(), progress);
            op
        });
        self.ops.update(cx, |ops, cx| ops.preview(op, cx));
    }

    fn record(&mut self, event: &ModProgress, cx: &mut Context<Self>) {
        let place = (event.mod_id.clone(), event.modpack.clone());
        let ops = self.ops.read(cx);
        if !ops.any(|op| matches!(op, ModOp::Install(_)) && op.place() == place) {
            return;
        }
        let progress = self.progress.entry(place).or_default();
        let half = match event.stage {
            ModStage::Download => &mut progress.download,
            ModStage::Install => &mut progress.install,
        };
        let percent = event.progress.percent().into();
        if std::mem::replace(half, percent) != percent {
            cx.notify();
        }
    }

    /// How far the item `id` is downloaded into `modpack`, or into any
    /// without one, while it is.
    pub fn download(&self, id: &str, modpack: Option<&str>, cx: &App) -> Option<Progress> {
        let mut ops = self.ops.read(cx).iter();
        let op = ops.find(|op| op.downloads(id, modpack))?;
        let progress = self.progress.get(&op.place());
        Some(progress.copied().unwrap_or_default())
    }

    /// What runs on the item `id` in `modpack`, or any download of it without
    /// one.
    pub fn running(&self, id: &str, modpack: Option<&str>, cx: &App) -> Option<Running> {
        if let Some(progress) = self.download(id, modpack, cx) {
            return Some(Running::Download(progress));
        }
        let mut ops = self.ops.read(cx).iter();
        match ops.find(|op| modpack.is_some() && op.changes(id, modpack))? {
            ModOp::Install(_) => None,
            ModOp::Register { .. } => Some(Running::Register),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::{app::QuadrantApp, route::Route, test_app};
    use gpui::{Empty, TestAppContext};
    use quadrant_core::{cache::file_hash, events, fs::sha512_hex, models::ModLoader};
    use serde_json::json;

    #[test]
    fn an_install_says_what_came_along() {
        let mut brought = Brought::default();
        let says = |brought: &Brought| brought.message(t("downloadSuccess")).1.to_string();
        assert_eq!(says(&brought), "Mod(s) installed successfully");
        brought.came.push(("Sodium".into(), "Iris".into()));
        assert_eq!(
            says(&brought),
            "Mod(s) installed successfully. Sodium was installed too, because Iris needs it."
        );
        brought.came.push(("Fabric API".into(), "Sodium".into()));
        brought.missing.push("Lib".into());
        let (kind, text) = brought.message(t("downloadSuccess"));
        assert_eq!(kind, SnackbarKind::Warning);
        assert!(text.contains("Sodium, Fabric API"), "{text}");
        assert!(text.contains("Lib"), "{text}");
    }

    #[test]
    fn an_install_names_what_doesnt_work_together() {
        let plan = InstallPlan {
            clashes: vec![Clash {
                name: "OptiFabric".into(),
                with: "Sodium".into(),
            }],
            ..InstallPlan::default()
        };
        let (kind, text) = installed(&plan, t("downloadSuccess"));
        assert_eq!(kind, SnackbarKind::Warning);
        assert_eq!(
            text,
            "Mod(s) installed successfully. OptiFabric doesn't work together with Sodium."
        );
    }

    /// No provider has an Online mod, so installing it asks nothing and fails.
    pub fn install(id: &str, modpack: &str) -> ModOp {
        ModOp::Install(InstallRequest {
            id: id.into(),
            source: ModSource::Online,
            mod_type: ModType::Mod,
            file: FileChoice::Newest {
                minecraft: "1.21.1".into(),
                loader: ModLoader::Fabric,
                record: None,
            },
            modpack: Some(modpack.into()),
            content_location: None,
            extras: Vec::new(),
            one_of_many: false,
            is_quick: false,
        })
    }

    #[test]
    fn a_mod_of_a_modpack_is_changed_once_at_a_time() {
        let register = |id: &str, modpack: &str| ModOp::Register {
            modpack: modpack.into(),
            id: id.into(),
            source: ModSource::Online,
            mod_type: ModType::Mod,
            download_url: String::new(),
        };
        let running = install("sodium", "Alpha");
        assert!(install("sodium", "Alpha").waits_for(&running));
        assert!(!install("sodium", "Beta").waits_for(&running));
        assert!(!install("lithium", "Alpha").waits_for(&running));
        assert!(register("sodium", "Alpha").waits_for(&running));
        assert!(!register("sodium", "Beta").waits_for(&running));
    }

    #[test]
    fn a_shader_goes_into_two_modpacks_side_by_side() {
        let shader = |modpack: Option<&str>, location: Option<&str>| {
            ModOp::Install(InstallRequest {
                id: "bliss".into(),
                source: ModSource::Modrinth,
                mod_type: ModType::ShaderPack,
                file: FileChoice::Exact("1".into()),
                modpack: modpack.map(str::to_string),
                content_location: location.map(str::to_string),
                extras: Vec::new(),
                one_of_many: false,
                is_quick: false,
            })
        };
        let running = shader(Some("Alpha"), None);
        assert!(shader(Some("Alpha"), None).waits_for(&running));
        assert!(!shader(Some("Beta"), None).waits_for(&running));
        assert!(!running.downloads("bliss", Some("Beta")));
        let to_game = shader(Some("Alpha"), Some("prism:survival"));
        assert!(!to_game.waits_for(&running));
    }

    #[gpui::test]
    fn a_download_shows_how_far_it_is_until_it_ends(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Empty);
        let installs = cx.update(|_, cx| Installs::global(cx));
        let report = |mod_id: &str, modpack: &str, progress: f64, cx: &mut App| {
            let event = HostEvent::ModProgress(ModProgress {
                mod_id: mod_id.into(),
                modpack: Some(modpack.into()),
                stage: ModStage::Download,
                progress: events::Progress::new(progress),
            });
            HostEvents::global(cx).update(cx, |_, cx| cx.emit(event));
        };
        cx.update(|_, cx| {
            assert!(InFlight::start(install("sodium", "Alpha"), cx));
            assert!(InFlight::start(install("sodium", "Beta"), cx));
            report("sodium", "Beta", 0.7, cx);
            report("sodium", "Alpha", 0.4, cx);
            report("sodium", "Gamma", 0.9, cx);
            report("lithium", "Alpha", 0.4, cx);
        });
        cx.update(|_, cx| {
            let installs = installs.read(cx);
            let running = |id: &str, modpack| installs.running(id, modpack, cx);
            let far = |download| {
                Some(Running::Download(Progress {
                    download,
                    install: 0,
                }))
            };
            assert_eq!(running("sodium", Some("Alpha")), far(40));
            assert_eq!(running("sodium", Some("Beta")), far(70));
            assert_eq!(running("sodium", None), far(40), "the first of them");
            assert_eq!(running("sodium", Some("Gamma")), None, "nobody asked");
            assert_eq!(running("lithium", Some("Alpha")), None, "nobody asked");
        });
        test_app::wait_for(&mut cx, "the failure", |cx| {
            cx.update(|_, cx| snackbar::text(cx)).is_some()
        });
        test_app::wait_for(&mut cx, "both to end", |cx| {
            cx.update(|_, cx| installs.read(cx).download("sodium", None, cx).is_none())
        });
        cx.update(|_, cx| {
            assert!(InFlight::start(install("sodium", "Alpha"), cx));
            let fresh = Some(Progress::default());
            let shown = installs.read(cx).download("sodium", Some("Alpha"), cx);
            assert_eq!(shown, fresh);
        });
    }

    /// Answers for the mod `id`, which needs `needs`, with one file.
    fn publish(id: &str, needs: &[&str]) {
        let needs = needs.iter();
        let needs = needs.map(|id| json!({ "project_id": id, "dependency_type": "required" }));
        let (server, file) = (
            test_app::stand_in(),
            format!("/data/{id}/versions/1/{id}.jar"),
        );
        let version = json!({
            "id": format!("{id}-1"), "project_id": id, "version_type": "release",
            "date_published": "2026-01-01T00:00:00Z", "dependencies": needs.collect::<Vec<_>>(),
            "game_versions": ["1.21.1"], "loaders": ["fabric"],
            "files": [{
                "hashes": { "sha1": file_hash(id.as_bytes()), "sha512": sha512_hex(id.as_bytes()) },
                "filename": format!("{id}.jar"), "primary": true, "size": id.len(),
                "url": server.url(&file),
            }],
        });
        let project = json!({ "id": id, "slug": id, "title": id, "project_type": "mod" });
        let answers = [
            (format!("/v2/project/{id}/version"), json!([version])),
            (format!("/v2/project/{id}"), project),
        ];
        for (path, answer) in answers {
            server.mock(|when, then| {
                when.path(path);
                then.status(200).json_body(answer);
            });
        }
        server.mock(|when, then| {
            when.path(file);
            then.status(200).body(id);
        });
    }

    #[gpui::test]
    fn a_quick_install_leads_to_the_modpack_and_is_taken_back(cx: &mut TestAppContext) {
        publish("quick-iris", &["quick-sodium"]);
        publish("quick-sodium", &[]);
        test_app::stand_in().mock(|when, then| {
            when.path("/v2/projects")
                .query_param("ids", "[\"quick-sodium\"]");
            let title = "quick-sodium";
            let project =
                json!({ "id": title, "slug": title, "title": title, "project_type": "mod" });
            then.status(200).json_body(json!([project]));
        });
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("mc/modpacks/Alpha");
        std::fs::create_dir_all(&folder).unwrap();
        let manifest = json!({
            "modConfigVersion": "2", "name": "Alpha", "version": "1.21.1",
            "modLoader": "Fabric", "mods": [],
        });
        std::fs::write(folder.join("modConfigV2.json"), manifest.to_string()).unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            QuadrantApp::new(Route::Search, window, cx)
        });
        let packs = cx.update(|_, cx| LocalPacks::global(cx));
        test_app::wait_for(&mut cx, "the modpack", |cx| {
            packs.read_with(cx, |packs, _| packs.named("Alpha").is_some())
        });
        let jars =
            || ["quick-iris", "quick-sodium"].map(|id| folder.join(format!("{id}.jar")).exists());
        let install = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                let request = InstallRequest {
                    id: "quick-iris".into(),
                    source: ModSource::Modrinth,
                    mod_type: ModType::Mod,
                    file: FileChoice::Newest {
                        minecraft: "1.21.1".into(),
                        loader: ModLoader::Fabric,
                        record: None,
                    },
                    modpack: Some("Alpha".into()),
                    content_location: None,
                    extras: Vec::new(),
                    one_of_many: false,
                    is_quick: true,
                };
                InFlight::start(ModOp::Install(request), cx)
            });
            test_app::wait_for(cx, "its end", |cx| {
                cx.update(|_, cx| !InFlight::<ModOp>::is_any(cx, |_| true))
            });
            test_app::at_rest(cx);
            let said = cx.update(|_, cx| snackbar::text(cx));
            assert!(cx.debug_bounds("snackbar-seeMods").is_some(), "{said:?}");
        };
        install(&mut cx);
        assert_eq!(jars(), [true, true]);
        let said = cx.update(|_, cx| snackbar::text(cx)).unwrap();
        assert!(said.contains("quick-sodium was installed too"), "{said}");
        test_app::click(&mut cx, "snackbar-undo");
        test_app::wait_for(&mut cx, "them to go", |_| jars() == [false, false]);
        let undone = t("installUndone");
        test_app::wait_for(&mut cx, "the word", |cx| {
            cx.update(|_, cx| snackbar::text(cx)) == Some(undone.clone())
        });

        install(&mut cx);
        install(&mut cx);
        assert!(cx.debug_bounds("snackbar-undo").is_none(), "it was there");
        test_app::click(&mut cx, "snackbar-seeMods");
        test_app::wait_for(&mut cx, "its page", |cx| {
            page.read_with(cx, |app, _| app.route()) == Route::Modpacks
        });
    }
}
