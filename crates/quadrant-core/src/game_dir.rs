//! A folder Minecraft runs from, and the only code that links its `mods` to a
//! modpack or removes that link. [`placed`] says what becomes of the modpack's
//! resource packs and shaders.

use crate::{
    Result,
    error::ErrorCode,
    fs::folders::create_link,
    models::ContentKind,
    pack_dir::{MODS_BACKUP, PackDir, PacksLock},
};
use std::path::{Path, PathBuf};
#[cfg(feature = "launcher")]
use std::time::SystemTime;

#[cfg(feature = "launcher")]
mod choose_new;
pub(crate) mod chosen;
pub(crate) mod placed;

#[cfg(feature = "launcher")]
pub use choose_new::GameVersion;
pub use placed::AbsentContent;

/// The Minecraft folder or the game folder of an instance. A
/// modpack is applied to one by making its `mods` a link to the pack's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameDir {
    root: PathBuf,
    /// Where a real `mods` folder is set aside when a link takes its place.
    backups: PathBuf,
}

/// What a game loads its mods from where that is neither its own folder nor an
/// applied modpack.
#[cfg(feature = "launcher")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrayMods {
    pub target: PathBuf,
    pub is_there: bool,
}

impl GameDir {
    pub fn minecraft(mc_folder: &Path) -> Self {
        Self {
            root: mc_folder.to_path_buf(),
            backups: mc_folder.join("modpacks"),
        }
    }

    /// Finds an instance's game folder the way Prism's `gameRoot()` does.
    pub fn prism(instance_dir: &Path) -> Self {
        let legacy = instance_dir.join(".minecraft");
        let current = instance_dir.join("minecraft");
        let root = if legacy.is_dir() && !current.is_dir() {
            legacy
        } else {
            current
        };
        Self {
            backups: root.clone(),
            root,
        }
    }

