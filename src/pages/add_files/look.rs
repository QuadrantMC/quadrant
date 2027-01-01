//! What files are, and what each would become.

use std::path::PathBuf;

use gpui::{App, SharedString};
use quadrant_core::{
    identify::FileKind,
    local_files::{Already, FoundFile, Misfit},
    models::{ModLoader, PackServer},
    pack_file::PackFile,
};
use quadrant_host::QuadrantHost;

use crate::{
    i18n::{describe, t, t_count, t_with},
    pages::{mod_ui::source_label, pack_server, target::Target},
};

/// Where the files would go, as it was when they were looked at.
#[derive(Clone, Default)]
pub struct Place {
    pub target: Option<Target>,
    /// Whether worlds, data packs and instances can go anywhere.
    is_launcher_shown: bool,
    /// Its game runs, and has files open.
    is_running: bool,
}

pub struct Looked {
    /// Those that can be added first.
    pub items: Vec<Item>,
    /// The folders of the worlds that a data pack can go into.
    pub worlds: Vec<String>,
}

pub struct Item {
    pub file: FoundFile,
    pub becomes: Becomes,
    /// A line on what it is or what to know before it is added.
    pub note: SharedString,
    /// What speaks against it, in a word or two.
    pub tag: Option<SharedString>,
}

pub enum Becomes {
    /// A mod, resource pack or shader of the modpack, or a pack of the game.
    Part,
    World,
    DataPack,
    Modpack(Box<PackFile>),
    /// One that was exported from Prism Launcher.
    Instance,
    Nothing,
}

/// What the notes compare a mod with.
struct Game {
    version: String,
    loader: ModLoader,
}

impl Place {
    pub fn new(target: Option<Target>, cx: &mut App) -> Self {
        Self {
            is_launcher_shown: crate::launcher::is_shown(cx),
            is_running: target.as_ref().is_some_and(|it| is_running(it, cx)),
            target,
        }
    }

    fn modpack(&self) -> Option<&str> {
        self.target.as_ref().and_then(Target::modpack)
    }

    fn instance(&self) -> Option<&str> {
        self.target.as_ref().and_then(Target::instance)
    }

    /// Reads the files at `paths`, and asks the providers about the mods.
    pub async fn look(self, host: QuadrantHost, paths: Vec<PathBuf>) -> anyhow::Result<Looked> {
        let location = self.target.as_ref().and_then(Target::location);
        let found = host.look_at_files(paths, self.modpack(), location.as_deref());
        let found = found.await?;
        let game = match self.modpack() {
            Some(name) => Some(host.get_modpack(name).await?),
            None => None,
        };
        let game = game.map(|pack| Game {
            version: pack.version.clone(),
            loader: pack.mod_loader,
        });
        let worlds = match self.instance() {
            Some(id) if found.iter().any(|file| file.kind == FileKind::DataPack) => {
                worlds(&host, id)?
            }
            _ => Vec::new(),
        };
        let mut items = Vec::new();
        for file in found {
            items.push(
                self.item(&host, file, game.as_ref(), !worlds.is_empty())
                    .await,
            );
        }
        items.sort_by_key(|item: &Item| !item.can_be_added());
        Ok(Looked { items, worlds })
    }

    async fn item(
        &self,
        host: &QuadrantHost,
        mut file: FoundFile,
        game: Option<&Game>,
        has_world: bool,
    ) -> Item {
        let (becomes, note) = match file.kind {
            kind if kind.is_modpack() => match host.read_pack_file(file.path.clone()).await {
                Ok(pack) => {
                    let server = pack.server.as_ref().filter(|_| self.is_launcher_shown);
                    let note = about_pack(&pack, server);
                    (Becomes::Modpack(Box::new(pack)), note)
                }
                Err(error) => (Becomes::Nothing, describe(error)),
            },
            FileKind::PrismInstance | FileKind::World | FileKind::DataPack
                if !self.is_launcher_shown =>
            {
                (Becomes::Nothing, t("filesNotHere"))
            }
            FileKind::PrismInstance => (Becomes::Instance, t("filesPrism")),
            FileKind::World | FileKind::DataPack => self.of_a_game(file.kind, has_world),
            FileKind::Mod if self.modpack().is_none() => (Becomes::Nothing, t("filesNoModpack")),
            _ if !file.can_be_added() => (Becomes::Nothing, t("filesUnknown")),
            _ if self.is_running && file.replaces() => {
                (Becomes::Nothing, t("errorInstanceRunning"))
            }
            _ => (Becomes::Part, about_part(&file, game)),
        };
        let tag = match becomes {
            Becomes::Part => tag(&file),
            _ => None,
        };
        if let Becomes::Modpack(pack) = &becomes {
            file.name.clone_from(&pack.name);
        }
        Item {
            file,
            becomes,
            note,
            tag,
        }
    }

    fn of_a_game(&self, kind: FileKind, has_world: bool) -> (Becomes, SharedString) {
        if self.instance().is_none() {
            return (Becomes::Nothing, t("filesNoGame"));
        }
        if self.is_running {
            return (Becomes::Nothing, t("errorInstanceRunning"));
        }
        match kind {
            FileKind::World => (Becomes::World, t("filesWorld")),
            _ if has_world => (Becomes::DataPack, t("filesDataPack")),
            _ => (Becomes::Nothing, t("filesNoWorld")),
        }
    }
}

impl Item {
    pub fn can_be_added(&self) -> bool {
        !matches!(self.becomes, Becomes::Nothing)
    }

