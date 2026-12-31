//! Making a modpack of one that came as a file. All of it or nothing: the pack
//! gets its files when every one is there, and the folder of the game that it
//! fills is one nobody plays yet.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

mod files;

use super::{
    AnnouncedInstall, download_missing_files,
    same_file::{files_of, keep_one_per_file},
    unfinished::Unfinished,
};
use crate::{
    Result,
    download::{get_file, safe_download_file_name},
    error::ErrorCode,
    events::{HostEvent, ModProgress, ModStage, Progress},
    fs::{hash_file, is_portable_file_name, write_file_atomically},
    give_up::GiveUp,
    identify::FileKind,
    install::{ProjectRef, count_installed},
    missing_files,
    models::{FileInPack, InstalledMod, InstalledModpack, ModSource, NO_VERSION},
    on_off,
    pack_dir::{
        MANIFEST, PackDir, clean_name, files::move_into_folders, validate_new_modpack_name,
    },
    pack_file::{
        PackFile,
        contents::{Contents, PackMod, resolve},
        missing::MissingFile,
    },
    ports::{EventSink, SettingsStore},
    providers::{Provider, UnknownJar, on_curseforge, on_modrinth},
    twins::enabled_providers,
};
use files::{download_others, unpack};

/// What to make of a pack's file.
#[derive(Debug, Clone)]
pub struct PackImport {
    pub pack: PackFile,
    /// What the new modpack is called. [`free_pack_name`] finds one.
    pub name: String,
    /// Whether the mods that the pack leaves to the player are turned on.
    pub turn_on_optional: bool,
    /// The address of the picture it has on the website it is from.
    pub icon: Option<String>,
}

/// Downloads a modpack's file, called a version on Modrinth, from its provider.
/// [`HostEvent::ModProgress`] tells how far it is, under the project's id.
pub async fn fetch_pack(
    project: &ProjectRef,
    file_id: &str,
    events: &impl EventSink,
) -> Result<PackFile> {
    let file = project.provider.release(&project.id, file_id).await?.file;
    if file.is_barred() {
        return Err(ErrorCode::ThirdPartyDownloadDisabled.into());
    }
    safe_download_file_name(&file.download_url, &project.provider.into())?;
    let downloaded = get_file(file, |progress| {
        events.publish(HostEvent::ModProgress(ModProgress {
            mod_id: project.id.clone(),
            modpack: None,
            stage: ModStage::Download,
            progress,
        }));
    })
    .await?;
    tokio::task::spawn_blocking(move || PackFile::read(&downloaded)).await?
}

/// What came of an import.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportedPack {
    pub name: String,
    /// What the player has to get. The pack remembers it, see
    /// [`missing_files`].
    pub missing: Vec<MissingFile>,
    /// The mods that came turned off, since the pack leaves them to the player.
    pub turned_off: Vec<String>,
    /// How many files, such as settings, were left out because they go
    /// into the folder of a game and there was none for them.
    pub left_out: usize,
}

/// `wanted` as the name of a new modpack: without what a folder's name can't
/// have, and with a number when there is one of that name already.
pub fn free_pack_name(mc_folder: &Path, wanted: &str) -> Result<String> {
    const LONGEST: usize = 80;
    let cleaned: String = clean_name(wanted)
        .unwrap_or_default()
        .chars()
        .take(LONGEST)
        .collect();
    let cleaned = cleaned.trim_matches([' ', '.']);
    let base = if is_portable_file_name(cleaned) {
        cleaned
    } else {
        "Modpack"
    };
    let taken: HashSet<_> = PackDir::all(mc_folder)?
        .iter()
        .map(|pack| pack.name().to_lowercase())
        .collect();
    let mut name = base.to_string();
    let mut number = 2;
    while taken.contains(&name.to_lowercase()) {
        name = format!("{base} {number}");
        number += 1;
    }
    Ok(name)
}

