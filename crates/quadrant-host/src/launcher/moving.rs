//! Which folder the instances are in, and moving them all to another one.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use quadrant_core::{
    Result,
    error::ErrorCode,
    launcher::instance::{Instances, MovePlan, Moved, Usage},
    models::Transfer,
    ports::SettingsStore as _,
    settings::INSTANCES_FOLDER,
};

use super::{Launcher, lock, slot::Slot};
use crate::config_store::ConfigStore;

/// The instances where the setting says they are.
pub(crate) fn instances(data_dir: &Path, config: ConfigStore) -> Instances {
    let chosen = move || {
        let folder = INSTANCES_FOLDER.read(&config.entries()?);
        Ok(folder.map(PathBuf::from))
    };
    Instances::in_chosen(data_dir, std::sync::Arc::new(chosen))
}

impl Launcher {
    /// The folder that the instances are in. It can be on a drive that isn't
    /// there at the moment.
    pub fn instances_folder(&self) -> Result<PathBuf> {
        self.inner.instances.place()
    }

    /// The one they are in unless the user wants another.
    pub fn default_instances_folder(&self) -> &Path {
        self.inner.instances.default_place()
    }

    /// What the instances take, which means reading the size of all there is.
    pub async fn instances_usage(&self) -> Result<Usage> {
        let instances = self.inner.instances.clone();
        tokio::task::spawn_blocking(move || instances.usage()).await?
    }

    /// Looks what [`Self::move_instances`] to `folder` would do. This reads the
    /// size of everything there is.
    pub async fn plan_move(&self, folder: PathBuf) -> Result<MovePlan> {
        let instances = self.inner.instances.clone();
        tokio::task::spawn_blocking(move || instances.plan_move(&folder)).await?
    }

    /// Moves all instances to `folder`, or to `instances` in it when it isn't
    /// empty, and has every Quadrant on this computer use them there. Fails
    /// with `InstanceRunning` while anything is done with one of them. `report`
    /// is told how much was copied to another drive and says whether to go on;
    /// if not, nothing changed and this returns `None`.
    pub async fn move_instances(
        &self,
        folder: PathBuf,
        report: impl Fn(Transfer) -> bool + Send + 'static,
    ) -> Result<Option<Moved>> {
        let slots = self.claim_all().await?;
        let launcher = self.clone();
        let moved = tokio::task::spawn_blocking(move || {
            // Windows doesn't move a folder with an open file in it.
            #[cfg(windows)]
            let slots = {
                let mut slots = slots;
                if launcher.inner.instances.plan_move(&folder)?.is_same_drive {
                    slots.iter_mut().for_each(Slot::unlock_file);
                }
                slots
            };
            let moved =
                launcher
                    .inner
                    .instances
                    .move_to(&folder, &|to| launcher.use_folder(to), &report);
            drop(slots);
            moved
        });
        moved.await?
    }

    async fn claim_all(&self) -> Result<Vec<Slot>> {
        let list = self.inner.instances.list()?;
        let readable = list.instances.iter().map(|instance| instance.id());
        let mut slots = Vec::new();
        for id in readable.chain(list.unreadable.iter().map(String::as_str)) {
            slots.push(self.claim(id).await?);
        }
        // They keep the files of the logs open.
        lock(&self.inner.outputs).clear();
        Ok(slots)
    }

    fn use_folder(&self, folder: &Path) -> Result<()> {
        let is_default = folder == self.default_instances_folder();
        let chosen = (!is_default)
            .then(|| {
                folder
                    .to_str()
                    .map(ToString::to_string)
                    .with_context(|| format!("{} isn't Unicode", folder.display()))
                    .context(ErrorCode::InstancesFolderUnusable)
            })
            .transpose()?;
        self.inner
            .config
            .change(|values| INSTANCES_FOLDER.write(values, chosen))
    }
}