    /// The game folder of one of Quadrant's own instances.
    #[cfg(feature = "launcher")]
    pub(crate) fn instance(instance_dir: &Path) -> Self {
        let root = instance_dir.join("minecraft");
        Self {
            backups: root.clone(),
            root,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder packs of this kind are installed into.
    pub fn content_folder(&self, kind: ContentKind) -> PathBuf {
        self.root.join(kind.folder())
    }

    /// The modpack of `mc_folder` that is applied here. A link to a pack that
    /// is gone counts as none.
    pub fn applied_pack(&self, mc_folder: &Path) -> Option<String> {
        let mods = self.mods();
        if !mods.is_symlink() {
            return None;
        }
        let target = mods.read_link().ok()?;
        let packs = mc_folder.join("modpacks");
        // A junction has the path without `.` and `..` in it.
        #[cfg(target_os = "windows")]
        let packs = std::path::absolute(&packs).unwrap_or(packs);
        if target.parent() != Some(&packs) || !target.is_dir() {
            return None;
        }
        Some(target.file_name()?.to_str()?.to_string())
    }

    /// Where `mods` leads when it is a link and no modpack of `mc_folder` is
    /// applied: to a pack that is gone, or to another Minecraft folder.
    #[cfg(feature = "launcher")]
    pub fn stray_mods(&self, mc_folder: &Path) -> Option<StrayMods> {
        if self.applied_pack(mc_folder).is_some() {
            return None;
        }
        let target = self.mods().read_link().ok()?;
        Some(StrayMods {
            is_there: self.mods().is_dir(),
            target,
        })
    }

    pub(crate) fn runs(&self, pack: &PackDir) -> bool {
        self.applied_pack(pack.mc_folder()).as_deref() == Some(pack.name())
    }

    /// Whether `mods` is a link, wherever it leads.
    pub(crate) fn is_linked(&self) -> bool {
        self.mods().is_symlink()
    }

    /// Whether a modpack is applied that is still there, whichever Minecraft
    /// folder it is of.
    fn has_a_pack(&self) -> bool {
        self.is_linked() && self.mods().is_dir()
    }

    /// Whether there are mods, or a pack that has none on purpose. A link to a
    /// pack that is gone is nothing, and so is the empty folder a loader makes.
    pub(crate) fn has_mods(&self) -> bool {
        let mods = std::fs::read_dir(self.mods());
        mods.is_ok_and(|mut mods| self.is_linked() || mods.next().is_some())
    }

    /// Whether somebody has put mods into the game's own folder since `when`.
    /// What came back when a modpack left is from before.
    #[cfg(feature = "launcher")]
    pub fn has_mods_since(&self, when: chrono::DateTime<chrono::Utc>) -> bool {
        let changed = self.mods().metadata().and_then(|mods| mods.modified());
        self.has_mods() && changed.map_or(true, |changed| changed > SystemTime::from(when))
    }

    /// [`Self::link_mods`], and puts the pack's resource packs and shaders into the
    /// other folders. Those that can't be put there don't keep the pack from being
    /// applied, and [`Self::absent_content`] names them.
    pub(crate) fn link(&self, lock: &PacksLock, pack: &PackDir) -> Result<()> {
        self.link_mods(lock, pack)?;
        if let Err(error) = self.place_content(lock, Some(pack)) {
            let folder = self.root.display();
            log::warn!("{folder} doesn't have all of its modpack: {error:#}");
        }
        Ok(())
    }

    /// Makes `mods` a link to the pack. A real folder there is set aside, and put
    /// back when linking fails.
    pub(crate) fn link_mods(&self, _lock: &PacksLock, pack: &PackDir) -> Result<()> {
        let target = pack.path();
        if !target.is_dir() {
            return Err(anyhow::Error::from(ErrorCode::ModpackMissing));
        }
        std::fs::create_dir_all(&self.root)?;
        let mods = self.mods();
        let mut set_aside = None;
        // A link to a deleted pack doesn't `exist()`, but is still in the way.
        if mods.is_symlink() {
            remove_link(&mods)?;
        } else if mods.exists() {
            let backup = self.backups.join(format!(
                "{MODS_BACKUP}{}",
                chrono::Utc::now().format("%Y%m%d-%H%M%S")
            ));
            std::fs::rename(&mods, &backup)?;
            set_aside = Some(backup);
        }
        put_back_on_error(create_link(&target, &mods), set_aside.as_deref(), &mods)
    }

    /// Removes the link to a pack, and what the pack has in the other folders. A
    /// real `mods` folder is the user's and stays.
    pub(crate) fn unlink(&self, lock: &PacksLock) -> Result<()> {
        if self.is_linked() {
            remove_link(&self.mods())?;
        }
        if let Err(error) = self.place_content(lock, None) {
            log::warn!(
                "Couldn't take a modpack's files out of {}: {error:#}",
                self.root.display()
            );
        }
        Ok(())
    }

    /// Gives a game folder without `mods` the newest one that was set aside,
    /// or an empty one. Returns whether it did.
    pub(crate) fn restore_mods(&self, _lock: &PacksLock) -> Result<bool> {
        let mods = self.mods();
        if mods.is_symlink() || mods.exists() || !self.root.is_dir() {
            return Ok(false);
        }
        // Backup names end in a sortable timestamp, so the greatest is the newest.
        let newest_backup = match std::fs::read_dir(&self.backups) {
            Ok(entries) => entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_dir()
                        && path
                            .file_name()
                            .is_some_and(|name| name.to_string_lossy().starts_with(MODS_BACKUP))
                })
                .max(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        match newest_backup {
            Some(backup) => std::fs::rename(backup, &mods)?,
            None => std::fs::create_dir(&mods)?,
        }
        Ok(true)
    }

    fn mods(&self) -> PathBuf {
        self.root.join("mods")
    }
}

/// Removes a link and leaves what it points at. Windows keeps links to folders
/// apart from links to files, and counts a junction among the first.
pub(crate) fn remove_link(link: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::FileTypeExt;
        if link.symlink_metadata()?.file_type().is_symlink_dir() {
            return std::fs::remove_dir(link);
        }
    }
    std::fs::remove_file(link)
}

/// Puts a `mods` directory that was set aside back when creating the link
/// failed, and reports the original failure.
///
/// Not every drive can have links, and on Windows one to another computer needs
/// a privilege. Without this the jars are left under a backup name with no
/// `mods` folder at all.
fn put_back_on_error(
    linked: std::io::Result<()>,
    set_aside: Option<&Path>,
    mods: &Path,
) -> Result<()> {
    let Err(error) = linked else {
        return Ok(());
    };
    if let Some(set_aside) = set_aside
        && let Err(restore_error) = std::fs::rename(set_aside, mods)
    {
        log::error!(
            "Failed to restore \"{}\" after linking failed: {restore_error}",
            set_aside.display()
        );
    }
    Err(error.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ModType;
    use crate::models::modpack_path;
    use crate::pack_dir::lock_packs;
    use tempfile::{TempDir, tempdir};

    fn setup_mc_folder() -> (TempDir, PathBuf) {
        let dir = tempdir().unwrap();
        let mc_folder = dir.path().join(".minecraft");
        std::fs::create_dir_all(modpack_path(&mc_folder, "alpha")).unwrap();
        (dir, mc_folder)
    }

    #[test]
    fn an_instance_runs_from_dot_minecraft_only_when_minecraft_is_absent() {
        let dir = tempdir().unwrap();
        let instance = dir.path();
        assert_eq!(GameDir::prism(instance).root(), instance.join("minecraft"));

        std::fs::create_dir(instance.join(".minecraft")).unwrap();
        assert_eq!(GameDir::prism(instance).root(), instance.join(".minecraft"));

        std::fs::create_dir(instance.join("minecraft")).unwrap();
        assert_eq!(GameDir::prism(instance).root(), instance.join("minecraft"));
    }

    #[test]
    fn only_resource_packs_and_shaders_have_a_content_folder() {
        let game_dir = GameDir::minecraft(Path::new("minecraft"));
        for (mod_type, folder) in [
            (ModType::ResourcePack, "resourcepacks"),
            (ModType::ShaderPack, "shaderpacks"),
        ] {
            let kind = ContentKind::of(mod_type).unwrap();
            assert_eq!(game_dir.content_folder(kind), game_dir.root().join(folder));
        }
        for mod_type in [
            ModType::Mod,
            ModType::Modpack,
            ModType::DataPack,
            ModType::Unknown,
        ] {
            assert_eq!(ContentKind::of(mod_type), None, "{mod_type:?}");
        }
    }

    #[test]
    fn the_applied_pack_is_an_existing_pack_of_that_minecraft_folder() {
        let (dir, mc_folder) = setup_mc_folder();
        let game_dir = GameDir::minecraft(&mc_folder);
        let lock = lock_packs(&mc_folder).unwrap();
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        assert_eq!(game_dir.applied_pack(&mc_folder), None);

        game_dir.link(&lock, &pack).unwrap();
        assert_eq!(game_dir.applied_pack(&mc_folder).as_deref(), Some("alpha"));
        assert_eq!(game_dir.applied_pack(dir.path()), None);

        std::fs::remove_dir_all(pack.path()).unwrap();
        assert_eq!(game_dir.applied_pack(&mc_folder), None);
        // The dead link is still Quadrant's to remove, and only a pack that is
        // there takes its place.
        assert!(game_dir.link(&lock, &pack).is_err());
        assert!(game_dir.is_linked());
        game_dir.unlink(&lock).unwrap();
        assert!(!game_dir.is_linked());
    }

    #[test]
    fn unlinking_removes_neither_the_pack_nor_a_real_mods_folder() {
        let (_dir, mc_folder) = setup_mc_folder();
        let game_dir = GameDir::minecraft(&mc_folder);
        let lock = lock_packs(&mc_folder).unwrap();
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        std::fs::write(pack.path().join("pack.jar"), "jar").unwrap();

        game_dir.link(&lock, &pack).unwrap();
        game_dir.unlink(&lock).unwrap();
        assert!(pack.path().join("pack.jar").is_file());

        let own_jar = mc_folder.join("mods").join("own.jar");
        std::fs::create_dir(mc_folder.join("mods")).unwrap();
        std::fs::write(&own_jar, "jar").unwrap();
        game_dir.unlink(&lock).unwrap();
        assert!(own_jar.is_file());
    }

    #[test]
    fn a_failed_link_gives_the_mods_folder_back() {
        let (_dir, mc_folder) = setup_mc_folder();
        let mods_path = mc_folder.join("mods");
        let backup = mc_folder
            .join("modpacks")
            .join("mods-backup-20260101-000000");
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::write(backup.join("loose.jar"), "jar").unwrap();
        let failure = || {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "a privilege is not held",
            ))
        };

        assert!(put_back_on_error(failure(), Some(&backup), &mods_path).is_err());

        assert!(!backup.exists());
        assert!(mods_path.join("loose.jar").exists());
        // Nothing was set aside, so there is nothing to put back.
        assert!(put_back_on_error(failure(), None, &mods_path).is_err());
        assert!(mods_path.join("loose.jar").exists());
        assert!(put_back_on_error(Ok(()), Some(&backup), &mods_path).is_ok());
        assert!(mods_path.join("loose.jar").exists());
    }
}
