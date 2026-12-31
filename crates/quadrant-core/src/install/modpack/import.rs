//! Making a modpack of one that came as a file. All of it or nothing: the pack
//! gets its files when every one is there, and the folder of the game that it
//! fills is one nobody plays yet.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use futures::StreamExt as _;

use super::{
    AnnouncedInstall, DOWNLOAD_CONCURRENCY, download_missing_files,
    folders::{FileSwap, NewPackFolder, StagingDir},
    same_file::keep_one_per_file,
};
use crate::{
    Result,
    archive::{Archive, GiveUp, relative},
    download::{get_file, safe_download_file_name},
    error::ErrorCode,
    events::{HostEvent, ModProgress, ModStage, Progress},
    fs::{hash_file, is_portable_file_name},
    identify::FileKind,
    install::{ProjectRef, count_installed},
    missing_files,
    models::{InstalledMod, InstalledModpack, ModSource, NO_VERSION},
    on_off,
    pack_dir::{PackDir, clean_name, is_own_file, validate_new_modpack_name},
    pack_file::{
        PackFile,
        contents::{Contents, OtherFile, PackMod, resolve},
        missing::MissingFile,
    },
    ports::{EventSink, SettingsStore},
    providers::{Provider, UnknownJar, on_curseforge, on_modrinth},
    twins::enabled_providers,
};

/// What to make of a pack's file.
#[derive(Debug, Clone)]
pub struct PackImport {
    pub pack: PackFile,
    /// What the new modpack is called. [`free_pack_name`] finds one.
    pub name: String,
    /// Whether the mods that the pack leaves to the player are turned on.
    pub turn_on_optional: bool,
}

