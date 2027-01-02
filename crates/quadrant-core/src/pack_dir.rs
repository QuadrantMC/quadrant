//! A modpack's folder, and the only code that reads or writes the four files
//! Quadrant keeps in it: the manifest, the link to its cloud copy, and the
//! [`rules`] for single mods and the [`notes`], which aren't in what it shares.
//! Beside them is its [`history`], which every change to the modpack passes
//! first.

use crate::{
    Result,
    error::ErrorCode,
    fs::{
        is_portable_file_name, is_refused_in_names, is_single_path_component, lock_file,
        write_file_atomically,
    },
    models::{
        InstalledModpack, ModLoader, NO_VERSION, SyncInfo, UnreadableManifest, modpack_path,
        quadrant_version,
    },
};
use files::move_into_folders;
use history::{Changing, Leaves, OneChange, Reason};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) mod files;
pub mod history;
pub(crate) mod importing;
pub(crate) mod notes;
pub(crate) mod rules;

/// For how many days something deleted can come back: a modpack or a world, a
/// point in a history, and the note about a mod.
pub const DAYS_KEPT: i64 = 30;

pub(crate) const MANIFEST: &str = "modConfigV2.json";
/// The manifest of packs last saved before `modConfigV2.json`.
pub(crate) const LEGACY_MANIFEST: &str = "modConfig.json";
pub(crate) const SYNC_INFO: &str = "quadrantSync.json";
/// What an imported pack still misses, see [`missing_files`](crate::missing_files).
pub(crate) const MISSING_FILES: &str = ".quadrantMissing.json";
/// What the folder of a pack that is being imported is called at first, which
/// is no pack yet.
pub(crate) const IMPORTING: &str = ".quadrant-import-";
/// And that of one that is copied, of which there is only ever one.
pub(crate) const COPYING: &str = ".quadrant-import-copy";
/// The folder a real `mods` directory is set aside under, in `modpacks`.
pub(crate) const MODS_BACKUP: &str = "mods-backup-";

/// Whether `name` is of a file that only Quadrant writes in a pack's folder, or
/// of a hidden one, so none that an archive may bring.
pub(crate) fn is_own_file(name: &str) -> bool {
    name.starts_with('.')
        || [MANIFEST, LEGACY_MANIFEST, SYNC_INFO]
            .iter()
            .any(|own| own.eq_ignore_ascii_case(name))
}

/// Held for every change to a pack, so that no change starts from a state
/// another one has since replaced: the process-wide mutex, then an advisory
/// lock on `<mcFolder>/modpacks/.modpacks.lock` that the other apps sharing
/// the game folder take too.
pub(crate) struct PacksLock {
    /// Dropped first, while the lock still holds.
    _leaves: Option<Leaves>,
    _file: std::fs::File,
    _guard: std::sync::MutexGuard<'static, ()>,
}

pub(crate) fn lock_packs(mc_folder: &Path) -> Result<PacksLock> {
    static PACKS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = PACKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let modpacks_folder = mc_folder.join("modpacks");
    std::fs::create_dir_all(&modpacks_folder)?;
    Ok(PacksLock {
        _leaves: None,
        _file: lock_file(&modpacks_folder.join(".modpacks.lock"))?,
        _guard: guard,
    })
}

pub(crate) fn validate_modpack_name(name: &str) -> Result<()> {
    if !is_single_path_component(name) {
        return Err(anyhow::Error::from(ErrorCode::InvalidModpackName));
    }
    Ok(())
}

/// The stricter check for a name that is about to become a folder, so a new
/// or incoming pack can never alias an existing one.
pub(crate) fn validate_new_modpack_name(name: &str) -> Result<()> {
    if !is_portable_file_name(name) || name.starts_with(MODS_BACKUP) {
        return Err(anyhow::Error::from(ErrorCode::InvalidModpackName));
    }
    Ok(())
}

/// The manifest `raw` of the pack `modpack`, by the name it has in there.
pub(crate) fn parse_manifest(raw: &[u8], modpack: &str) -> Result<InstalledModpack> {
    let manifest = serde_json::from_slice(raw).map_err(|error| UnreadableManifest {
        modpack: modpack.to_string(),
        reason: error.to_string(),
    })?;
    Ok(manifest)
}

/// `typed` without the characters a pack's name can't have.
pub fn strip_refused_characters(typed: &str) -> String {
    typed.replace(is_refused_in_names, "")
}

