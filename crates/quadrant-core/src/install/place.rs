//! Putting a downloaded file where it belongs.

use std::path::{Path, PathBuf};

use crate::{
    Result,
    error::ErrorCode,
    fs::{Hasher, copy_hashing, write_atomically},
    game_dir::GameDir,
    models::{ContentKind, FileInPack, InstalledMod},
    on_off::{DiskFile, entry_file, file_of, find_file, off_name},
    pack_dir::{PackDir, history::Reason},
};

/// Puts a file into the folder of its type in a pack, instead of the files its
/// mod, resource pack or shader had there, and records it with the SHA-512 of the
/// bytes written. Another entry that names the same file goes too: its file is
/// gone, and a pack that lists one twice can't be installed. A mod that was off
/// stays off. Returns where the file is, as the file system resolves it.
pub(crate) fn put_in_pack(
    pack: &PackDir,
    file: &Path,
    file_name: &str,
    mut installed: InstalledMod,
) -> Result<PathBuf> {
    let lock = pack.lock()?;
    let mut manifest = pack.manifest_or_empty()?;
    let file_in_pack =
        FileInPack::new(installed.content_type(), file_name).ok_or(ErrorCode::InvalidRequest)?;
    let folder = file_in_pack.folder_in(&pack.path());
    std::fs::create_dir_all(&folder)?;
    let old: Vec<_> = manifest
        .mods
        .iter()
        .map(|entry| entry_file(&pack.path(), entry))
        .collect();
    // Compare resolved paths: on a case-insensitive filesystem `Sodium.jar`
    // and `sodium.jar` are one jar.
    let resolved = |file: &DiskFile| std::fs::canonicalize(&file.path).ok();
    let there = find_file(&folder, file_name).as_ref().and_then(resolved);
    let is_replaced = |entry: &InstalledMod, file: &Option<DiskFile>| {
        entry.is_same_mod(&installed)
            || file_of(entry).as_ref() == Some(&file_in_pack)
            || there.is_some() && file.as_ref().and_then(resolved) == there
    };
    let (replaced, kept): (Vec<_>, Vec<_>) = manifest
        .mods
        .iter()
        .cloned()
        .zip(old)
        .partition(|(entry, file)| is_replaced(entry, file));
    let replaced: Vec<_> = replaced.into_iter().filter_map(|(_, file)| file).collect();

    let was_off = !replaced.is_empty() && replaced.iter().all(|file| !file.is_on);
    let on_path = folder.join(file_name);
    let target = if was_off && !on_path.exists() {
        folder.join(off_name(file_name))
    } else {
        on_path
    };
    let reason = if replaced.is_empty() {
        Reason::Installed
    } else {
        Reason::Updated
    };
    let changing = pack.change(&lock, reason);
    installed.sha512 = Some(copy_into_place(file, &target)?);
    let target = std::fs::canonicalize(target)?;
    // Old jars go before the manifest is committed: if one is locked (the
    // game is running), its entry survives and a retry still finds the jar.
    for old_file in &replaced {
        if let Some(path) = resolved(old_file)
            && path != target
            && path.is_file()
        {
            std::fs::remove_file(path)?;
        }
    }
    let mods = kept
        .into_iter()
        .map(|(entry, _)| entry)
        .chain([installed])
        .collect();
    let old = std::mem::replace(&mut manifest.mods, mods);
    pack.carry_rules(&lock, &old, &manifest.mods)?;
    pack.write_manifest(&changing, manifest)?;
    Ok(target)
}

pub(super) fn put_in_game_dir(
    dir: &GameDir,
    kind: ContentKind,
    file: &Path,
    file_name: &str,
) -> Result<PathBuf> {
    let folder = dir.content_folder(kind);
    std::fs::create_dir_all(&folder)?;
    let target = folder.join(file_name);
    copy_into_place(file, &target)?;
    Ok(target)
}

/// Copies `file` over `target` in one step and returns its SHA-512.
pub(crate) fn copy_into_place(file: &Path, target: &Path) -> Result<String> {
    // Writing through a link would replace whatever file it points at.
    if target.is_symlink() {
        return Err(anyhow::Error::from(ErrorCode::FileAccess));
    }
    let mut source_file = std::fs::File::open(file)?;
    let mut sha512 = String::new();
    write_atomically(target, |target| {
        sha512 = copy_hashing::<Hasher>(&mut source_file, target)?.sha512;
        Ok(())
    })?;
    Ok(sha512)
}