/// Makes a new modpack of `import`. What isn't for its folder goes to `game`,
/// the folder of a game that nobody plays yet, or is left out without one.
///
/// Progress is told as that of any modpack, through
/// [`HostEvent::ModpackDownloadProgress`]. Dropping the future gives up and
/// leaves nothing of the pack; what is in `game` then is for the caller to
/// remove.
pub async fn import_modpack(
    mc_folder: &Path,
    import: PackImport,
    game: Option<&Path>,
    settings: &impl SettingsStore,
    events: &impl EventSink,
) -> Result<ImportedPack> {
    let PackImport {
        pack: file,
        name,
        turn_on_optional,
        icon: _,
    } = import;
    validate_new_modpack_name(&name)?;
    log::info!("Making the modpack \"{name}\" of {}", file.path.display());
    let pack = PackDir::at(mc_folder, &name);
    let folder = pack.path();
    let is_taken = || folder.symlink_metadata().is_ok();
    if is_taken() {
        return Err(ErrorCode::ModpackExists.into());
    }
    let unfinished = Unfinished::create(mc_folder)?;
    let files = unfinished.folder().to_path_buf();
    let mut announced = AnnouncedInstall {
        modpack: name.clone(),
        event_sink: events,
        finished: false,
    };

    let enabled = enabled_providers(&settings.entries()?);
    let Contents {
        mods,
        others,
        missing,
    } = resolve(&file, &enabled).await?;
    let facts: HashMap<_, _> = mods.iter().filter_map(Facts::of).collect();
    let mut config = InstalledModpack {
        mod_config_version: String::new(),
        quadrant_version: String::new(),
        name: name.clone(),
        version: file
            .minecraft_version
            .clone()
            .unwrap_or_else(|| NO_VERSION.to_string()),
        mod_loader: file.mod_loader,
        mods: mods.into_iter().map(|it| it.entry).collect(),
    };
    keep_one_per_file(&mut config.mods, enabled.first().copied())?;
    let mut wanted = files_of(&config.mods)?;

    let give_up = GiveUp::default();
    // After the folder, so that it is dropped before that is deleted.
    let _gives_up = give_up.when_dropped();

    let mut left_out = {
        let (files, game) = (files.clone(), game.map(Path::to_path_buf));
        // Its own export has the listed files too.
        let listed = if file.kind == FileKind::QuadrantPack {
            HashSet::new()
        } else {
            wanted.iter().map(FileInPack::key).collect()
        };
        let (file, give_up) = (file.clone(), give_up.clone());
        tokio::task::spawn_blocking(move || {
            unpack(&file, &listed, &files, game.as_deref(), &give_up)
        })
        .await??
    };
    let brought = if file.kind == FileKind::QuadrantPack {
        // One that an older version exported has everything at the top.
        move_into_folders(&files, &config.mods);
        keep_brought(&mut config.mods, &mut wanted, &files).await?
    } else {
        Vec::new()
    };

    let total = others.len() + config.mods.len();
    let mut downloaded: Vec<_> = others.iter().filter_map(|it| it.source.site()).collect();
    left_out += download_others(&others, &files, game, &give_up, |done| {
        events.publish(HostEvent::ModpackDownloadProgress {
            modpack: name.clone(),
            progress: Progress::of(done, total as u64 + 1),
        });
    })
    .await?;
    let old = InstalledModpack {
        mods: brought,
        ..config.clone()
    };
    let after_others = After {
        events,
        share: Progress::of(others.len() as u64, total as u64 + 1).fraction(),
    };
    downloaded.extend(
        download_missing_files(
            &mut config,
            &wanted,
            &files,
            &files,
            Some(&old),
            &after_others,
        )
        .await?,
    );
    let turned_off = {
        let (files, wanted) = (files.clone(), wanted.clone());
        tokio::task::spawn_blocking(move || {
            check_and_turn_off(&files, &wanted, &facts, !turn_on_optional)
        })
        .await??
    };
    let turned_off = wanted
        .iter()
        .zip(&config.mods)
        .filter(|(file, _)| turned_off.contains(*file))
        .map(|(_, entry)| entry.display_name().to_string())
        .collect();
    let (kept, missing): (Vec<_>, Vec<_>) = missing.into_iter().unzip();
    missing_files::write(&files, &kept)?;

    let lock = pack.lock()?;
    write_file_atomically(files.join(MANIFEST), pack.manifest_text(config)?)?;
    // Asked again, as the downloads can take long. A new name would replace an
    // empty folder.
    if is_taken() {
        return Err(ErrorCode::ModpackExists.into());
    }
    std::fs::rename(&files, &folder)?;
    announced.finished = true;
    drop(lock);
    drop(unfinished);

    events.publish(HostEvent::ModpackDownloadProgress {
        modpack: name.clone(),
        progress: Progress::DONE,
    });
    count_installed(settings, &downloaded);
    Ok(ImportedPack {
        name,
        missing,
        turned_off,
        left_out,
    })
}

/// What the pack says of a mod's file and its entry doesn't.
struct Facts {
    sha1: Option<String>,
    is_optional: bool,
}

impl Facts {
    /// By the [key](FileInPack::key) of the file.
    fn of(it: &PackMod) -> Option<(String, Self)> {
        let file = on_off::file_of(&it.entry)?;
        let facts = Self {
            // The entry's SHA-512 is checked during the download.
            sha1: it.sha1.clone().filter(|_| it.entry.sha512.is_none()),
            is_optional: it.is_optional,
        };
        Some((file.key(), facts))
    }
}