/// The pack name someone typed, or nothing when none of it can be used.
pub fn clean_name(typed: &str) -> Option<String> {
    let name = strip_refused_characters(typed).trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// The folder of one modpack. It holds no contents: every method reads what is
/// on disk now, so a change can't start from an old copy.
#[derive(Debug, Clone)]
pub struct PackDir {
    mc_folder: PathBuf,
    name: String,
    /// What everything done through this belongs to, see [`Self::as_one`].
    one: Option<Arc<OneChange>>,
}

impl PartialEq for PackDir {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.mc_folder == other.mc_folder
    }
}

impl Eq for PackDir {}

impl PackDir {
    /// The folder of the pack `name`, or `ModpackMissing`.
    pub fn open(mc_folder: &Path, name: &str) -> Result<Self> {
        validate_modpack_name(name)?;
        let pack = Self::at(mc_folder, name);
        if !pack.path().is_dir() {
            return Err(anyhow::Error::from(ErrorCode::ModpackMissing));
        }
        Ok(pack)
    }

    /// The folder a pack of this name has or would have. The caller has
    /// checked the name.
    pub(crate) fn at(mc_folder: &Path, name: &str) -> Self {
        Self {
            mc_folder: mc_folder.to_path_buf(),
            name: name.to_string(),
            one: None,
        }
    }

    /// Every pack folder in the Minecraft folder.
    pub fn all(mc_folder: &Path) -> std::io::Result<Vec<Self>> {
        let entries = match std::fs::read_dir(mc_folder.join("modpacks")) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut packs = Vec::new();
        for entry in entries {
            let entry = entry?;
            // Not every entry is a folder: the lock file is here, and macOS
            // leaves `.DS_Store` files behind.
            if !entry.path().is_dir() {
                continue;
            }
            match entry.file_name().into_string() {
                Ok(name) if name.starts_with(IMPORTING) || name.starts_with(MODS_BACKUP) => {}
                Ok(name) => packs.push(Self::at(mc_folder, &name)),
                Err(name) => log::warn!("Skipping the modpack folder {name:?}: not Unicode"),
            }
        }
        Ok(packs)
    }

    /// Whether the folder of a pack is called exactly this. Where case doesn't
    /// count, a pack is also found by names that it doesn't have.
    pub fn is_listed(mc_folder: &Path, name: &str) -> std::io::Result<bool> {
        Ok(Self::all(mc_folder)?.iter().any(|pack| pack.name == name))
    }

