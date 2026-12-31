//! What the files that a pack names are: mods for its manifest, files that go
//! somewhere else, and those that nobody may download for the player.

use std::collections::HashMap;

use super::{
    CurseForgeFile, ModrinthFile, PackFile, PackFiles,
    missing::{Missing, MissingFile, folder_of},
};
use crate::{
    Result,
    download::safe_download_file_name,
    models::{FileInPack, InstalledMod, ModSource, ModType, UniversalModFile},
    modpacks::enrich::described,
    on_off,
    pack_dir::files::is_of_a_pack,
    providers::{NamedFile, Provider, Published, curseforge_files, on_modrinth},
};

#[derive(Debug, Default)]
pub(crate) struct Contents {
    pub mods: Vec<PackMod>,
    pub others: Vec<OtherFile>,
    pub missing: Vec<(Missing, MissingFile)>,
}

/// A mod, resource pack or shader for the pack's manifest.
#[derive(Debug, Clone)]
pub(crate) struct PackMod {
    pub entry: InstalledMod,
    /// What its file has to hash to, where the entry has no SHA-512.
    pub sha1: Option<String>,
    /// Whether the player is to turn it on.
    pub is_optional: bool,
}

/// A file that is nothing for the manifest, such as a data pack.
#[derive(Debug, Clone)]
pub(crate) struct OtherFile {
    /// Where it goes in the game's folder. What is in `mods` there goes into
    /// the modpack.
    pub path: String,
    pub source: ModSource,
    pub file: UniversalModFile,
}

/// Asks the providers what the files of `pack` are. `enabled` are those the
/// settings let it ask: a file that isn't to be had where it is from may be on
/// Modrinth too.
pub(crate) async fn resolve(pack: &PackFile, enabled: &[Provider]) -> Result<Contents> {
    let ask_modrinth = enabled.contains(&Provider::Modrinth);
    let mut contents = match &pack.files {
        PackFiles::Modrinth(files) => of_modrinth_pack(files, ask_modrinth).await?,
        PackFiles::CurseForge(files) => of_curseforge_pack(files, ask_modrinth).await?,
        PackFiles::Quadrant(mods) => Contents {
            mods: mods
                .iter()
                .map(|entry| PackMod {
                    entry: entry.clone(),
                    sha1: None,
                    is_optional: false,
                })
                .collect(),
            ..Contents::default()
        },
    };
    if ask_modrinth {
        name_modrinth_mods(&mut contents.mods).await;
    }
    Ok(contents)
}

