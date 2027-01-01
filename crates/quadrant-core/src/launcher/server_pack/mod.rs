//! A modpack as a dedicated server: a folder, or an archive of one, that runs on
//! a computer with Java and nothing else.
//!
//! [`plan`] says what would be in it before anything is written: which mods a
//! server has use for and who says so, and which parts of the game's folder the
//! user can take along. [`write`] fetches the loader's server and Minecraft's
//! from who makes them, and puts the rest beside it with what starts it.
//!
//! Nobody has agreed to Minecraft's EULA in it. Whoever runs the server does
//! that, and the readme says where.

mod scripts;
mod sides;
#[cfg(test)]
mod tests;
mod write;

use std::{collections::BTreeSet, path::PathBuf};

use serde::{Deserialize, Serialize};

pub use crate::export_parts::{ExportChoice, ExportPart};
pub use sides::{Reason, Verdict};
pub use write::{Destination, write};

use super::{
    instance::{InstanceLoader, LoaderVersion},
    loaders::{self, PinnedLoader},
    platform,
    shared::Shared,
    version::Version,
};
use crate::{
    Result,
    error::ErrorCode,
    export_parts::find_parts,
    game_dir::GameDir,
    give_up::GiveUp,
    models::{ContentKind, ModLoader, Side, stated_version},
    modpacks::needs::PackNeeds,
    on_off::entry_file,
    pack_dir::PackDir,
    providers::{Provider, UnknownJar, sides_of},
};
use sides::{Known, decide};

/// The least and the most memory in MB that a server can be told to take.
pub const MEMORY: std::ops::RangeInclusive<u64> = 512..=1024 * 1024;

/// A mod of the modpack that is on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMod {
    pub name: String,
    pub file_name: String,
    pub size: u64,
    #[serde(flatten)]
    pub verdict: Verdict,
    /// What it needs and no mod that is on brings, by the ids in jars.
    pub lacks: Vec<String>,
    #[serde(skip)]
    from: PathBuf,
    #[serde(skip)]
    sha512: String,
    /// For each thing it needs, the places of the mods that bring it.
    #[serde(skip)]
    needs: Vec<Vec<usize>>,
}

/// What a server pack would be made of.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerPlan {
    pub modpack: String,
    pub minecraft_version: String,
    pub mod_loader: ModLoader,
    pub loader_version: String,
    /// The version of Java that runs it.
    pub java: u32,
    /// In the order of their names.
    pub mods: Vec<ServerMod>,
    /// What the folder of the game that plays the modpack has for a server.
    #[serde(skip)]
    pub parts: Vec<ExportChoice>,
    /// The mods whose files aren't there.
    pub missing: Vec<String>,
    /// The websites that didn't say what they know of the mods.
    pub silent: Vec<Provider>,
    #[serde(skip)]
    game_folder: Option<PathBuf>,
}

/// What the user wants in a server pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerOptions {
    /// By the names of their files.
    pub mods: BTreeSet<String>,
    pub parts: BTreeSet<ExportPart>,
    /// The most that the server takes, in MB.
    pub memory: u64,
}

/// A mod that wouldn't start, since what it needs is left out or isn't in the
/// modpack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Unmet {
    pub name: String,
    pub needs: Vec<String>,
}

/// Whether a server pack can be made for `loader`.
pub fn supports(loader: ModLoader) -> bool {
    loaders::WITH_SERVER.contains(&loader)
}

/// Finds out what a server of `pack` would have. `game` is the folder of the
/// game that plays it, and `loader_version` the one that game is set to; without
/// it a server gets the newest. `providers` are asked about the mods that don't
/// say themselves where they run.
pub async fn plan(
    shared: &Shared,
    pack: &PackDir,
    game: Option<&GameDir>,
    loader_version: Option<String>,
    providers: &[Provider],
) -> Result<ServerPlan> {
    let manifest = pack.manifest_or_empty()?;
    let kind = manifest.mod_loader;
    if !supports(kind) {
        return Err(ErrorCode::ServerLoaderUnsupported.into());
    }
    let minecraft = stated_version(&manifest.version).ok_or(ErrorCode::GameVersionMissing)?;
    let version = Version::load(shared, minecraft).await?;
    if version.server.is_none() {
        return Err(ErrorCode::ServerUnavailable.into());
    }
    let wanted = InstanceLoader {
        kind,
        version: match loader_version {
            Some(version) => LoaderVersion::Exact { version },
            None => LoaderVersion::Latest,
        },
    };
    let loader = loaders::pin(shared, minecraft, &wanted).await?;

    let give_up = GiveUp::default();
    let _gives_up = give_up.when_dropped();
    let needs = PackNeeds::read(pack).await?;
    let game_folder = game.map(|game| game.root().to_path_buf());
    let folder = game_folder.clone();
    let (found, parts) = tokio::task::spawn_blocking(move || {
        Ok::<_, anyhow::Error>((
            read_mods(&needs, &give_up)?,
            folder.map_or(Ok(Vec::new()), |folder| {
                find_parts(&folder, &mut || give_up.check())
            })?,
        ))
    })
    .await??;

    let unsaid = found.iter().filter(|it| !it.is_settled());
    let unsaid: Vec<_> = unsaid.map(|it| it.jar.clone()).collect();
    let mut sides = sides_of(&unsaid, providers).await;
    if unsaid.iter().all(|jar| sides.found.contains_key(&jar.sha1)) {
        // The other website knew it all.
        sides.silent.clear();
    }
    let known: Vec<_> = (found.iter())
        .map(|it| Known {
            name: it.name.clone(),
            jar: it.side,
            seems_client: it.seems_client,
            site: sides.found.get(&it.jar.sha1).copied(),
            needs: it.needs.clone(),
        })
        .collect();
    let mods = decide(&known).into_iter().zip(found);
    let mods = mods.map(|(verdict, it)| ServerMod {
        verdict,
        name: it.name,
        file_name: it.jar.file_name,
        size: it.jar.size,
        lacks: it.lacks,
        from: it.path,
        sha512: it.jar.sha512,
        needs: it.needs,
    });
    let pack_folder = pack.path();
    let gone = manifest.mods.iter().filter(|entry| {
        ContentKind::of(entry.content_type()).is_none() && entry_file(&pack_folder, entry).is_none()
    });
    Ok(ServerPlan {
        modpack: pack.name().to_string(),
        minecraft_version: minecraft.to_string(),
        mod_loader: kind,
        loader_version: loader.version,
        java: version.java.major,
        mods: mods.collect(),
        parts: parts
            .into_iter()
            .filter(|it| is_offered(&it.part))
            .collect(),
        missing: gone.map(|entry| entry.name.clone()).collect(),
        silent: sides.silent,
        game_folder,
    })
}

