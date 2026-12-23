//! Changes to the mods of a modpack: installing, updating, deleting and
//! identifying one, whichever page asked for it, and how far the downloads
//! among them are.

use std::collections::HashMap;

use gpui::{App, AppContext as _, Context, Entity, Global, SharedString};
use quadrant_core::{
    events::{HostEvent, ModProgress, ModStage},
    mc_mod::{Mod, ModType, UniversalModFile},
    models::{InstalledMod, LocalModpack, ModLoader, ModSource},
};
use quadrant_host::QuadrantHost;

use crate::{
    events::HostEvents,
    i18n::t,
    local_packs::LocalPacks,
    ops::{Ended, InFlight, Op},
    pages::is_pack,
    snackbar::{self, SnackbarKind},
};

/// An install of the newest file of a mod or a pack, or of the one a link
/// named.
#[derive(Clone, Debug, PartialEq)]
pub struct InstallRequest {
    pub id: String,
    pub source: ModSource,
    pub mod_type: ModType,
    pub version: String,
    pub loader: ModLoader,
    /// The modpack a mod goes into. A pack follows it to wherever it is
    /// applied, or without one goes to the Minecraft folder.
    pub modpack: Option<String>,
    /// A content location a pack goes to instead, from the "Install to"
    /// picker. Never set for a mod.
    pub content_location: Option<String>,
    /// A specific file, from a link, instead of the newest for the version
    /// and loader.
    pub file_id: Option<String>,
}

impl InstallRequest {
    /// A one-click install from a search result into `target`, as the
    /// desktop app's card does when the result is auto-installable. A pack
    /// goes to `location` when the user picked one.
    pub fn into_target(item: &Mod, target: &LocalModpack, location: Option<String>) -> Self {
        Self {
            id: item.id.clone(),
            source: item.source.clone(),
            mod_type: item.mod_type,
            version: target.version.clone(),
            loader: target.mod_loader,
            modpack: Some(target.name.clone()),
            content_location: location.filter(|_| is_pack(item.mod_type)),
            file_id: None,
        }
    }
}

/// A change to one mod.
#[derive(Clone, Debug)]
pub enum ModOp {
    Install(InstallRequest),
    /// Installs the newer file an update check found.
    Update {
        modpack: String,
        id: String,
        source: ModSource,
        mod_type: ModType,
        file: UniversalModFile,
    },
    Delete {
        modpack: String,
        id: String,
    },
    /// Records an unknown file as the mod the user picked for it.
    Register {
        modpack: String,
        id: String,
        source: ModSource,
        download_url: String,
    },
}

impl ModOp {
    /// The update an update check's result offers, if it has a file.
    pub fn update(modpack: &str, item: &Mod) -> Option<Self> {
        Some(Self::Update {
            modpack: modpack.to_string(),
            id: item.id.clone(),
            source: item.source.clone(),
            mod_type: item.mod_type,
            file: item.new_version.clone()?,
        })
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Install(InstallRequest { id, .. })
            | Self::Update { id, .. }
            | Self::Delete { id, .. }
            | Self::Register { id, .. } => id,
        }
    }

    fn modpack(&self) -> Option<&str> {
        match self {
            Self::Install(request) => request.modpack.as_deref(),
            Self::Update { modpack, .. }
            | Self::Delete { modpack, .. }
            | Self::Register { modpack, .. } => Some(modpack),
        }
    }

    pub fn downloads(&self) -> bool {
        matches!(self, Self::Install(_) | Self::Update { .. })
    }
}

impl Op for ModOp {
    type Done = ();

