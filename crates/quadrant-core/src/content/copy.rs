//! Copying packs from one folder to another.

use std::path::{Path, PathBuf};

use super::{deleted_kind, is_listed_pack, switch};
use crate::{
    Result,
    error::ErrorCode,
    fs::{
        folders::{partial_beside, remove_abandoned, remove_any},
        is_single_path_component, write_atomically,
    },
    game_dir::GameDir,
    models::ContentKind,
    on_off::{find_file, read_name, switch_file},
    recently_deleted::DeletedFrom,
};

/// Copies the named packs from one folder to another, returning how many were
/// copied.
///
/// Every name is resolved before anything is written, so a bad name anywhere in
/// the batch leaves the destination untouched. Copying is idempotent: an entry
/// that already exists in `to_dir` is replaced rather than refused, and stays on
/// or off there. A new one is what it was. A folder that is replaced can have
/// files of the user's own, so it goes to what was recently deleted from `to`.
pub fn copy_content_files(
    from_dir: &Path,
    to_dir: &Path,
    kind: ContentKind,
    file_names: &[String],
    to: &DeletedFrom,
) -> Result<usize> {
    if is_same_dir(from_dir, to_dir) {
        return Err(anyhow::Error::from(ErrorCode::InvalidRequest));
    }
    let packs = file_names
        .iter()
        .map(|file_name| resolve_pack(from_dir, file_name))
        .collect::<Result<Vec<_>>>()?;

    std::fs::create_dir_all(to_dir)?;
    remove_abandoned(to_dir);
    for (file_name, (source, is_directory)) in file_names.iter().zip(&packs) {
        let there = find_file(to_dir, read_name(file_name).0);
        let new = || to_dir.join(source.file_name().unwrap_or_default());
        let target = there.map_or_else(new, |there| there.path);
        if *is_directory {
            copy_folder_over(source, &target, kind, to)?;
        } else {
            copy_file_atomically(source, &target)?;
        }
    }
    Ok(packs.len())
}

/// [`copy_content_files`] from the folder `from` to a game. What it has of them
/// then is the player's, even what its modpack had put there.
pub fn copy_content_to_game(
    from: &Path,
    to: &GameDir,
    kind: ContentKind,
    file_names: &[String],
    deleted: &DeletedFrom,
    mc_folder: &Path,
) -> Result<usize> {
    let folder = to.content_folder(kind);
    let copied = copy_content_files(from, &folder, kind, file_names, deleted)?;
    let there = file_names
        .iter()
        .filter_map(|name| Some(find_file(&folder, read_name(name).0)?.path));
    to.leave_to_player(mc_folder, &there.collect::<Vec<_>>())?;
    Ok(copied)
}

/// Locates one pack to copy, refusing a name that is not a single path
/// component or does not name something [`list_content_files`] would list.
fn resolve_pack(from_dir: &Path, file_name: &str) -> Result<(PathBuf, bool)> {
    if !is_single_path_component(file_name) {
        return Err(anyhow::Error::from(ErrorCode::InvalidRequest));
    }
    let source = find_file(from_dir, file_name)
        .ok_or(ErrorCode::ContentMissing)?
        .path;
    let metadata = source.metadata().map_err(|_| ErrorCode::ContentMissing)?;
    if !is_listed_pack(file_name, &metadata) {
        return Err(anyhow::Error::from(ErrorCode::ContentMissing));
    }
    Ok((source, metadata.is_dir()))
}

/// Whether both paths name the same folder, so that copying a pack onto itself
/// is caught however each side spells the path.
fn is_same_dir(from_dir: &Path, to_dir: &Path) -> bool {
    match (from_dir.canonicalize(), to_dir.canonicalize()) {
        (Ok(from_dir), Ok(to_dir)) => from_dir == to_dir,
        _ => from_dir == to_dir,
    }
}

fn copy_file_atomically(source: &Path, target: &Path) -> Result<()> {
    let mut reader = std::fs::File::open(source)?;
    write_atomically(target, |file| std::io::copy(&mut reader, file).map(|_| ()))?;
    Ok(())
}

/// Puts a copy of an unzipped pack at `target`. One that is there is deleted from
/// `to` once the copy is whole, and says whether the copy is on, which a folder
/// does by the name of what makes it a pack.
fn copy_folder_over(
    source: &Path,
    target: &Path,
    kind: ContentKind,
    to: &DeletedFrom,
) -> Result<()> {
    let copy = partial_beside(target)?;
    let copied = copy_dir_into(source, &copy).and_then(|()| {
        for marker in ContentKind::ALL.map(switch::marker) {
            let states = switch::folder_state(target, marker);
            if let Some((is_on, _)) = states.zip(switch::folder_state(&copy, marker)) {
                switch_file(&copy, marker, is_on)?;
            }
        }
        let old = match target.symlink_metadata() {
            Ok(_) => Some(to.put_file(deleted_kind(kind), target)?),
            Err(_) => None,
        };
        let placed = std::fs::rename(&copy, target);
        if let (Err(_), Some(old)) = (&placed, old) {
            to.put_back(&old)?;
        }
        Ok(placed?)
    });
    if copied.is_err() {
        let _ = remove_any(&copy);
    }
    copied
}

/// Copies what is in the folder `source` into `target`, over what is there.
pub(crate) fn copy_dir_into(source: &Path, target: &Path) -> Result<()> {
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        // A link inside a pack can point anywhere on disk, and following it
        // would copy whatever it reaches into the other game directory.
        if file_type.is_symlink() {
            log::warn!(
                "Skipping symlinked entry \"{}\" while copying a pack",
                entry.path().display()
            );
            continue;
        }
        let entry_target = target.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_into(&entry.path(), &entry_target)?;
        } else {
            std::fs::copy(entry.path(), &entry_target)?;
        }
    }
    Ok(())
}
