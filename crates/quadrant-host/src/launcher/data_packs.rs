//! The data packs of an instance's worlds. As for the worlds themselves, none
//! changes while the game runs.

use std::path::PathBuf;

use quadrant_core::{
    Result,
    content::ContentFile,
    install::ProjectRef,
    launcher::worlds::data_packs::DataPacks,
    loose::{LooseFile, LooseFiles, rules::LooseRules},
    models::ModSource,
    recently_deleted::DeletedItem,
};

use super::{Launcher, worlds::Held};

impl Launcher {
    /// See [`DataPacks::list`].
    pub async fn data_packs(&self, id: &str, world: &str) -> Result<Vec<ContentFile>> {
        let world = world.to_string();
        self.read(id, move |game| Ok(DataPacks::of(game, &world)?.list()))
            .await
    }

    /// See [`DataPacks::switch`].
    pub async fn switch_data_packs(
        &self,
        id: &str,
        world: &str,
        file_names: Vec<String>,
        on: bool,
    ) -> Result<()> {
        self.hold_packs(id, world, move |packs, _| packs.switch(&file_names, on))
            .await
    }

    /// See [`DataPacks::add_file`].
    pub async fn add_data_pack(&self, id: &str, world: &str, file: PathBuf) -> Result<String> {
        self.hold_packs(id, world, move |packs, held| {
            packs.add_file(&file, &held.deleted)
        })
        .await
    }

    /// Downloads a data pack into a world and returns the name of its file there.
    /// It is the one with the id `file_id`, or the newest for the instance's
    /// Minecraft version.
    pub async fn install_data_pack(
        &self,
        id: &str,
        world: &str,
        project: &ProjectRef,
        file_id: Option<&str>,
    ) -> Result<String> {
        let _slot = self.claim(id).await?;
        let held = self.files_of(id)?;
        DataPacks::of(&held.game_folder, world)?
            .add_project(
                (project.provider, &project.id),
                file_id,
                &self.inner.instances.get(id)?.minecraft_version,
                &held.deleted,
                &self.inner.config,
                &self.inner.events,
            )
            .await
    }

    /// Which projects the packs belong to, and which have a newer file for the
    /// instance's Minecraft version.
    pub async fn check_data_packs(
        &self,
        id: &str,
        world: &str,
        file_names: Vec<String>,
    ) -> Result<LooseFiles> {
        let minecraft = self.inner.instances.get(id)?.minecraft_version;
        DataPacks::of(&self.game_folder(id)?, world)?
            .check_updates(file_names, &minecraft, &self.inner.config)
            .await
    }

    /// Installs the update that [`Self::check_data_packs`] found and returns the
    /// name of the new file.
    pub async fn update_data_pack(
        &self,
        id: &str,
        world: &str,
        file: &LooseFile,
    ) -> Result<String> {
        let _slot = self.claim(id).await?;
        DataPacks::of(&self.game_folder(id)?, world)?
            .update(file, &self.inner.config, &self.inner.events)
            .await
    }

    /// Decides whether the world gets updates of a project, and which.
    pub fn set_data_pack_rules(
        &self,
        id: &str,
        world: &str,
        project: (&ModSource, &str),
        rules: LooseRules,
    ) -> Result<()> {
        let (source, project) = project;
        DataPacks::of(&self.game_folder(id)?, world)?.set_rules(source, project, rules)
    }

    /// See [`DataPacks::delete`].
    pub async fn delete_data_packs(
        &self,
        id: &str,
        world: &str,
        file_names: Vec<String>,
    ) -> Result<Vec<DeletedItem>> {
        self.hold_packs(id, world, move |packs, held| {
            packs.delete(&file_names, &held.deleted)
        })
        .await
    }

    async fn hold_packs<T: Send + 'static>(
        &self,
        id: &str,
        world: &str,
        change: impl FnOnce(&DataPacks, &Held) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let world = world.to_string();
        self.hold(id, move |held| {
            change(&DataPacks::of(&held.game_folder, &world)?, held)
        })
        .await
    }
}