    /// Changes to one mod of one modpack wait for each other. So do two
    /// downloads of a mod into different modpacks: the host's progress events
    /// name only the mod, so nobody could tell how far each is.
    fn waits_for(&self, running: &Self) -> bool {
        self.id() == running.id()
            && (self.modpack() == running.modpack() || (self.downloads() && running.downloads()))
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<()> {
        match self {
            Self::Install(request) => {
                host.install_mod(
                    request.id,
                    request.version,
                    request.loader,
                    request.source,
                    request.modpack,
                    request.mod_type,
                    request.file_id,
                    request.content_location,
                )
                .await
            }
            Self::Update {
                modpack,
                id,
                source,
                mod_type,
                file,
            } => {
                host.install_remote_file(file, mod_type, Some(modpack), source, id)
                    .await
            }
            Self::Delete { modpack, id } => host.delete_mod(modpack, id).await,
            Self::Register {
                modpack,
                id,
                source,
                download_url,
            } => {
                host.register_mod(InstalledMod::minimal(id, source, download_url), modpack)
                    .await
            }
        }
    }

    fn ended(&self, result: &Result<(), SharedString>, cx: &mut App) {
        let (kind, text) = match result {
            Ok(()) => {
                let done = match self {
                    Self::Install(_) | Self::Update { .. } => "downloadSuccess",
                    Self::Delete { .. } => "modDeleted",
                    Self::Register { .. } => "modIdentified",
                };
                (SnackbarKind::Success, t(done))
            }
            Err(error) => (SnackbarKind::Error, error.clone()),
        };
        snackbar::show(cx, kind, text);
        LocalPacks::changed(cx);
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
    Delete,
    Register,
}

/// The changes to mods in flight with their progress. Tells its observers
/// when one starts, gets further or ends.
pub struct Installs {
    ops: Entity<InFlight<ModOp>>,
    /// Of the running downloads that reported any, by mod id.
    progress: HashMap<String, Progress>,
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
                if ended.op.downloads() {
                    this.progress.remove(ended.op.id());
                }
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
    pub fn preview(&mut self, running: Option<(&Mod, i32)>, cx: &mut Context<Self>) {
        self.progress.clear();
        let op = running.map(|(item, download)| {
            let progress = Progress {
                download,
                ..Progress::default()
            };
            self.progress.insert(item.id.clone(), progress);
            ModOp::Install(InstallRequest {
                id: item.id.clone(),
                source: item.source.clone(),
                mod_type: item.mod_type,
                version: String::new(),
                loader: ModLoader::Unknown,
                modpack: None,
                content_location: None,
                file_id: None,
            })
        });
        self.ops.update(cx, |ops, cx| ops.preview(op, cx));
    }

    fn record(&mut self, event: &ModProgress, cx: &mut Context<Self>) {
        let downloading = |op: &ModOp| op.downloads() && op.id() == event.mod_id;
        if !self.ops.read(cx).any(downloading) {
            return;
        }
        let progress = self.progress.entry(event.mod_id.clone()).or_default();
        let half = match event.stage {
            ModStage::Download => &mut progress.download,
            ModStage::Install => &mut progress.install,
        };
        let percent = event.progress.percent().into();
        if std::mem::replace(half, percent) != percent {
            cx.notify();
        }
    }

    /// How far the mod `id` is downloaded, while it is, whatever for.
    pub fn download(&self, id: &str, cx: &App) -> Option<Progress> {
        let running = self.ops.read(cx);
        running
            .any(|op| op.downloads() && op.id() == id)
            .then(|| self.progress.get(id).copied().unwrap_or_default())
    }

    /// What runs on the mod `id` that a change to it in `modpack` would have
    /// to wait for.
    pub fn running(&self, id: &str, modpack: Option<&str>, cx: &App) -> Option<Running> {
        if let Some(progress) = self.download(id, cx) {
            return Some(Running::Download(progress));
        }
        let op = self
            .ops
            .read(cx)
            .iter()
            .find(|op| op.id() == id && modpack.is_some() && op.modpack() == modpack)?;
        Some(match op {
            ModOp::Install(_) | ModOp::Update { .. } => return None,
            ModOp::Delete { .. } => Running::Delete,
            ModOp::Register { .. } => Running::Register,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_app;
    use gpui::{Empty, TestAppContext};
    use quadrant_core::events;

    /// No provider has an Online mod, so installing it asks nothing and fails.
    fn install(id: &str, modpack: &str) -> ModOp {
        ModOp::Install(InstallRequest {
            id: id.into(),
            source: ModSource::Online,
            mod_type: ModType::Mod,
            version: "1.21.1".into(),
            loader: ModLoader::Fabric,
            modpack: Some(modpack.into()),
            content_location: None,
            file_id: None,
        })
    }

    #[test]
    fn a_mod_is_changed_once_at_a_time_and_downloaded_once_anywhere() {
        let delete = |id: &str, modpack: &str| ModOp::Delete {
            modpack: modpack.into(),
            id: id.into(),
        };
        let running = install("sodium", "Alpha");
        assert!(install("sodium", "Alpha").waits_for(&running));
        assert!(install("sodium", "Beta").waits_for(&running));
        assert!(!install("lithium", "Alpha").waits_for(&running));
        assert!(delete("sodium", "Alpha").waits_for(&running));
        assert!(!delete("sodium", "Beta").waits_for(&running));
    }

    #[gpui::test]
    fn a_download_shows_how_far_it_is_until_it_ends(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Empty);
        let installs = cx.update(|_, cx| Installs::global(cx));
        let report = |mod_id: &str, cx: &mut App| {
            let event = HostEvent::ModProgress(ModProgress {
                mod_id: mod_id.into(),
                stage: ModStage::Download,
                progress: events::Progress::new(0.4),
            });
            HostEvents::global(cx).update(cx, |_, cx| cx.emit(event));
        };
        cx.update(|_, cx| {
            assert!(InFlight::start(install("sodium", "Alpha"), cx));
            report("sodium", cx);
            report("lithium", cx);
        });
        cx.update(|_, cx| {
            let installs = installs.read(cx);
            let far = Progress {
                download: 40,
                install: 0,
            };
            let shown = Some(Running::Download(far));
            assert_eq!(installs.download("sodium", cx), Some(far));
            assert_eq!(installs.running("sodium", Some("Alpha"), cx), shown);
            assert_eq!(installs.running("sodium", None, cx), shown);
            assert_eq!(installs.download("lithium", cx), None, "nobody asked");
        });
        test_app::wait_for(&mut cx, "the failure", |cx| {
            cx.update(|_, cx| snackbar::text(cx)).is_some()
        });
        cx.update(|_, cx| {
            assert_eq!(installs.read(cx).download("sodium", cx), None);
            assert!(InFlight::start(install("sodium", "Alpha"), cx));
            let fresh = Some(Progress::default());
            assert_eq!(installs.read(cx).download("sodium", cx), fresh);
        });
    }
}