/// A mod on the disk.
struct Found {
    name: String,
    path: PathBuf,
    jar: UnknownJar,
    side: Option<Side>,
    seems_client: bool,
    needs: Vec<Vec<usize>>,
    lacks: Vec<String>,
}

impl Found {
    /// Whether its jar leaves nothing to ask a website.
    fn is_settled(&self) -> bool {
        matches!(self.side, Some(Side::Client | Side::Server))
    }
}

/// The mods of a pack that are on. They come in the order of their names, which
/// is what their `needs` count by.
fn read_mods(needs: &PackNeeds, give_up: &GiveUp) -> Result<Vec<Found>> {
    let mods = needs.on_a_server();
    let mut order: Vec<_> = (0..mods.len()).collect();
    order.sort_by_cached_key(|place| (mods[*place].name.to_lowercase(), mods[*place].path));
    let mut place_of = vec![0; mods.len()];
    for (new, old) in order.iter().enumerate() {
        place_of[*old] = new;
    }
    let found = order.iter().map(|place| {
        give_up.check()?;
        let it = &mods[*place];
        let file_name = it.path.file_name().unwrap_or_default().to_string_lossy();
        let moved = |needs: &Vec<usize>| needs.iter().map(|old| place_of[*old]).collect();
        Ok(Found {
            name: it.name.to_string(),
            path: it.path.to_path_buf(),
            jar: UnknownJar::read(it.path, file_name.into_owned())?,
            side: it.side,
            seems_client: it.seems_client,
            lacks: it.lacks.clone(),
            needs: it.needs.iter().map(moved).collect(),
        })
    });
    found.collect()
}

/// Whether a server can have use for a part of a game's folder. What the server
/// brings itself isn't asked about, and neither is a consent to the EULA that
/// was given for something else.
fn is_offered(part: &ExportPart) -> bool {
    const OWN: [&str; 11] = [
        "eula.txt",
        "libraries",
        "versions",
        "world",
        "saves",
        "server.jar",
        "start.sh",
        "start.bat",
        "readme.txt",
        "assets",
        "crash-reports",
    ];
    match part {
        ExportPart::Config => true,
        ExportPart::Other(name) => {
            let name = name.to_lowercase();
            let is_launched = name.ends_with(".jar") || name.starts_with("minecraft_server");
            !OWN.contains(&name.as_str()) && !is_launched
        }
        _ => false,
    }
}

/// Whether most servers want `part`: what the mods are set to, and scripts.
fn is_usual(part: &ExportPart) -> bool {
    match part {
        ExportPart::Config => true,
        ExportPart::Other(name) => ["kubejs", "scripts"].contains(&name.as_str()),
        _ => false,
    }
}

impl ServerPlan {
    /// What goes in while the user says nothing else.
    pub fn usual(&self) -> ServerOptions {
        let mods = self.mods.iter().filter(|it| it.verdict.is_in());
        let parts = self.parts.iter().map(|it| &it.part);
        ServerOptions {
            mods: mods.map(|it| it.file_name.clone()).collect(),
            parts: parts.filter(|part| is_usual(part)).cloned().collect(),
            memory: platform::suggested_memory(platform::total_memory()),
        }
    }

    /// The mods in `options` that need what the server wouldn't have.
    pub fn unmet(&self, options: &ServerOptions) -> Vec<Unmet> {
        let is_in = |it: &ServerMod| options.mods.contains(&it.file_name);
        let mods = self.mods.iter().filter(|it| is_in(it));
        let unmet = mods.map(|it| {
            let lacks = it.lacks.iter().cloned();
            let missed = it.needs.iter().filter_map(|brought| {
                let mut brought = brought.iter().map(|place| &self.mods[*place]);
                let first = brought.clone().next()?;
                (!brought.any(is_in)).then(|| first.name.clone())
            });
            Unmet {
                name: it.name.clone(),
                needs: missed
                    .chain(lacks)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            }
        });
        unmet.filter(|it| !it.needs.is_empty()).collect()
    }

    fn loader(&self) -> PinnedLoader {
        PinnedLoader {
            kind: self.mod_loader,
            version: self.loader_version.clone(),
        }
    }
}
