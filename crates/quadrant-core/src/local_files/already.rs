//! What a modpack or a game has already of a file that is to be added.

use std::path::Path;

use super::{Already, FoundFile};
use crate::{
    download::safe_download_file_name,
    fs::hash_file,
    game_dir::GameDir,
    identify::jar_info::JarInfo,
    models::{ContentKind, FileInPack, InstalledMod, ModType},
    on_off::{file_of, find_file},
    pack_dir::files::{FileThere, pack_files},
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
pub(super) fn in_pack(
    file: &FoundFile,
    mod_type: ModType,
    pack: &Path,
    mods: &[InstalledMod],
) -> Option<Already> {
    let listed: Vec<_> = mods
        .iter()
        .filter_map(|entry| Some((file_of(entry)?, entry)))
        .collect();
    if same_in_pack(file, mod_type, pack).is_some() {
        return Some(Already::Same);
    }
    let is_other_version = |path: &Path, entry: Option<&InstalledMod>| {
        if let (Some(entry), Some(known)) = (entry, &file.known) {
            return entry.is_same_mod(known);
        }
        file.own_title.is_some() && JarInfo::read(path).name == file.own_title
    };
    let other_version = files(mod_type, pack).into_iter().find_map(|there| {
        let entry = listed.iter().find(|(file, _)| *file == there.file);
        let entry = entry.map(|(_, entry)| *entry);
        is_other_version(&there.path, entry).then(|| {
            let shown = entry.map_or(&*there.file.name, InstalledMod::display_name);
            Already::OtherVersion(shown.to_string())
        })
    });
    let name = file
        .known
        .as_ref()
        .and_then(|entry| safe_download_file_name(&entry.download_url, &entry.source).ok())
        .unwrap_or_else(|| file.own_name());
    let there = FileInPack::new(mod_type, &name)
        .and_then(|file| find_file(&file.folder_in(pack), &file.name));
    other_version.or_else(|| there.map(|_| Already::SameName))
}

/// The one in the folder `pack` with the same bytes as `file`, turned on or
/// off.
pub(super) fn same_in_pack(file: &FoundFile, mod_type: ModType, pack: &Path) -> Option<FileThere> {
    let mut files = files(mod_type, pack).into_iter();
    files.find(|there| is_same(file, &there.path))
}

fn files(mod_type: ModType, pack: &Path) -> Vec<FileThere> {
    let mut files = pack_files(pack).unwrap_or_default();
    files.retain(|there| there.file.mod_type() == mod_type && there.path.is_file());
    files
}

fn is_same(file: &FoundFile, there: &Path) -> bool {
    let size = std::fs::metadata(there).map_or(0, |there| there.len());
    file.sha512.is_some()
        && size == file.size
        && hash_file(there).is_ok_and(|there| Some(there.sha512) == file.sha512)
}