async fn of_modrinth_pack(files: &[ModrinthFile], ask_modrinth: bool) -> Result<Contents> {
    // Modrinth's own files name their project. The others may be there too.
    let elsewhere = files.iter().filter(|file| {
        let download = file.download.as_ref();
        download.is_none_or(|download| download.project.is_none())
    });
    let sha1s = elsewhere.map(|file| file.sha1.as_str()).collect();
    let published = ask(sha1s, ask_modrinth).await;

    let mut contents = Contents::default();
    for file in files {
        let (source, project, url) = if let Some(found) = published.get(&file.sha1).cloned() {
            (ModSource::Modrinth, found.project, found.file.download_url)
        } else if let Some(download) = &file.download {
            let url = download.url.clone();
            match &download.project {
                Some(project) => (ModSource::Modrinth, project.clone(), url),
                // Nothing else tells one link from another, and it stays the
                // same when the pack is made again.
                None => (ModSource::Online, file.sha512.clone(), url),
            }
        } else {
            let missing = Missing::Elsewhere {
                path: file.path.clone(),
                sha1: file.sha1.clone(),
                size: file.size,
                is_optional: file.is_optional,
            };
            contents.missing.push((missing.clone(), missing.unnamed()));
            continue;
        };
        let Some((listed, is_on)) = listed_file(&file.path) else {
            contents.others.push(OtherFile {
                path: file.path.clone(),
                source,
                file: UniversalModFile {
                    id: None,
                    file_name: file_name(&file.path).to_string(),
                    download_url: url,
                    sha1: file.sha1.clone(),
                    sha512: Some(file.sha512.clone()),
                    size: file.size,
                },
            });
            continue;
        };
        let mut entry = InstalledMod::minimal(project, source, url);
        entry.sha512 = Some(file.sha512.clone());
        entry.mod_type = listed.mod_type().into();
        if entry.source == ModSource::Online {
            let name = &listed.name;
            entry.name = name
                .rsplit_once('.')
                .map_or(&**name, |(name, _)| name)
                .to_string();
        }
        contents.mods.push(PackMod {
            entry,
            sha1: Some(file.sha1.clone()),
            is_optional: file.is_optional || !is_on,
        });
    }
    Ok(contents)
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// What `path` in a game's folder is in the modpack: a jar right in `mods`, or a
/// resource pack or shader. Also whether it is turned on there.
fn listed_file(path: &str) -> Option<(FileInPack, bool)> {
    let (folder, name) = path.split_once('/')?;
    let (path, is_on) = on_off::read_name(path);
    let file = if folder.eq_ignore_ascii_case("mods") {
        FileInPack::new(ModType::Mod, on_off::read_name(name).0)?
    } else {
        FileInPack::read(path)?
    };
    is_of_a_pack(file.mod_type(), &file.name).then_some((file, is_on))
}

async fn of_curseforge_pack(files: &[CurseForgeFile], ask_modrinth: bool) -> Result<Contents> {
    let numbers: Vec<_> = files.iter().map(|file| file.numbers).collect();
    let named = curseforge_files(&numbers).await?;
    let barred = named
        .iter()
        .filter(|named| !can_be_had(named))
        .filter_map(|named| named.file.as_ref())
        .map(|file| file.sha1.as_str())
        .filter(|sha1| !sha1.is_empty())
        .collect();
    let published = ask(barred, ask_modrinth).await;

    let mut contents = Contents::default();
    for (wanted, named) in files.iter().zip(named) {
        let mod_type = named
            .project
            .as_ref()
            .map_or(ModType::Unknown, |project| project.mod_type);
        let found = match &named.file {
            _ if folder_of(mod_type).is_none() => None,
            Some(file) if can_be_had(&named) => {
                let project = wanted.numbers.project.to_string();
                Some((ModSource::CurseForge, project, file.clone()))
            }
            Some(file) => published
                .get(&file.sha1)
                .cloned()
                .map(|found| (ModSource::Modrinth, found.project, found.file)),
            None => None,
        };
        let Some((source, project, file)) = found else {
            let missing = Missing::CurseForge {
                numbers: wanted.numbers,
                is_optional: wanted.is_optional,
            };
            let shown = missing.named(&named);
            contents.missing.push((missing, shown));
            continue;
        };
        if let Some(folder) = folder_of(mod_type).filter(|_| !mod_type.is_in_modpacks()) {
            contents.others.push(OtherFile {
                path: format!("{folder}/{}", file.file_name),
                source,
                file,
            });
            continue;
        }
        let is_from_curseforge = source == ModSource::CurseForge;
        let mut entry = InstalledMod::minimal(project, source, file.download_url);
        entry.sha512 = file.sha512;
        entry.mod_type = mod_type.into();
        if let Some(project) = named.project.filter(|_| is_from_curseforge) {
            entry = described(entry, project);
        }
        contents.mods.push(PackMod {
            entry,
            sha1: Some(file.sha1).filter(|sha1| !sha1.is_empty()),
            is_optional: wanted.is_optional,
        });
    }
    Ok(contents)
}

/// Whether CurseForge gives the file to an app like this one.
fn can_be_had(named: &NamedFile) -> bool {
    named.file.as_ref().is_some_and(|file| {
        !file.is_barred()
            && safe_download_file_name(&file.download_url, &ModSource::CurseForge).is_ok()
            && crate::fs::is_portable_file_name(&file.file_name)
    })
}

/// Which of the files Modrinth has. It is only a second place to look, so
/// without an answer they are missing.
async fn ask(sha1s: Vec<&str>, ask_modrinth: bool) -> HashMap<String, Published> {
    if !ask_modrinth {
        return HashMap::new();
    }
    let mut found = on_modrinth(&sha1s).await.unwrap_or_else(|error| {
        log::warn!("Modrinth can't say which files it has: {error:#}");
        HashMap::new()
    });
    found.retain(|_, found| {
        safe_download_file_name(&found.file.download_url, &ModSource::Modrinth).is_ok()
    });
    found
}

/// Gives the mods from Modrinth their names with few requests. The install
/// looks up those that still have none.
async fn name_modrinth_mods(mods: &mut [PackMod]) {
    let ids: Vec<_> = mods
        .iter()
        .map(|it| &it.entry)
        .filter(|entry| entry.source == ModSource::Modrinth && entry.name.is_empty())
        .map(|entry| entry.id.clone())
        .collect();
    let projects = match Provider::Modrinth.projects(&ids).await {
        Ok(projects) => projects,
        Err(error) => {
            log::warn!("The names of the mods can't be looked up: {error:#}");
            return;
        }
    };
    let projects: HashMap<_, _> = projects
        .into_iter()
        .map(|project| (project.id.clone(), project))
        .collect();
    for it in mods {
        let is_nameless = it.entry.source == ModSource::Modrinth && it.entry.name.is_empty();
        if let Some(project) = projects.get(&it.entry.id).filter(|_| is_nameless) {
            it.entry = described(it.entry.clone(), project.clone());
        }
    }
}
