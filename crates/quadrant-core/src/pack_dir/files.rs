//! Moving what an older version put at the top of a modpack's folder.

use std::{collections::HashSet, io::Result, path::Path};

use crate::{
    models::InstalledMod,
    on_off::{entry_file, file_of},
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