    pub(crate) fn mc_folder(&self) -> &Path {
        &self.mc_folder
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn path(&self) -> PathBuf {
        modpack_path(&self.mc_folder, &self.name)
    }

    /// The manifest, or `None` in a folder without one. It takes the folder's
    /// name, which is the pack's whatever an older manifest says.
    pub fn manifest(&self) -> Result<Option<InstalledModpack>> {
        let folder = self.path();
        for file in [MANIFEST, LEGACY_MANIFEST] {
            match std::fs::read(folder.join(file)) {
                Ok(raw) => {
                    let mut manifest = parse_manifest(&raw, &self.name)?;
                    manifest.name.clone_from(&self.name);
                    return Ok(Some(manifest));
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(None)
    }

    /// The manifest, or for a folder without one that of a pack with no
    /// version, loader or mods.
    pub(crate) fn manifest_or_empty(&self) -> Result<InstalledModpack> {
        match self.manifest()? {
            Some(manifest) => Ok(manifest),
            None if self.path().is_dir() => Ok(self.empty_manifest()),
            None => Err(anyhow::Error::from(ErrorCode::ModpackMissing)),
        }
    }

    /// Whether the pack is for this game already, as far as one is given.
    pub(crate) fn is_for(&self, version: Option<&str>, loader: Option<ModLoader>) -> Result<bool> {
        let manifest = self.manifest_or_empty()?;
        Ok(version.is_none_or(|it| it == manifest.version)
            && loader.is_none_or(|it| it == manifest.mod_loader))
    }

    pub(crate) fn empty_manifest(&self) -> InstalledModpack {
        InstalledModpack {
            mod_config_version: String::new(),
            quadrant_version: String::new(),
            name: self.name.clone(),
            version: NO_VERSION.to_string(),
            mod_loader: ModLoader::Unknown,
            mods: Vec::new(),
            server: None,
        }
    }

    /// Whether the manifest is still a `modConfig.json`, which the next write
    /// replaces.
    pub(crate) fn has_legacy_manifest(&self) -> bool {
        let folder = self.path();
        !folder.join(MANIFEST).exists() && folder.join(LEGACY_MANIFEST).exists()
    }

    /// Changes the manifest as it is now, or fails with `ModpackMissing`
    /// without one. Nothing is written when `change` or the reading fails.
    #[cfg(test)]
    pub(crate) fn edit<T>(
        &self,
        change: impl FnOnce(&mut InstalledModpack) -> Result<T>,
    ) -> Result<T> {
        let lock = self.lock()?;
        let mut manifest = self.manifest()?.ok_or(ErrorCode::ModpackMissing)?;
        let result = change(&mut manifest)?;
        self.write_manifest(&self.change(&lock, Reason::Edited), manifest)?;
        Ok(result)
    }

    /// Writes what Quadrant learned about the mods into the manifest as it is
    /// now, which nobody wants to go back from. Fails with `ModpackMissing`
    /// without one.
    pub(crate) fn note<T>(
        &self,
        change: impl FnOnce(&mut InstalledModpack) -> Result<T>,
    ) -> Result<T> {
        let lock = self.lock()?;
        let mut manifest = self.manifest()?.ok_or(ErrorCode::ModpackMissing)?;
        let result = change(&mut manifest)?;
        self.tidy_notes_before_writing(&lock);
        self.write_manifest(&Changing::nothing(&lock), manifest)?;
        Ok(result)
    }

    /// Changes the manifest as it is now, and gives a pack folder without one
    /// its own. Nothing is written when `change` or the reading fails.
    pub(crate) fn edit_or_create<T>(
        &self,
        change: impl FnOnce(&mut InstalledModpack) -> Result<T>,
    ) -> Result<T> {
        let lock = self.lock()?;
        let mut manifest = self.manifest_or_empty()?;
        let result = change(&mut manifest)?;
        self.tidy_notes_before_writing(&lock);
        self.write_manifest(&self.change(&lock, Reason::Edited), manifest)?;
        Ok(result)
    }

    /// Fails with `HistoryUnfinished` while the pack is between two points of its
    /// history, where a change would mix with what is still to come. See
    /// [`history::finish`].
    pub(crate) fn lock(&self) -> Result<PacksLock> {
        let lock = self.lock_as_it_is()?;
        if history::is_unfinished(self) {
            return Err(ErrorCode::HistoryUnfinished.into());
        }
        Ok(lock)
    }

    /// [`Self::lock`] for what does the same to every file, such as moving or
    /// deleting the whole folder.
    pub(crate) fn lock_as_it_is(&self) -> Result<PacksLock> {
        Ok(PacksLock {
            _leaves: Leaves::of(self),
            ..lock_packs(&self.mc_folder)?
        })
    }

    /// Files that an older version put at the top move into their folders with
    /// it.
    pub(crate) fn write_manifest(
        &self,
        _changing: &Changing<'_>,
        manifest: InstalledModpack,
    ) -> Result<()> {
        let folder = self.path();
        move_into_folders(&folder, &manifest.mods);
        let replaces_legacy = self.has_legacy_manifest();
        write_file_atomically(folder.join(MANIFEST), self.manifest_text(manifest)?)?;
        if replaces_legacy {
            let _ = std::fs::remove_file(folder.join(LEGACY_MANIFEST));
        }
        Ok(())
    }

    /// What the file of a manifest holds.
    pub(crate) fn manifest_text(&self, manifest: InstalledModpack) -> Result<String> {
        Ok(serde_json::to_string_pretty(&InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: quadrant_version(),
            name: self.name.clone(),
            ..manifest
        })?)
    }

    /// When the pack was last synced and with which cloud pack. Nothing else
    /// depends on it, so a damaged file reads as never synced.
    pub fn sync_info(&self) -> Option<SyncInfo> {
        let raw = match std::fs::read(self.path().join(SYNC_INFO)) {
            Ok(raw) => raw,
            Err(error) if error.kind() == ErrorKind::NotFound => return None,
            Err(error) => {
                log::warn!("Can't read when \"{}\" was synced: {error}", self.name);
                return None;
            }
        };
        serde_json::from_slice(&raw)
            .inspect_err(|error| {
                log::warn!(
                    "Ignoring damaged sync metadata for modpack \"{}\": {error}",
                    self.name
                );
            })
            .ok()
    }

    /// Whether the pack was changed since it was last synced. One last synced
    /// by an older version only says so once a change was noted.
    pub fn changed_since_sync(&self) -> Result<bool> {
        let Some(synced) = self.sync_info().and_then(|info| info.contents) else {
            return Ok(false);
        };
        Ok(self.contents()? != synced)
    }

    /// The digest [`InstalledModpack::contents`] of what the pack holds now.
    pub(crate) fn contents(&self) -> Result<String> {
        Ok(self.manifest_or_empty()?.contents())
    }

    /// Notes a change just made to a pack last synced by an older version,
    /// which didn't record what it synced.
    pub fn note_change(&self) -> Result<()> {
        let lock = self.lock()?;
        match self.sync_info() {
            Some(info) if info.last_synced != 0 && info.contents.is_none() => {
                let contents = Some(String::new());
                self.set_sync_info(&lock, &SyncInfo { contents, ..info })
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn set_sync_info(&self, _lock: &PacksLock, info: &SyncInfo) -> Result<()> {
        write_file_atomically(
            self.path().join(SYNC_INFO),
            serde_json::to_string_pretty(info)?,
        )?;
        Ok(())
    }

    /// Makes the pack one that was never synced.
    pub(crate) fn forget_sync_info(&self, _lock: &PacksLock) -> Result<()> {
        match std::fs::remove_file(self.path().join(SYNC_INFO)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack_folder() -> (tempfile::TempDir, PackDir) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(modpack_path(dir.path(), "alpha")).unwrap();
        let pack = PackDir::open(dir.path(), "alpha").unwrap();
        (dir, pack)
    }

    fn set_version(version: &str) -> impl FnOnce(&mut InstalledModpack) -> Result<()> {
        move |manifest| {
            manifest.version = version.to_string();
            Ok(())
        }
    }

    fn is_missing(error: &anyhow::Error) -> bool {
        matches!(error.downcast_ref(), Some(ErrorCode::ModpackMissing))
    }

    #[test]
    fn only_edit_or_create_gives_a_folder_without_a_manifest_one() {
        let (dir, pack) = pack_folder();

        assert!(is_missing(&pack.edit(set_version("1.21")).unwrap_err()));
        assert!(pack.manifest().unwrap().is_none());

        pack.edit_or_create(set_version("1.21")).unwrap();
        let manifest = pack.manifest().unwrap().unwrap();
        assert_eq!(manifest.name, "alpha");
        assert_eq!(manifest.version, "1.21");
        assert_eq!(manifest.mod_loader, ModLoader::Unknown);

        let gone = PackDir::at(dir.path(), "gone");
        assert!(is_missing(
            &gone.edit_or_create(set_version("1.21")).unwrap_err()
        ));
        assert!(!gone.path().exists());
    }

    #[test]
    fn a_failed_edit_writes_nothing() {
        let (_dir, pack) = pack_folder();
        pack.edit_or_create(set_version("1.21")).unwrap();

        let failed = pack.edit(|manifest| {
            manifest.version = "1.22".to_string();
            Err::<(), _>(anyhow::anyhow!("no"))
        });

        assert!(failed.is_err());
        assert_eq!(pack.manifest().unwrap().unwrap().version, "1.21");
    }

    #[test]
    fn a_write_moves_an_old_manifest_to_the_current_file_and_name() {
        let (_dir, pack) = pack_folder();
        let legacy = pack.path().join(LEGACY_MANIFEST);
        std::fs::write(
            &legacy,
            r#"{"name":"old name","version":"1.18","modLoader":"Fabric","mods":[]}"#,
        )
        .unwrap();
        assert_eq!(pack.manifest().unwrap().unwrap().name, "alpha");
        assert!(legacy.exists());

        pack.edit(set_version("1.21")).unwrap();

        assert!(!legacy.exists());
        let written: InstalledModpack =
            serde_json::from_slice(&std::fs::read(pack.path().join(MANIFEST)).unwrap()).unwrap();
        assert_eq!(written.name, "alpha");
        assert_eq!(written.version, "1.21");
        assert_eq!(written.mod_loader, ModLoader::Fabric);
        assert_eq!(written.mod_config_version, "2");
    }

    #[test]
    fn validate_modpack_name_accepts_single_normal_components() {
        for name in ["alpha", "My Pack 2", "пак", "パック", "pack.v2"] {
            assert!(validate_modpack_name(name).is_ok(), "{name:?}");
        }
    }

    #[test]
    fn validate_modpack_name_rejects_traversal_and_multi_component_paths() {
        for name in [
            "",
            ".",
            "..",
            "a/b",
            "/etc",
            "../escape",
            "a/..",
            "a/./b",
            "modpacks/../../x",
        ] {
            assert!(validate_modpack_name(name).is_err(), "{name:?}");
        }
    }

    #[test]
    fn a_typed_name_loses_what_no_folder_can_have() {
        assert_eq!(
            clean_name("  My<Pack>: \"1/2\" \\ | ? *\n").unwrap(),
            "MyPack 12"
        );
        assert_eq!(clean_name("<> "), None);
        assert_eq!(strip_refused_characters("My: "), "My ");
    }
}
