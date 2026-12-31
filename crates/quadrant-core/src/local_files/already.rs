//! What a modpack or a game has already of a file that is to be added.

use std::path::{Path, PathBuf};

use super::{Already, FoundFile};
use crate::{
    download::{download_file_name, safe_download_file_name},
    fs::hash_file,
    game_dir::{ContentKind, GameDir},
    identify::jar_info::JarInfo,
    jar::has_jar_extension,
    models::InstalledMod,
    on_off::{find_file, read_name},
};

/// In every one of `games`, since only then it needn't be added.
pub(super) fn in_games(file: &FoundFile, kind: ContentKind, games: &[GameDir]) -> Option<Already> {
    let name = file.own_name();
    let found: Vec<_> = games
        .iter()
        .map(|game| {
            let there = find_file(&game.content_folder(kind), &name)?;
            Some(is_same(file, &there.path))
        })
        .collect();
    if found.is_empty() || found.iter().all(Option::is_none) {
        return None;
    }
    if found.iter().all(|found| *found == Some(true)) {
        return Some(Already::Same);
    }
    found.contains(&Some(false)).then_some(Already::SameName)
}

/// In the folder `pack` of a modpack that lists `mods`.
pub(super) fn in_pack(file: &FoundFile, pack: &Path, mods: &[InstalledMod]) -> Option<Already> {
    let listed: Vec<_> = mods
        .iter()
        .filter_map(|entry| Some((download_file_name(&entry.download_url)?, entry)))
        .collect();
    if same_jar(file, pack).is_some() {
        return Some(Already::Same);
    }
    let is_other_version = |path: &Path, entry: Option<&InstalledMod>| {
        if let (Some(entry), Some(known)) = (entry, &file.known) {
            return entry.is_same_mod(known);
        }
        file.own_title.is_some() && JarInfo::read(path).name == file.own_title
    };
    let other_version = jars(pack).into_iter().find_map(|path| {
        let name = path.file_name()?.to_string_lossy();
        let jar = read_name(&name).0;
        let entry = listed.iter().find(|(name, _)| name == jar);
        let entry = entry.map(|(_, entry)| *entry);
        is_other_version(&path, entry).then(|| {
            let shown = entry.map_or(jar, InstalledMod::display_name);
            Already::OtherVersion(shown.to_string())
        })
    });
    let name = file
        .known
        .as_ref()
        .and_then(|entry| safe_download_file_name(&entry.download_url, &entry.source).ok())
        .unwrap_or_else(|| file.own_name());
    other_version.or_else(|| find_file(pack, &name).map(|_| Already::SameName))
}

/// The jar in the folder `pack` with the same bytes as `file`, turned on or
/// off.
pub(super) fn same_jar(file: &FoundFile, pack: &Path) -> Option<PathBuf> {
    jars(pack).into_iter().find(|path| is_same(file, path))
}

fn jars(pack: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(pack).into_iter().flatten().flatten();
    let is_jar = |path: &PathBuf| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        has_jar_extension(read_name(&name).0) && path.is_file()
    };
    entries.map(|entry| entry.path()).filter(is_jar).collect()
}

fn is_same(file: &FoundFile, there: &Path) -> bool {
    let size = std::fs::metadata(there).map_or(0, |there| there.len());
    file.sha512.is_some()
        && size == file.size
        && hash_file(there).is_ok_and(|there| Some(there.sha512) == file.sha512)
}
