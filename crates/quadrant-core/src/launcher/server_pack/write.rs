//! Making a server pack: everything goes into a folder beside where it will be,
//! which gets its name once it is whole.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use super::{
    ServerOptions, ServerPlan,
    scripts::{self, LOG_CONFIG, Script},
};
use crate::{
    Result,
    archive::ArchiveWriter,
    error::ErrorCode,
    events::{HostEvent, Progress},
    export_parts::find_files,
    fs::hash_file,
    give_up::GiveUp,
    launcher::{
        files::{self, Check, Expected, FileJob},
        loaders,
        manifest::is_older,
        natives::PartialFolder,
        shared::Shared,
        version::Version,
    },
    models::{ModLoader, Transfer},
    ports::EventSink,
};

/// Where a server pack goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// A folder that isn't there yet, or is empty.
    Folder(PathBuf),
    Zip(PathBuf),
}

impl Destination {
    pub fn path(&self) -> &Path {
        match self {
            Self::Folder(path) | Self::Zip(path) => path,
        }
    }

    /// Fails if there are files in the folder. An archive that is there is
    /// replaced.
    pub fn check(&self) -> Result<()> {
        match self {
            Self::Folder(folder) => require_empty(folder),
            Self::Zip(_) => Ok(()),
        }
    }
}

/// How much of it is done once the loader's server is there, and once the files
/// of the modpack are.
const WITH_SERVER: f64 = 0.7;
const WITH_MODPACK: f64 = 0.85;

