//! Mod loaders: which versions there are for a Minecraft version, and
//! installing one.
//!
//! [`install`] is what every start of an instance goes through. It finds the
//! version the instance wants, installs it when it is new, and answers with
//! the whole game ready to run. Without a network, or while a loader's server
//! doesn't answer, the last version that was installed has to do.
//!
//! Quadrant names the version files itself, as in `fabric-0.20.1-26.4.1`, and
//! keeps a [`record`] of each.

mod archive;
mod fabric_like;
mod forge;
mod installer;
mod order;
mod processors;
mod record;

use std::{path::PathBuf, time::Duration};

use serde_json::{Value, json};

use super::{
    files::{Check, Transfer},
    install::{InstallProgress, Installed, OnProgress, Step, install_version},
    instance::{InstanceLoader, LoaderVersion},
    shared::Shared,
};
use crate::{
    Result,
    error::{ErrorCode, is_temporary},
    fs::write_file_atomically,
    models::ModLoader,
};
use record::Record;

/// The loaders that Quadrant can install, in the order they are offered. The
/// others have no source that could be installed from.
pub const OFFERED: [ModLoader; 7] = [
    ModLoader::Fabric,
    ModLoader::Forge,
    ModLoader::NeoForge,
    ModLoader::Quilt,
    ModLoader::LegacyFabric,
    ModLoader::Ornithe,
    ModLoader::Babric,
];

/// How old the lists may be when a game starts: new versions come at most a
/// few times a day.
const AT_START: Duration = Duration::from_secs(60 * 60);

/// A version of a loader for some Minecraft version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedLoader {
    pub version: String,
    /// Whether it is meant for everybody, and not a beta.
    pub stable: bool,
    /// Whether its makers recommend it. Only Forge has such a mark.
    pub recommended: bool,
    /// Its version in the loader's Maven repository.
    published_as: String,
}

/// The versions of `kind` for the Minecraft version `minecraft`, the newest
/// first. There are none for a loader that doesn't have that version, or that
/// isn't [`OFFERED`]. `max_age` is how old the copy of the lists may be.
pub async fn versions(
    shared: &Shared,
    kind: ModLoader,
    minecraft: &str,
    max_age: Duration,
) -> Result<Vec<ListedLoader>> {
    match kind {
        ModLoader::Forge => forge::forge_versions(shared, minecraft, max_age).await,
        ModLoader::NeoForge => forge::neoforge_versions(shared, minecraft, max_age).await,
        kind => {
            let versions = fabric_like::versions(shared, kind, minecraft, max_age).await?;
            Ok(versions.unwrap_or_default())
        }
    }
}

/// [`versions`] of every loader at once. One whose server doesn't answer has
/// its error.
pub async fn available(
    shared: &Shared,
    minecraft: &str,
    max_age: Duration,
) -> Vec<(ModLoader, Result<Vec<ListedLoader>>)> {
    let asked = OFFERED.map(async |kind| {
        let versions = versions(shared, kind, minecraft, max_age).await;
        (kind, versions)
    });
    futures::future::join_all(asked).await
}

/// Which of `listed` is `wanted`. The latest is a beta only while there is
/// nothing else, and where no version is recommended the latest is meant.
pub fn choose<'a>(listed: &'a [ListedLoader], wanted: &LoaderVersion) -> Option<&'a ListedLoader> {
    candidates(listed, wanted).first().copied()
}

/// How many versions are tried when the newest is listed but isn't there yet.
const TRIES: usize = 3;

fn candidates<'a>(listed: &'a [ListedLoader], wanted: &LoaderVersion) -> Vec<&'a ListedLoader> {
    let of = |keep: &dyn Fn(&ListedLoader) -> bool| {
        let kept = listed.iter().filter(|loader| keep(loader));
        kept.take(TRIES).collect::<Vec<_>>()
    };
    let mut found = match wanted {
        LoaderVersion::Exact { version } => return of(&|loader| loader.version == *version),
        LoaderVersion::Recommended => of(&|loader| loader.recommended),
        LoaderVersion::Latest => Vec::new(),
    };
    if found.is_empty() {
        found = of(&|loader| loader.stable);
    }
    if found.is_empty() {
        found = of(&|_| true);
    }
    found
}

