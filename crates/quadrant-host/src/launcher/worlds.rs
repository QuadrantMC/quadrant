//! The worlds of an instance. What changes one, or needs all of it at one
//! moment, holds the instance: its game can't start meanwhile, and none of it is
//! done while that runs.

use std::path::{Path, PathBuf};

use quadrant_core::{
    Result,
    launcher::{
        destinations::{self, Destination},
        manifest::{RELAXED, VersionList},
        worlds::{
            self, World, archive, changes,
            fit::{self, WorldFit},
        },
    },
    recently_deleted::{DeletedFrom, DeletedItem},
};

use super::Launcher;

/// The files of an instance, while nothing else does something to it.
pub(super) struct Held {
    pub game_folder: PathBuf,
    /// Where what is deleted here goes.
    pub deleted: DeletedFrom,
}

impl Launcher {
    /// Does `change` to the files of the instance `id`. It fails with
    /// `InstanceRunning` while its game runs.
    pub(super) async fn hold<T: Send + 'static>(
        &self,
        id: &str,
        change: impl FnOnce(&Held) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let slot = self.claim(id).await?;
        let held = self.files_of(id)?;
        let changed = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            change(&held)
        });
        changed.await?
    }

    pub(super) fn files_of(&self, id: &str) -> Result<Held> {
        Ok(Held {
            game_folder: self.game_folder(id)?,
            deleted: self.inner.instances.deleted_from(id)?,
        })
    }

    /// Reads something of an instance, whatever that does.
    pub(super) async fn read<T: Send + 'static>(
        &self,
        id: &str,
        read: impl FnOnce(&Path) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let game_folder = self.game_folder(id)?;
        tokio::task::spawn_blocking(move || read(&game_folder)).await?
    }

    /// The folders of the instance's worlds.
    pub fn worlds(&self, id: &str) -> Result<Vec<String>> {
        Ok(worlds::worlds(&self.game_folder(id)?))
    }

    /// See [`worlds::lost_with`]. `None` if that can't be told.
    pub fn lost_worlds(&self, id: &str) -> Result<Option<Vec<String>>> {
        let lost = worlds::lost_with(&self.game_folder(id)?);
        Ok(lost
            .inspect_err(|error| log::warn!("Can't look for the worlds of {id:?}: {error}"))
            .ok())
    }

    /// What the instance's worlds are, those played last first. This reads much,
    /// for their sizes; [`Self::worlds`] has only the folders.
    pub async fn describe_worlds(&self, id: &str) -> Result<Vec<World>> {
        self.read(id, |game| Ok(worlds::list(game))).await
    }

    /// See [`destinations::destinations`].
    pub async fn destinations(&self, id: &str, count: usize) -> Result<Vec<Destination>> {
        let version = self.inner.instances.get(id)?.minecraft_version;
        self.read(id, move |game| {
            Ok(destinations::destinations(game, &version, count))
        })
        .await
    }

    /// See [`worlds::seed`].
    pub async fn world_seed(&self, id: &str, world: &str) -> Result<Option<i64>> {
        let world = world.to_string();
        self.read(id, move |game| worlds::seed(game, &world)).await
    }

    /// See [`changes::rename`].
    pub async fn rename_world(&self, id: &str, world: &str, name: &str) -> Result<()> {
        let (world, name) = (world.to_string(), name.to_string());
        let rename = move |held: &Held| changes::rename(&held.game_folder, &world, &name);
        self.hold(id, rename).await
    }

    /// What to warn of before [`Self::copy_world`] copies a world into another
    /// instance.
    pub async fn world_fit(&self, id: &str, world: &str, to: &str) -> Result<WorldFit> {
        let versions = VersionList::load(self.shared(), RELAXED).await;
        let versions = versions.inspect_err(|error| {
            log::warn!("Comparing Minecraft versions by their numbers: {error:#}");
        });
        let there = self.game_folder(to)?;
        let version = self.inner.instances.get(to)?.minecraft_version;
        let world = world.to_string();
        self.read(id, move |game| {
            fit::fit(game, &world, &there, &version, versions.ok().as_ref())
        })
        .await
    }

    /// Copies a world into the instance `to`, which can be the one it is in, and
    /// returns the copy's folder. Without a `name` it is called the same.
    pub async fn copy_world(
        &self,
        id: &str,
        world: &str,
        to: &str,
        name: Option<&str>,
    ) -> Result<String> {
        let other = match to == id {
            true => None,
            false => Some(self.claim(to).await?),
        };
        let there = self.game_folder(to)?;
        let (world, name) = (world.to_string(), name.map(str::to_string));
        self.hold(id, move |held| {
            let _other = other;
            changes::copy(&held.game_folder, &world, &there, name.as_deref())
        })
        .await
    }

    /// See [`archive::back_up`].
    pub async fn back_up_world(&self, id: &str, world: &str) -> Result<PathBuf> {
        let world = world.to_string();
        self.hold(id, move |held| archive::back_up(&held.game_folder, &world))
            .await
    }

    /// See [`archive::import`].
    pub async fn import_worlds(&self, id: &str, from: PathBuf) -> Result<Vec<String>> {
        self.hold(id, move |held| archive::import(&held.game_folder, &from))
            .await
    }

    /// Moves a world to what was recently deleted.
    pub async fn delete_world(&self, id: &str, world: &str) -> Result<DeletedItem> {
        let world = world.to_string();
        self.hold(id, move |held| {
            changes::delete(&held.game_folder, &world, &held.deleted)
        })
        .await
    }
}
