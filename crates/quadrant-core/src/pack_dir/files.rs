//! The jars, resource packs and shaders in a modpack's folder, on and off, and
//! moving those that an older version put at the top. An unzipped resource pack
//! or shader isn't one of a modpack's files.

use std::{
    collections::HashSet,
    io::{ErrorKind, Result},
    path::{Path, PathBuf},
};

use crate::{
    jar::has_jar_extension,
    models::{ContentKind, FileInPack, InstalledMod, ModType},
    on_off::{entry_file, file_of, read_name},
};

/// Moves the resource packs and shaders of `mods`, which are all that the
/// pack in `folder` has, into their folders. One that can't be moved is still
/// found where it is, so that only gets logged. The caller holds the lock.
pub(crate) fn move_into_folders(folder: &Path, mods: &[InstalledMod]) {
    let at_the_top: HashSet<_> = mods
        .iter()
        .filter_map(file_of)
        .filter(|file| file.kind.is_none())
        .map(|file| file.name)
        .collect();
    for entry in mods {
        let is_a_mods_too = file_of(entry).is_some_and(|file| at_the_top.contains(&file.name));
        if is_a_mods_too {
            continue;
        }
        if let Err(error) = move_into_folder(folder, entry) {
            log::warn!(
                "Couldn't move {} into its folder in {}: {error}",
                entry.id,
                folder.display()
            );
        }
    }
}

fn move_into_folder(folder: &Path, entry: &InstalledMod) -> Result<()> {
    let Some(file) = file_of(entry).filter(|file| file.kind.is_some()) else {
        return Ok(());
    };
    // It is only found at the top while there is none in its folder.
    let Some(there) = entry_file(folder, entry) else {
        return Ok(());
    };
    let own = file.folder_in(folder);
    if there.path.parent() == Some(&own) {
        return Ok(());
    }
    std::fs::create_dir_all(&own)?;
    let name = there.path.file_name().unwrap_or_default();
    std::fs::rename(&there.path, own.join(name))
}

/// A file that is in a pack's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileThere {
    /// What it is called while it is on. One that is off beside another of its
    /// name goes by the name it has on disk, since the other one is loaded.
    pub file: FileInPack,
    pub path: PathBuf,
    pub is_on: bool,
}

/// The jars, resource packs and shaders in a pack's folder.
pub(crate) fn pack_files(pack_folder: &Path) -> Result<Vec<FileThere>> {
    let mut files = files_of(pack_folder, ModType::Mod)?;
    files.extend(files_in_folders(pack_folder)?);
    Ok(files)
}

/// The resource packs and shaders in their folders of `folder`, which can be a
/// game's too.
pub(crate) fn files_in_folders(folder: &Path) -> Result<Vec<FileThere>> {
    let mut files = Vec::new();
    for kind in ContentKind::ALL {
        match files_of(folder, kind.mod_type()) {
            Ok(more) => files.extend(more),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(files)
}

/// The resource packs and shaders that the pack in `folder` has. Those of `mods`
/// can still be at the top.
pub(crate) fn content_files(folder: &Path, mods: &[InstalledMod]) -> Result<Vec<FileThere>> {
    let mut files = files_in_folders(folder)?;
    let at_the_top = mods.iter().filter_map(|entry| {
        let file = file_of(entry).filter(|file| file.kind.is_some())?;
        let there = entry_file(folder, entry)?;
        (there.path.parent() == Some(folder)).then_some(FileThere {
            file,
            path: there.path,
            is_on: there.is_on,
        })
    });
    files.extend(at_the_top);
    Ok(files)
}

fn files_of(pack_folder: &Path, mod_type: ModType) -> Result<Vec<FileThere>> {
    let folder = match ContentKind::of(mod_type) {
        Some(kind) => pack_folder.join(kind.folder()),
        None => pack_folder.to_path_buf(),
    };
    let names: HashSet<String> = std::fs::read_dir(&folder)?
        .flatten()
        .filter(|entry| !entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| is_of_a_pack(mod_type, name))
        .collect();
    let files = names.iter().filter_map(|on_disk| {
        let (name, is_on) = read_name(on_disk);
        let is_second = !is_on && names.contains(name);
        Some(FileThere {
            file: FileInPack::new(mod_type, if is_second { on_disk } else { name })?,
            path: folder.join(on_disk),
            is_on,
        })
    });
    Ok(files.collect())
}

/// Whether a file of this name, on or off, is one where files of `mod_type`
/// are in a pack: a jar at the top, a zip archive in the other folders.
pub(crate) fn is_of_a_pack(mod_type: ModType, name: &str) -> bool {
    let (name, _) = read_name(name);
    match ContentKind::of(mod_type) {
        Some(_) => !name.starts_with('.') && name.to_lowercase().ends_with(".zip"),
        None => has_jar_extension(name),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        models::ModType,
        pack_dir::PackDir,
        test_support::{content, online_mod, seed_pack, setup_mc_folder},
    };

    #[test]
    fn a_change_moves_what_an_older_version_put_at_the_top() {
        let (_dir, mc_folder) = setup_mc_folder();
        let mods = vec![
            online_mod("a", "https://example.invalid/a.jar".into()),
            content(ModType::ResourcePack, "Look.zip"),
            content(ModType::ShaderPack, "Glow.zip"),
            content(ModType::ShaderPack, "Both.zip"),
            content(ModType::ShaderPack, "Gone.zip"),
            // Nothing makes a pack like this, and then the mod keeps its file.
            content(ModType::ResourcePack, "a.jar"),
        ];
        seed_pack(
            &mc_folder,
            mods.clone(),
            &[
                ("a.jar", "a"),
                ("Look.zip", "look"),
                ("Glow.zip.disabled", "glow"),
                ("Both.zip", "old"),
                ("shaderpacks/Both.zip", "new"),
                ("notes.zip", "mine"),
            ],
        );
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        for _ in 0..2 {
            pack.edit(|_| Ok(())).unwrap();
            let read = |file: &str| std::fs::read_to_string(pack.path().join(file)).ok();
            for (file, text) in [
                ("a.jar", Some("a")),
                ("Look.zip", None),
                ("resourcepacks/Look.zip", Some("look")),
                ("Glow.zip.disabled", None),
                ("shaderpacks/Glow.zip.disabled", Some("glow")),
                // Whose it is nobody can tell, so it stays.
                ("Both.zip", Some("old")),
                ("shaderpacks/Both.zip", Some("new")),
                ("notes.zip", Some("mine")),
            ] {
                assert_eq!(read(file).as_deref(), text, "{file}");
            }
            assert_eq!(pack.manifest().unwrap().unwrap().mods, mods);
        }
    }
}