/// The progress of what comes after the first `share` of all the work.
struct After<'a, E> {
    events: &'a E,
    share: f64,
}

impl<E: EventSink> EventSink for After<'_, E> {
    fn publish(&self, event: HostEvent) {
        self.events.publish(match event {
            HostEvent::ModpackDownloadProgress { modpack, progress } => {
                let rest = (1. - self.share) * progress.fraction();
                HostEvent::ModpackDownloadProgress {
                    modpack,
                    progress: Progress::new(self.share + rest).unfinished(),
                }
            }
            event => event,
        });
    }
}

/// Of the listed mods whose files came along in `staging`, returns those that
/// are what the manifest says, so that they needn't be downloaded. One that
/// isn't keeps its file and loses its entry: whoever made the archive would
/// otherwise decide what passes for a mod from Modrinth.
async fn keep_brought(
    mods: &mut Vec<InstalledMod>,
    files: &mut Vec<FileInPack>,
    staging: &Path,
) -> Result<Vec<InstalledMod>> {
    // One that is off stays off.
    let there: Vec<_> = files
        .iter()
        .filter_map(|file| {
            let there = on_off::find_file(&file.folder_in(staging), &file.name)?;
            Some((file.to_string(), there.path))
        })
        .filter(|(_, path)| path.is_file())
        .collect();
    let jars = tokio::task::spawn_blocking(move || {
        there
            .into_iter()
            .map(|(name, path)| UnknownJar::read(&path, name))
            .collect::<std::io::Result<Vec<_>>>()
    })
    .await??;
    // Each site only about its own, so that one that is down keeps out nothing
    // but those.
    let of = |site| {
        let from: HashSet<_> = files
            .iter()
            .zip(mods.iter())
            .filter(|(_, entry)| entry.source.site() == Some(site))
            .map(|(file, _)| file.to_string())
            .collect();
        let jars = jars.iter();
        let jars = jars.filter(|jar| from.contains(&jar.file_name));
        jars.cloned().collect::<Vec<_>>()
    };
    let from_modrinth = of(Provider::Modrinth);
    let sha1s: Vec<_> = from_modrinth.iter().map(|jar| jar.sha1.as_str()).collect();
    let on_modrinth = on_modrinth(&sha1s).await?;
    let from_curseforge = of(Provider::CurseForge);
    let on_curseforge = if Provider::CurseForge.is_available() {
        on_curseforge(&from_curseforge).await?
    } else {
        HashMap::new()
    };
    let is_genuine = |entry: &InstalledMod, jar: &UnknownJar| match entry.source {
        ModSource::Modrinth => on_modrinth
            .get(&jar.sha1)
            .is_some_and(|found| found.project == entry.id),
        ModSource::CurseForge => on_curseforge
            .get(&jar.sha1)
            .is_some_and(|found| found.project.to_string() == entry.id),
        ModSource::Quadrant => jar.sha512 == entry.id,
        ModSource::Online => entry.sha512.as_ref() == Some(&jar.sha512),
    };

    let jars: HashMap<_, _> = jars
        .iter()
        .map(|jar| (jar.file_name.as_str(), jar))
        .collect();
    let mut brought = Vec::new();
    let entries = std::mem::take(mods).into_iter().zip(std::mem::take(files));
    for (mut entry, file) in entries {
        if let Some(jar) = jars.get(file.to_string().as_str()) {
            if !is_genuine(&entry, jar) {
                log::warn!("{file} isn't the file of {} that it is listed as", entry.id);
                continue;
            }
            entry.sha512 = Some(jar.sha512.clone());
            brought.push(entry.clone());
        }
        mods.push(entry);
        files.push(file);
    }
    Ok(brought)
}

/// Checks the files that only have a SHA-1, and turns those off that the
/// player is to turn on. Returns these.
fn check_and_turn_off(
    folder: &Path,
    files: &[FileInPack],
    facts: &HashMap<String, Facts>,
    turn_off: bool,
) -> Result<HashSet<FileInPack>> {
    let mut turned_off = HashSet::new();
    for file in files {
        let Some(facts) = facts.get(&file.key()) else {
            continue;
        };
        let path = file.path_in(folder);
        if let Some(sha1) = &facts.sha1
            && !hash_file(&path)?.sha1.eq_ignore_ascii_case(sha1)
        {
            return Err(ErrorCode::Checksum.into());
        }
        if facts.is_optional && turn_off {
            let off = file.renamed(on_off::off_name(&file.name));
            std::fs::rename(&path, off.path_in(folder))?;
            turned_off.insert(file.clone());
        }
    }
    Ok(turned_off)
}

#[cfg(test)]
mod tests;
