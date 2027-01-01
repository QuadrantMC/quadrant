//! What the host does with files: making modpacks of them, adding them to one,
//! finding what a modpack misses, and exporting one for other launchers.

use std::path::PathBuf;

#[cfg(feature = "launcher")]
use quadrant_core::events::LauncherAccess;
use quadrant_core::{
    Result,
    entries::{EntryKey, Kept},
    game_dir::GameDir,
    give_up::GiveUp,
    install::{
        ProjectRef,
        modpack::{ImportedPack, PackImport, fetch_pack, free_pack_name, import_modpack},
    },
    local_files::{self, AddTarget, AddedFile, FoundFile},
    missing_files::{self, LookedInto},
    pack_dir::PackDir,
    pack_export::{self, ExportFormat, ExportOptions, ExportPlan},
    pack_file::{PackFile, missing::MissingFile},
};

use crate::{QuadrantHost, entries};

/// A modpack that was made of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct MadePack {
    pub pack: ImportedPack,
    /// The id of the instance that plays it. `None` without the launcher, or if
    /// no instance can.
    pub instance: Option<String>,
}

impl QuadrantHost {
    /// What the modpack in the file at `path` says of itself.
    pub async fn read_pack_file(&self, path: PathBuf) -> Result<PackFile> {
        tokio::task::spawn_blocking(move || PackFile::read(&path)).await?
    }

    /// See [`fetch_pack`].
    pub async fn fetch_pack(&self, project: &ProjectRef, file_id: &str) -> Result<PackFile> {
        fetch_pack(project, file_id, &self.inner.events).await
    }

    /// See [`free_pack_name`].
    pub fn free_pack_name(&self, wanted: &str) -> Result<String> {
        free_pack_name(&self.get_minecraft_folder()?, wanted)
    }

    /// Makes a modpack of a file and, while the launcher is shown and doesn't
    /// wait for a Quadrant ID, an instance that plays it with `memory` in MB and
    /// gets its settings. It is all of it or
    /// nothing, also when the future is dropped.
    pub async fn import_modpack(
        &self,
        mut import: PackImport,
        memory: Option<u64>,
    ) -> Result<MadePack> {
        import.pack.server = self.server_to_take(import.pack.server);
        let mc_folder = self.get_minecraft_folder()?;
        let key = EntryKey::pack(&import.name);
        let kept = Kept::from_website(import.icon.clone());
        #[cfg(not(feature = "launcher"))]
        {
            // Only an instance has it.
            let _ = memory;
            let pack = import_modpack(
                &mc_folder,
                import,
                None,
                &self.inner.config_store,
                &self.inner.events,
            )
            .await?;
            entries::give(&self.inner.config_store, &key, &kept);
            Ok(MadePack {
                pack,
                instance: None,
            })
        }
        #[cfg(feature = "launcher")]
        {
            let launcher = self.launcher().clone();
            let prepared = if launcher.access() == LauncherAccess::Shown {
                launcher.prepare_for(&import, memory)?
            } else {
                None
            };
            let game = prepared.as_ref().map(|prepared| prepared.game_folder());
            let pack = import_modpack(
                &mc_folder,
                import,
                game.as_deref(),
                &self.inner.config_store,
                &self.inner.events,
            )
            .await?;
            entries::give(&self.inner.config_store, &key, &kept);
            let Some(prepared) = prepared else {
                return Ok(MadePack {
                    pack,
                    instance: None,
                });
            };
            // On its own thread, so that a future dropped now doesn't leave the
            // modpack without its instance.
            let name = pack.name.clone();
            let finish = move || launcher.finish_import(prepared, &name);
            let instance = tokio::task::spawn_blocking(finish).await??;
            Ok(MadePack {
                pack,
                instance: Some(instance),
            })
        }
    }

    /// How many files the modpack misses, without asking anybody.
    pub fn count_missing_files(&self, modpack: &str) -> Result<usize> {
        missing_files::count(&self.get_minecraft_folder()?, modpack)
    }

    /// See [`missing_files::list`].
    pub async fn missing_files(&self, modpack: &str) -> Result<Vec<MissingFile>> {
        missing_files::list(&self.get_minecraft_folder()?, modpack).await
    }

    /// Takes the file for the one of `wanted` that it is, and returns that
    /// one's key. See [`missing_files::take`].
    pub async fn take_missing_file(
        &self,
        modpack: String,
        wanted: Vec<MissingFile>,
        file: PathBuf,
    ) -> Result<String> {
        self.finish_going_back(&modpack).await?;
        let mc_folder = self.get_minecraft_folder()?;
        let games = self.inner.content.games_of(Some(&modpack), None)?;
        let name = modpack.clone();
        let take = move || missing_files::take(&mc_folder, &name, &wanted, &file, &games);
        let taken = tokio::task::spawn_blocking(take).await?;
        self.inner.content.refresh(&modpack).await;
        taken
    }