/// Downloads a modpack's file, called a version on Modrinth, from its provider.
/// [`HostEvent::ModProgress`] tells how far it is, under the project's id.
pub async fn fetch_pack(
    project: &ProjectRef,
    file_id: &str,
    events: &impl EventSink,
) -> Result<PackFile> {
    let file = project.provider.file(&project.id, file_id).await?;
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
    /// How many files, such as settings and resource packs, were left out
    /// because they go into the folder of a game and there was none for them.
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
    } = import;
    validate_new_modpack_name(&name)?;
    log::info!("Making the modpack \"{name}\" of {}", file.path.display());
    let pack = PackDir::at(mc_folder, &name);
    let folder = pack.path();
    let mut new_folder = NewPackFolder::create(&folder)?.ok_or(ErrorCode::ModpackExists)?;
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
    let mut names = keep_one_per_file(&mut config.mods, enabled.first().copied())?;

    let staging = folder.join(".quadrant-import");
    std::fs::create_dir(&staging)?;
    let staging = StagingDir(staging);
    let files = staging.0.join("files");
    std::fs::create_dir(&files)?;
    let give_up = GiveUp::default();
    // After the folders, so that it is dropped before they are deleted.
    let _gives_up = give_up.when_dropped();

    let mut left_out = {
        let (files, game) = (files.clone(), game.map(Path::to_path_buf));
        // Its own export has the listed files too.
        let listed = if file.kind == FileKind::QuadrantPack {
            HashSet::new()
        } else {
            names.iter().map(|name| name.to_lowercase()).collect()
        };
        let (file, give_up) = (file.clone(), give_up.clone());
        tokio::task::spawn_blocking(move || {
            unpack(&file, &listed, &files, game.as_deref(), &give_up)
        })
        .await??
    };
    let brought = if file.kind == FileKind::QuadrantPack {
        keep_brought(&mut config.mods, &mut names, &files).await?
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
            &names,
            &files,
            &files,
            Some(&old),
            &after_others,
        )
        .await?,
    );
    let turned_off = {
        let (files, names) = (files.clone(), names.clone());
        tokio::task::spawn_blocking(move || {
            check_and_turn_off(&files, &names, &facts, !turn_on_optional)
        })
        .await??
    };
    let turned_off = names
        .iter()
        .zip(&config.mods)
        .filter(|(name, _)| turned_off.contains(*name))
        .map(|(_, entry)| entry.display_name().to_string())
        .collect();
    let (kept, missing): (Vec<_>, Vec<_>) = missing.into_iter().unzip();
    missing_files::write(&files, &kept)?;

    let lock = pack.lock()?;
    let entries = std::fs::read_dir(&files)?.collect::<std::io::Result<Vec<_>>>()?;
    let mut swap = FileSwap::new(&folder, &staging)?;
    for entry in entries {
        swap.place(&entry.path(), &entry.file_name())?;
    }
    pack.write_manifest(&lock, config)?;
    swap.finished = true;
    new_folder.installed = true;
    announced.finished = true;
    drop(swap);
    drop(staging);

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
    /// By the lowercase name of the file.
    fn of(it: &PackMod) -> Option<(String, Self)> {
        let name = crate::download::download_file_name(&it.entry.download_url)?;
        let facts = Self {
            // The entry's SHA-512 is checked during the download.
            sha1: it.sha1.clone().filter(|_| it.entry.sha512.is_none()),
            is_optional: it.is_optional,
        };
        Some((name.to_lowercase(), facts))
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

#[derive(Debug, PartialEq)]
enum Place {
    /// A path in the modpack's folder, which is the game's `mods`.
    Pack(String),
    /// A path in the game's own folder.
    Game(String),
    Nowhere,
}

impl Place {
    /// For a path in the game's folder.
    fn of(path: &str) -> Self {
        let (folder, rest) = path.split_once('/').unwrap_or((path, ""));
        if !folder.eq_ignore_ascii_case("mods") {
            return Self::Game(path.to_string());
        }
        let name = rest.split('/').next().unwrap_or_default();
        if name.is_empty() || is_own_file(name) {
            return Self::Nowhere;
        }
        Self::Pack(rest.to_string())
    }
}

/// Takes what the archive of `file` brings to `pack` and `game`, but no file
/// that is `listed`, since those are what the providers have. Returns how many
/// files there are for a game when there is none.
fn unpack(
    file: &PackFile,
    listed: &HashSet<String>,
    pack: &Path,
    game: Option<&Path>,
    give_up: &GiveUp,
) -> Result<usize> {
    let mut archive = Archive::open(&file.path)?;
    if file.kind == FileKind::QuadrantPack {
        let place = |path: &str| {
            let is_kept = !path.contains('/') && !is_own_file(path);
            is_kept.then(|| path.to_string())
        };
        archive.unpack(pack, place, give_up)?;
        return Ok(0);
    }
    let mut left_out = 0;
    for folder in &file.overrides {
        let place = |path: &str| path.strip_prefix(folder.as_str()).map(Place::of);
        archive.unpack(
            pack,
            |path| match place(path)? {
                Place::Pack(path) => {
                    let name = path.to_lowercase();
                    let is_listed = listed.contains(on_off::read_name(&name).0);
                    (!is_listed).then_some(path)
                }
                Place::Game(_) | Place::Nowhere => None,
            },
            give_up,
        )?;
        let for_game = |path: &str| match place(path)? {
            Place::Game(path) => Some(path),
            Place::Pack(_) | Place::Nowhere => None,
        };
        match game {
            Some(game) => {
                archive.unpack(game, for_game, give_up)?;
            }
            None => {
                let entries = archive.entries().iter();
                left_out += entries
                    .filter(|entry| for_game(&entry.path).is_some())
                    .count();
            }
        }
    }
    Ok(left_out)
}

/// Of the listed mods whose files came along in `staging`, returns those that
/// are what the manifest says, so that they needn't be downloaded. One that
/// isn't keeps its file and loses its entry: whoever made the archive would
/// otherwise decide what passes for a mod from Modrinth.
async fn keep_brought(
    mods: &mut Vec<InstalledMod>,
    names: &mut Vec<String>,
    staging: &Path,
) -> Result<Vec<InstalledMod>> {
    let there: Vec<_> = names
        .iter()
        .filter(|name| staging.join(name).is_file())
        .cloned()
        .collect();
    let folder = staging.to_path_buf();
    let jars = tokio::task::spawn_blocking(move || {
        let read = |name: String| UnknownJar::read(&folder.join(&name), name);
        there
            .into_iter()
            .map(read)
            .collect::<std::io::Result<Vec<_>>>()
    })
    .await??;
    let sha1s: Vec<_> = jars.iter().map(|jar| jar.sha1.as_str()).collect();
    let on_modrinth = on_modrinth(&sha1s).await?;
    let on_curseforge = if Provider::CurseForge.is_available() {
        on_curseforge(&jars).await?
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
    let entries = std::mem::take(mods).into_iter().zip(std::mem::take(names));
    for (mut entry, name) in entries {
        if let Some(jar) = jars.get(name.as_str()) {
            if !is_genuine(&entry, jar) {
                log::warn!("{name} isn't the file of {} that it is listed as", entry.id);
                continue;
            }
            entry.sha512 = Some(jar.sha512.clone());
            brought.push(entry.clone());
        }
        mods.push(entry);
        names.push(name);
    }
    Ok(brought)
}

/// Downloads `files` to where they go in `pack` and `game`. Returns how many
/// were left out because there is no game.
async fn download_others(
    files: &[OtherFile],
    pack: &Path,
    game: Option<&Path>,
    give_up: &GiveUp,
    done: impl Fn(u64),
) -> Result<usize> {
    let mut downloads = Vec::new();
    let mut left_out = 0;
    for file in files {
        let (folder, path) = match Place::of(&file.path) {
            Place::Pack(path) => (pack, path),
            Place::Game(path) => match game {
                Some(game) => (game, path),
                None => {
                    left_out += 1;
                    continue;
                }
            },
            Place::Nowhere => continue,
        };
        let Some(path) = relative(&path)? else {
            log::warn!("Leaving out {path:?}, which not every system can have");
            continue;
        };
        downloads.push(download_to(file, folder.join(path), give_up.clone()));
    }
    let skipped = (files.len() - downloads.len()) as u64;
    let mut downloads = futures::stream::iter(downloads).buffer_unordered(DOWNLOAD_CONCURRENCY);
    let mut finished = skipped;
    while let Some(result) = downloads.next().await {
        result?;
        finished += 1;
        done(finished);
    }
    Ok(left_out)
}

async fn download_to(file: &OtherFile, to: PathBuf, give_up: GiveUp) -> Result<()> {
    let downloaded = get_file(file.file.clone(), |_| {}).await?;
    tokio::task::spawn_blocking(move || {
        let _writing = give_up.writing()?;
        if let Some(folder) = to.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::copy(downloaded, to)?;
        Ok(())
    })
    .await?
}

/// Checks the files that only have a SHA-1, and turns those off that the
/// player is to turn on. Returns the names of these.
fn check_and_turn_off(
    folder: &Path,
    names: &[String],
    facts: &HashMap<String, Facts>,
    turn_off: bool,
) -> Result<HashSet<String>> {
    let mut turned_off = HashSet::new();
    for name in names {
        let Some(facts) = facts.get(&name.to_lowercase()) else {
            continue;
        };
        let path = folder.join(name);
        if let Some(sha1) = &facts.sha1
            && !hash_file(&path)?.sha1.eq_ignore_ascii_case(sha1)
        {
            return Err(ErrorCode::Checksum.into());
        }
        if facts.is_optional && turn_off {
            std::fs::rename(&path, folder.join(on_off::off_name(name)))?;
            turned_off.insert(name.clone());
        }
    }
    Ok(turned_off)
}

#[cfg(test)]
mod tests;