/// Makes the server pack of `plan` at `to`. It is all there at the end or not at
/// all, also when the future is dropped. Fails with
/// [`ErrorCode::LocalFileChanged`] when a mod isn't what it was when the plan was
/// made.
///
/// Progress is told through [`HostEvent::ExportProgress`].
pub async fn write(
    shared: &Shared,
    plan: &ServerPlan,
    options: &ServerOptions,
    to: &Destination,
    events: &(impl EventSink + Clone + Send + Sync + 'static),
) -> Result<()> {
    to.check()?;
    log::info!(
        "Making a server of \"{}\" in {}",
        plan.modpack,
        to.path().display()
    );
    let staging = PartialFolder::beside(to.path())?;
    let climb = Mutex::new(Climb::default());
    let report = |transfer: Transfer| {
        let mut climb = climb.lock().unwrap_or_else(PoisonError::into_inner);
        let progress = Progress::new(climb.at(transfer) * WITH_SERVER);
        events.publish(HostEvent::ExportProgress(progress));
    };
    let version = Version::load(shared, &plan.minecraft_version).await?;
    let loader = plan.loader();
    let start = loaders::put_server(shared, &version, &loader, &staging.0, &report).await?;
    let has_log = needs_log_config(plan);
    if has_log {
        let job = log_config(shared, staging.0.join(LOG_CONFIG));
        files::fetch_all(vec![job], Check::Quick, &|_| {}).await?;
    }

    let give_up = GiveUp::default();
    let _gives_up = give_up.when_dropped();
    let (plan, options, to) = (plan.clone(), options.clone(), to.clone());
    let events = events.clone();
    let finish = move || {
        let work = Work {
            plan: &plan,
            options: &options,
            folder: &staging.0,
            give_up: &give_up,
            tell: &|fraction| {
                events.publish(HostEvent::ExportProgress(Progress::new(fraction)));
            },
        };
        work.copy_modpack()?;
        let scripts = scripts::all(&plan, &start, options.memory, has_log);
        work.write_scripts(&scripts)?;
        match &to {
            Destination::Folder(folder) => {
                give_up.check()?;
                to.check()?;
                let _ = std::fs::remove_dir(folder);
                std::fs::rename(&staging.0, folder)?;
            }
            Destination::Zip(path) => work.pack(path)?,
        }
        events.publish(HostEvent::ExportProgress(Progress::DONE));
        Ok(())
    };
    tokio::task::spawn_blocking(finish).await?
}

fn require_empty(folder: &Path) -> Result<()> {
    match std::fs::read_dir(folder) {
        Ok(mut files) => match files.next() {
            Some(_) => Err(ErrorCode::FolderNotEmpty.into()),
            None => Ok(()),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Fabric's and Quilt's servers log with what Minecraft brings. Forge has its
/// own, which its last versions brought up to date.
fn needs_log_config(plan: &ServerPlan) -> bool {
    matches!(plan.mod_loader, ModLoader::Fabric | ModLoader::Quilt)
        && is_older(&plan.minecraft_version, "1.17")
}

/// What Mojang tells servers of 1.12 to 1.16 to log with.
fn log_config(shared: &Shared, path: PathBuf) -> FileJob {
    const SHA1: &str = "02937d122c86ce73319ef9975b58896fc1b491d1";
    FileJob {
        url: Some(format!("{}/{SHA1}/{LOG_CONFIG}", shared.sources.objects)),
        path,
        size: None,
        expected: Expected::Sha1(SHA1.to_string()),
        executable: false,
    }
}

/// How far several transfers have come whose number isn't known: each new one
/// gets half of what is left.
#[derive(Default)]
struct Climb {
    start: f64,
    at: f64,
    last: f64,
}

impl Climb {
    fn at(&mut self, transfer: Transfer) -> f64 {
        let of = |done: u64, all: u64| done as f64 / all.max(1) as f64;
        let fraction = match transfer.bytes {
            0 => of(transfer.files_done, transfer.files),
            bytes => of(transfer.bytes_done, bytes),
        };
        if fraction < self.last {
            self.start = self.at;
        }
        self.last = fraction;
        self.at = self.start + (1. - self.start) / 2. * fraction.min(1.);
        self.at
    }
}

struct Work<'a> {
    plan: &'a ServerPlan,
    options: &'a ServerOptions,
    folder: &'a Path,
    give_up: &'a GiveUp,
    tell: &'a dyn Fn(f64),
}

impl Work<'_> {
    fn copy_modpack(&self) -> Result<()> {
        let mods = self.plan.mods.iter();
        let mods: Vec<_> = mods
            .filter(|it| self.options.mods.contains(&it.file_name))
            .collect();
        let offered: HashSet<_> = self.plan.parts.iter().map(|it| &it.part).collect();
        let parts = self.options.parts.iter();
        let parts = parts.filter(|part| offered.contains(part)).cloned();
        let files = match &self.plan.game_folder {
            Some(game) => find_files(game, &parts.collect(), &mut || self.give_up.check())?,
            None => Vec::new(),
        };
        let all = (mods.len() + files.len()).max(1) as f64;
        let mut done = 0.;
        let mut advance = || {
            done += 1.;
            (self.tell)(WITH_SERVER + (WITH_MODPACK - WITH_SERVER) * done / all);
        };
        let folder = self.folder.join("mods");
        std::fs::create_dir_all(&folder)?;
        for it in mods {
            self.give_up.check()?;
            let to = folder.join(&it.file_name);
            std::fs::copy(&it.from, &to)?;
            if hash_file(&to)?.sha512 != it.sha512 {
                return Err(ErrorCode::LocalFileChanged.into());
            }
            advance();
        }
        for file in files {
            self.give_up.check()?;
            let to = self.folder.join(&file.name);
            if let Some(folder) = to.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::copy(&file.source, &to)?;
            advance();
        }
        Ok(())
    }

    fn write_scripts(&self, scripts: &[Script]) -> Result<()> {
        for script in scripts {
            let path = self.folder.join(script.name);
            std::fs::write(&path, &script.text)?;
            if script.is_program {
                files::make_executable(&path)?;
            }
        }
        Ok(())
    }

    /// Puts the folder into an archive at `path`.
    fn pack(&self, path: &Path) -> Result<()> {
        let mut names = Vec::new();
        names_in(self.folder, "", &mut names)?;
        names.sort();
        let all = names.len().max(1) as f64;
        let mut archive = ArchiveWriter::create(path)?;
        for (done, name) in names.iter().enumerate() {
            let contents = std::fs::File::open(self.folder.join(name))?;
            if name == "start.sh" {
                archive.add_program(name, contents, self.give_up)?;
            } else {
                archive.add(name, contents, self.give_up)?;
            }
            (self.tell)(WITH_MODPACK + (1. - WITH_MODPACK) * done as f64 / all);
        }
        archive.finish()
    }
}

/// The files in `folder`, with `/` between the names.
pub(super) fn names_in(folder: &Path, before: &str, names: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = format!("{before}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            names_in(&entry.path(), &format!("{name}/"), names)?;
        } else {
            names.push(name);
        }
    }
    Ok(())
}
