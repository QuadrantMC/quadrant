//! A copy of a modpack that goes its own way from then on.

use std::path::{Path, PathBuf};

use crate::{
    Result,
    error::ErrorCode,
    fs::{folders::copy_folder, write_file_atomically},
    models::{ContentKind, InstalledModpack},
    pack_dir::{
        COPYING, LEGACY_MANIFEST, MANIFEST, PackDir, PacksLock, SYNC_INFO, history,
        validate_new_modpack_name,
    },
};

/// Makes the modpack `name` with the mods of `of`, those that are off and what
/// was said about single ones. It is in no game, not in Quadrant Sync and has no
/// history. This can take a while, and nothing is there under its name until all of it is.
pub fn duplicate_modpack(mc_folder: &Path, of: &str, name: &str) -> Result<()> {
    validate_new_modpack_name(name)?;
    let pack = PackDir::open(mc_folder, of)?;
    let copy = PackDir::at(mc_folder, name);
    log::info!("Duplicating modpack \"{of}\" as \"{name}\"");
    let lock = pack.lock()?;
    let manifest = pack.manifest()?.ok_or(ErrorCode::ModpackMissing)?;
    make_copy(&lock, &pack, &copy, &|_| false, |_| Ok(manifest))
}

/// Copies the files of `pack`, except for those at the paths in it that `skip`
/// names, and gives them the name of `copy` once `finish` has changed them as it
/// likes and said what their manifest is. Nothing is left of it on a failure.
pub(crate) fn make_copy(
    _lock: &PacksLock,
    pack: &PackDir,
    copy: &PackDir,
    skip: &dyn Fn(&Path) -> bool,
    finish: impl FnOnce(&PackDir) -> Result<InstalledModpack>,
) -> Result<()> {
    if copy.is_taken()? {
        return Err(ErrorCode::ModpackExists.into());
    }
    // There is only ever one, as the lock is held until it has its name.
    let partial = PackDir::at(pack.mc_folder(), COPYING);
    remove(&partial.path())?;
    let copied = copy_files(&pack.path(), &partial.path(), skip).and_then(|()| {
        let manifest = finish(&partial)?;
        let text = copy.manifest_text(manifest)?;
        write_file_atomically(partial.path().join(MANIFEST), text)?;
        Ok(std::fs::rename(partial.path(), copy.path())?)
    });
    if copied.is_err() {
        let _ = remove(&partial.path());
    }
    copied
}

/// A folder for resource packs or shaders can be a link to one elsewhere. The
/// copy gets a real one, since what is changed in it would change there.
fn copy_files(from: &Path, to: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<()> {
    let mut linked = Vec::new();
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let is_content = ContentKind::ALL
            .iter()
            .any(|kind| name.eq_ignore_ascii_case(kind.folder()));
        if is_content && entry.file_type()?.is_symlink() && entry.path().is_dir() {
            linked.push(PathBuf::from(name));
        }
    }
    copy_folder(from, to, &|path| {
        let own = [MANIFEST, LEGACY_MANIFEST, SYNC_INFO, history::FOLDER];
        own.iter().any(|name| path == Path::new(name))
            || linked.iter().any(|folder| path == folder)
            || skip(path)
    })?;
    for folder in &linked {
        copy_folder(&from.join(folder), &to.join(folder), &|path| {
            skip(&folder.join(path))
        })?;
    }
    Ok(())
}

fn remove(folder: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        error::user_facing,
        models::ModLoader,
        modpacks::{
            apply_modpack,
            edit::{create_modpack, set_modpack_sync_date},
            get_modpacks,
        },
    };

    #[tokio::test]
    async fn a_copy_has_the_mods_and_no_ties() {
        let mc = tempfile::tempdir().unwrap();
        let mc = mc.path();
        create_modpack(mc, "Alpha", "1.21.1", ModLoader::Fabric).unwrap();
        let folder = mc.join("modpacks/Alpha");
        for (name, text) in [
            ("a.jar", "a"),
            ("b.jar.disabled", "b"),
            (".quadrantPack.json", "{}"),
            ("resourcepacks/Look.zip", "look"),
        ] {
            let path = folder.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        set_modpack_sync_date(mc, 5, "Alpha", Some("cloud")).unwrap();
        apply_modpack(mc, "Alpha").unwrap();
        // One that was cut short.
        std::fs::create_dir(mc.join("modpacks/.quadrant-import-copy")).unwrap();
        std::fs::write(mc.join("modpacks/.quadrant-import-copy/old.jar"), "").unwrap();

        duplicate_modpack(mc, "Alpha", "Alpha 2").unwrap();
        let packs = get_modpacks(mc, false).await.unwrap();
        assert_eq!(packs.len(), 2);
        let copy = packs.iter().find(|pack| pack.name == "Alpha 2").unwrap();
        assert_eq!(copy.version, "1.21.1");
        assert_eq!(copy.mod_loader, ModLoader::Fabric);
        assert!(!copy.is_applied && copy.modpack_id.is_none() && copy.last_synced == 0);
        let copied = mc.join("modpacks/Alpha 2");
        let mut files: Vec<_> = std::fs::read_dir(&copied)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        assert_eq!(
            files,
            [
                ".quadrantPack.json",
                "a.jar",
                "b.jar.disabled",
                MANIFEST,
                "resourcepacks"
            ]
        );
        assert!(copied.join("resourcepacks/Look.zip").is_file());

        std::fs::write(copied.join("a.jar"), "changed").unwrap();
        assert_eq!(std::fs::read_to_string(folder.join("a.jar")).unwrap(), "a");
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_folder_for_packs_is_not_shared_with_the_copy() {
        let mc = tempfile::tempdir().unwrap();
        let mc = mc.path();
        create_modpack(mc, "Alpha", "1.21.1", ModLoader::Fabric).unwrap();
        let shared = mc.join("shared");
        std::fs::create_dir(&shared).unwrap();
        std::fs::write(shared.join("Look.zip"), "look").unwrap();
        let link = mc.join("modpacks/Alpha/resourcepacks");
        std::os::unix::fs::symlink(&shared, &link).unwrap();

        duplicate_modpack(mc, "Alpha", "Beta").unwrap();
        let copied = mc.join("modpacks/Beta/resourcepacks");
        assert!(!copied.is_symlink());
        std::fs::write(copied.join("Look.zip"), "changed").unwrap();
        assert_eq!(
            std::fs::read_to_string(shared.join("Look.zip")).unwrap(),
            "look"
        );
        assert!(link.is_symlink());
    }

    #[test]
    fn nothing_is_replaced_or_left_when_it_cannot_be_made() {
        let mc = tempfile::tempdir().unwrap();
        let mc = mc.path();
        for name in ["Alpha", "Beta"] {
            create_modpack(mc, name, "1.21.1", ModLoader::Fabric).unwrap();
        }
        let code = |of: &str, name: &str| {
            user_facing(duplicate_modpack(mc, of, name).unwrap_err()).to_string()
        };
        assert_eq!(code("Alpha", "Beta"), "errorModpackExists");
        assert_eq!(code("Alpha", "../Gamma"), "errorInvalidModpackName");
        assert_eq!(code("Gone", "Gamma"), "errorModpackMissing");
        std::fs::write(mc.join("modpacks/Alpha").join(MANIFEST), "{").unwrap();
        duplicate_modpack(mc, "Alpha", "Gamma").unwrap_err();
        assert!(!mc.join("modpacks/Gamma").exists());
        assert!(!mc.join("modpacks/.quadrant-import-copy").exists());
    }
}