    /// Whether it is ticked before the user says anything.
    pub fn is_wanted(&self) -> bool {
        let file = &self.file;
        match &self.becomes {
            Becomes::Nothing => false,
            Becomes::Part => {
                let is_twice = match &file.already {
                    Some(Already::Same) => true,
                    // Both would be there, and the game doesn't start.
                    Some(Already::OtherVersion(_)) => !file.replaces(),
                    Some(Already::SameName) | None => false,
                };
                file.misfit.is_none() && !is_twice
            }
            // Only once the user has seen what no website vouches for.
            Becomes::Modpack(pack) => pack.other_sites().is_empty() && pack.unlisted == 0,
            Becomes::World | Becomes::DataPack | Becomes::Instance => true,
        }
    }

    /// Whether there is nothing to ask about it.
    pub fn goes_without_saying(&self) -> bool {
        matches!(self.becomes, Becomes::Part)
            && self.file.kind == FileKind::Mod
            && self.file.known.is_some()
            && self.file.already.is_none()
            && self.file.misfit.is_none()
    }
}

/// Whether the files that a modpack brings for a game beside its mods have none
/// to go into here. One of Quadrant's own brings none.
pub fn is_without_game(pack: &PackFile, cx: &App) -> bool {
    pack.kind != FileKind::QuadrantPack
        && !crate::launcher::makes_game(pack.minecraft_version.as_deref(), pack.mod_loader, cx)
}

/// "Fabric · 1.21.1 · 42 files"
pub fn pack_facts(pack: &PackFile) -> String {
    let loader = (pack.mod_loader != ModLoader::Unknown).then(|| pack.mod_loader.to_string());
    let facts = loader.into_iter().chain(pack.minecraft_version.clone());
    let files = t_count("filesCount", pack.file_count(), &[]).to_string();
    facts.chain([files]).collect::<Vec<_>>().join(" · ")
}

fn about_pack(pack: &PackFile, server: Option<&PackServer>) -> SharedString {
    let sites = pack.other_sites();
    let sites =
        (!sites.is_empty()).then(|| t_with("packOtherSites", &[("sites", &sites.join(", "))]));
    let unlisted = (pack.unlisted > 0).then(|| t_count("importFileUnlisted", pack.unlisted, &[]));
    let warnings: Vec<_> = sites.into_iter().chain(unlisted).collect();
    let about = match warnings.is_empty() {
        false => warnings,
        true => vec![t_with("filesPack", &[("facts", &pack_facts(pack))])],
    };
    let server = server.map(pack_server::in_words);
    let server = server.map(|server| t_with("packServerIs", &[("server", &server)]));
    let about: Vec<_> = about.into_iter().chain(server).collect();
    about.join(" ").into()
}

fn about_part(file: &FoundFile, game: Option<&Game>) -> SharedString {
    match &file.already {
        Some(Already::Same) => return t("filesSame"),
        Some(Already::OtherVersion(name)) if !file.replaces() => {
            return t_with("filesBeside", &[("name", name)]);
        }
        _ => {}
    }
    if let (Some(misfit), Some(game)) = (&file.misfit, game) {
        return match misfit {
            Misfit::Loader(loaders) => {
                let made_for: Vec<_> = loaders.iter().map(ToString::to_string).collect();
                let values = [
                    ("loader", made_for.join(", ")),
                    ("own", game.loader.to_string()),
                ];
                let values = values
                    .each_ref()
                    .map(|(name, value)| (*name, value.as_str()));
                t_with("filesOtherLoader", &values)
            }
            Misfit::Minecraft(version) => {
                let values = [("version", version.as_str()), ("own", &game.version)];
                t_with("filesOtherMinecraft", &values)
            }
        };
    }
    if let Some(Already::OtherVersion(name)) = &file.already {
        return t_with("filesReplaces", &[("name", name)]);
    }
    match (file.kind, &file.known) {
        (FileKind::ResourcePack, _) => t("filesResourcePack"),
        (FileKind::ShaderPack, _) => t("filesShader"),
        (_, Some(known)) => {
            let site = source_label(&known.source);
            t_with("filesModFound", &[("site", &site)])
        }
        (_, None) if file.is_barred => t("filesModBarred"),
        (_, None) => t("filesModUnlisted"),
    }
}

/// What the mod is made for when that isn't what the modpack has.
fn tag(file: &FoundFile) -> Option<SharedString> {
    match file.misfit.as_ref()? {
        Misfit::Loader(loaders) => loaders.first().map(|loader| loader.to_string().into()),
        Misfit::Minecraft(version) => Some(version.clone().into()),
    }
}

#[cfg(feature = "launcher")]
fn worlds(host: &QuadrantHost, id: &str) -> anyhow::Result<Vec<String>> {
    host.launcher().worlds(id)
}

#[cfg(not(feature = "launcher"))]
fn worlds(_: &QuadrantHost, _: &str) -> anyhow::Result<Vec<String>> {
    Ok(Vec::new())
}

#[cfg(feature = "launcher")]
fn is_running(target: &Target, cx: &mut App) -> bool {
    use crate::instances::Instances;
    use quadrant_host::launcher::InstanceState;

    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    let own = target.instance().and_then(|id| instances.get(id));
    let plays = target.modpack().and_then(|pack| instances.playing(pack));
    own.into_iter()
        .chain(plays)
        .any(|info| info.state != InstanceState::Idle)
}

#[cfg(not(feature = "launcher"))]
fn is_running(_: &Target, _: &mut App) -> bool {
    false
}