/// The loader that a game runs with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledLoader {
    pub kind: ModLoader,
    pub version: String,
    pub stable: bool,
    pub recommended: bool,
    /// Whether it is an older version because the wanted one couldn't be
    /// fetched.
    pub is_fallback: bool,
}

/// A game that is ready to run.
#[derive(Debug, Clone)]
pub struct InstalledGame {
    pub game: Installed,
    pub loader: Option<InstalledLoader>,
}

/// What Quadrant calls the version file of a loader.
fn version_id(kind: ModLoader, version: &str, minecraft: &str) -> String {
    let name = kind.modrinth_slug().unwrap_or("unknown");
    format!("{name}-{version}-{minecraft}")
}

/// Where the copy of a loader's list is.
fn list_path(shared: &Shared, kind: ModLoader, what: &str) -> PathBuf {
    let name = kind.modrinth_slug().unwrap_or("unknown");
    let lists = shared.loaders().join("lists");
    lists.join(format!("{name}-{what}.list"))
}

/// Installs the Minecraft version `minecraft` with the loader an instance
/// wants, or finds it installed.
pub async fn install(
    shared: &Shared,
    minecraft: &str,
    wanted: Option<&InstanceLoader>,
    check: Check,
    report: OnProgress<'_>,
) -> Result<InstalledGame> {
    let Some(wanted) = wanted else {
        let game = install_version(shared, minecraft, check, report).await?;
        return Ok(InstalledGame { game, loader: None });
    };
    if !OFFERED.contains(&wanted.kind) {
        return Err(ErrorCode::LoaderUnavailable.into());
    }
    let error = match install_wanted(shared, minecraft, wanted, check, report).await {
        Ok(game) => return Ok(game),
        Err(error) => error,
    };
    if matches!(wanted.version, LoaderVersion::Exact { .. }) || !is_temporary(&error) {
        return Err(error);
    }
    for record in installed_for(shared, minecraft, wanted) {
        let Some(record) = Record::read(shared, &record.id, check).await else {
            continue;
        };
        if let Ok(game) = install_version(shared, &record.id, check, report).await {
            log::warn!("Starting with the installed {}: {error:#}", record.id);
            return Ok(record.with(game, true));
        }
    }
    Err(error)
}

/// The complete versions of the wanted loader, the best one first.
fn installed_for(shared: &Shared, minecraft: &str, wanted: &InstanceLoader) -> Vec<Record> {
    let mut records = Record::all(shared);
    records.retain(|record| {
        record.complete && record.kind == wanted.kind && record.minecraft == minecraft
    });
    let recommended = wanted.version == LoaderVersion::Recommended;
    // Otherwise they stay in the order of their versions.
    records.sort_by_key(|record| (recommended && !record.recommended, !record.stable));
    records
}

async fn install_wanted(
    shared: &Shared,
    minecraft: &str,
    wanted: &InstanceLoader,
    check: Check,
    report: OnProgress<'_>,
) -> Result<InstalledGame> {
    report(InstallProgress {
        step: Step::Loader,
        transfer: Transfer::default(),
    });
    if let LoaderVersion::Exact { version } = &wanted.version {
        let id = version_id(wanted.kind, version, minecraft);
        if let Some(record) = Record::read(shared, &id, check).await {
            return finish(shared, record, check, report).await;
        }
    }
    let listed = versions(shared, wanted.kind, minecraft, AT_START).await?;
    let mut candidates = candidates(&listed, &wanted.version).into_iter().peekable();
    while let Some(loader) = candidates.next() {
        match install_listed(shared, minecraft, wanted.kind, loader, check, report).await {
            // Quilt's server lists some versions it then doesn't have.
            Err(error) if candidates.peek().is_some() && is_missing(&error) => {
                log::warn!("{:?} {} is listed but missing", wanted.kind, loader.version);
            }
            result => return result,
        }
    }
    Err(ErrorCode::LoaderUnavailable.into())
}