    /// Takes what `folder` has of `wanted`. See [`missing_files::look_into`].
    pub async fn look_for_missing_files(
        &self,
        modpack: String,
        wanted: Vec<MissingFile>,
        folder: PathBuf,
    ) -> Result<LookedInto> {
        self.finish_going_back(&modpack).await?;
        let mc_folder = self.get_minecraft_folder()?;
        let games = self.inner.content.games_of(Some(&modpack), None)?;
        let name = modpack.clone();
        let look = move || missing_files::look_into(&mc_folder, &name, &wanted, &folder, &games);
        let looked = tokio::task::spawn_blocking(look).await?;
        self.inner.content.refresh(&modpack).await;
        looked
    }

    /// Stops asking for the files with these keys.
    pub fn leave_out_missing_files(&self, modpack: &str, keys: &[String]) -> Result<()> {
        missing_files::leave_out(&self.get_minecraft_folder()?, modpack, keys)
    }

    /// What the files at `paths` are, for [`Self::add_files`] to add to
    /// `modpack`, or to the game at `content_location`. See
    /// [`local_files::look_at`].
    pub async fn look_at_files(
        &self,
        paths: Vec<PathBuf>,
        modpack: Option<&str>,
        content_location: Option<&str>,
    ) -> Result<Vec<FoundFile>> {
        let target = self.add_target(modpack, content_location)?;
        local_files::look_at(paths, &target, &self.enabled_providers()?).await
    }

    /// Adds mods to `modpack`, and resource packs and shaders to the game at
    /// `content_location`, or else to the modpack too. See
    /// [`local_files::add`]. While a game runs with the modpack, no file may take
    /// the place of one it has open.
    pub async fn add_files(
        &self,
        files: Vec<FoundFile>,
        modpack: Option<&str>,
        content_location: Option<&str>,
    ) -> Result<Vec<AddedFile>> {
        let target = self.add_target(modpack, content_location)?;
        #[cfg(feature = "launcher")]
        if let Some(modpack) = modpack.filter(|_| files.iter().any(FoundFile::replaces)) {
            self.launcher().require_stopped(modpack)?;
        }
        if let Some(modpack) = modpack {
            self.finish_going_back(modpack).await?;
        }
        let add = move || local_files::add(files, &target);
        let added = tokio::task::spawn_blocking(add).await?;
        let is_changed = added
            .iter()
            .any(|file| file.result.as_ref().is_ok_and(|added| added.is_listed));
        if let Some(modpack) = modpack {
            self.inner.content.refresh(modpack).await;
            if is_changed {
                self.inner.pushes.push_change(modpack).await;
            }
        }
        Ok(added)
    }

    fn add_target(&self, modpack: Option<&str>, location: Option<&str>) -> Result<AddTarget> {
        let mc_folder = self.get_minecraft_folder()?;
        let pack = modpack.map(|modpack| PackDir::open(&mc_folder, modpack));
        let games = match (modpack, location) {
            (Some(_), None) => Vec::new(),
            _ => self.inner.content.games_of(None, location)?,
        };
        Ok(AddTarget {
            pack: pack.transpose()?,
            games,
            mc_folder,
        })
    }

    /// What an export of the modpack would have. Its settings, resource packs
    /// and shaders are those of the game that plays it, if one does, and one of
    /// Quadrant's own instances also says which version of the loader. See
    /// [`pack_export::plan`].
    pub async fn plan_export(&self, modpack: &str, format: ExportFormat) -> Result<ExportPlan> {
        let mc_folder = self.get_minecraft_folder()?;
        let pack = PackDir::open(&mc_folder, modpack)?;
        #[cfg(feature = "launcher")]
        if let Some((game, loader)) = self.launcher().game_to_export(modpack)? {
            return pack_export::plan(&pack, format, Some(&game), loader).await;
        }
        let games = self.inner.content.games_of(Some(modpack), None)?;
        // The Minecraft folder is named for a modpack that no game has, too.
        let has_it = |game: &&GameDir| game.applied_pack(&mc_folder).as_deref() == Some(modpack);
        pack_export::plan(&pack, format, games.iter().find(has_it), None).await
    }

    /// See [`pack_export::write`]. Dropping the future gives up.
    pub async fn write_export(
        &self,
        plan: ExportPlan,
        options: ExportOptions,
        destination: PathBuf,
    ) -> Result<()> {
        let events = self.inner.events.clone();
        let give_up = GiveUp::default();
        let _gives_up = give_up.when_dropped();
        let write = move || pack_export::write(&plan, &options, &destination, &give_up, &events);
        tokio::task::spawn_blocking(write).await?
    }
}

#[cfg(test)]
mod tests;