fn is_missing(error: &anyhow::Error) -> bool {
    ErrorCode::classify(error) == Some(ErrorCode::NotFound)
}

async fn install_listed(
    shared: &Shared,
    minecraft: &str,
    kind: ModLoader,
    loader: &ListedLoader,
    check: Check,
    report: OnProgress<'_>,
) -> Result<InstalledGame> {
    let id = version_id(kind, &loader.version, minecraft);
    let record = match Record::read(shared, &id, check).await {
        Some(record) => record,
        None => {
            log::info!("Installing {id}");
            let made = make(shared, &id, minecraft, kind, loader, report).await?;
            write_version_file(shared, &id, minecraft, made.version_file)?;
            let record = Record {
                id,
                kind,
                minecraft: minecraft.to_string(),
                version: loader.version.clone(),
                stable: loader.stable,
                recommended: loader.recommended,
                complete: false,
                files: made.files,
            };
            record.write(shared)?;
            record
        }
    };
    finish(shared, record, check, report).await
}

async fn make(
    shared: &Shared,
    id: &str,
    minecraft: &str,
    kind: ModLoader,
    loader: &ListedLoader,
    report: OnProgress<'_>,
) -> Result<installer::Made> {
    if !matches!(kind, ModLoader::Forge | ModLoader::NeoForge) {
        let file = fabric_like::version_file(shared, kind, minecraft, loader).await?;
        return Ok(installer::Made {
            version_file: file,
            files: Vec::new(),
        });
    }
    let job = installer::Job {
        shared,
        minecraft,
        id,
        report: &|transfer| {
            report(InstallProgress {
                step: Step::Loader,
                transfer,
            })
        },
    };
    installer::install(&job, forge::installer(shared, kind, minecraft, loader)).await
}

/// Writes a loader's version file under Quadrant's name for it.
fn write_version_file(shared: &Shared, id: &str, minecraft: &str, mut file: Value) -> Result<()> {
    file["id"] = json!(id);
    // Forge's older ones contain a copy of Minecraft's instead, without what
    // Mojang has added to its files since.
    file["inheritsFrom"] = json!(minecraft);
    let path = shared.version_file(id)?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    Ok(write_file_atomically(path, serde_json::to_vec(&file)?)?)
}

/// Gets the rest of the game for a loader that is there.
async fn finish(
    shared: &Shared,
    mut record: Record,
    check: Check,
    report: OnProgress<'_>,
) -> Result<InstalledGame> {
    let game = install_version(shared, &record.id, check, report).await?;
    if !record.complete {
        record.complete = true;
        record.write(shared)?;
    }
    Ok(record.with(game, false))
}

impl Record {
    fn with(self, game: Installed, is_fallback: bool) -> InstalledGame {
        InstalledGame {
            game,
            loader: Some(InstalledLoader {
                kind: self.kind,
                version: self.version,
                stable: self.stable,
                recommended: self.recommended,
                is_fallback,
            }),
        }
    }
}

/// Deletes the loaders that updates have replaced: every installed version
/// except those that `is_used` says yes to and the newest one for each
/// Minecraft version. Returns how many went. Don't call it while something is
/// being installed.
pub fn delete_replaced(shared: &Shared, is_used: impl Fn(ModLoader, &str, &str) -> bool) -> usize {
    let mut kept: Vec<Record> = Vec::new();
    let mut replaced = Vec::new();
    for record in Record::all(shared) {
        let is_newest = !kept.iter().any(|newer| {
            newer.kind == record.kind && newer.minecraft == record.minecraft && newer.complete
        });
        if is_newest || is_used(record.kind, &record.minecraft, &record.version) {
            kept.push(record);
        } else {
            replaced.push(record);
        }
    }
    let deleted = replaced.iter().filter(|record| {
        record
            .delete(shared, &kept)
            .inspect_err(|error| log::warn!("Couldn't delete {}: {error:#}", record.id))
            .is_ok()
    });
    deleted.count()
}

#[cfg(test)]
mod tests;
