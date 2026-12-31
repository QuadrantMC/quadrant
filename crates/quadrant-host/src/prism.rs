//! Prism Launcher's instances, as places to apply a modpack to.

use std::path::PathBuf;

use quadrant_core::{
    Result,
    error::ErrorCode,
    game_dir::GameDir,
    pack_dir::PackDir,
    ports::SettingsStore as _,
    prism::{self, PrismInstance, PrismSyncPlan},
    settings,
};

use crate::{config_store::ConfigStore, modpacks::require_modpack, places::Places};

/// The Prism Launcher on this computer, if the settings let Quadrant use it.
#[derive(Clone)]
pub(crate) struct PrismLauncher {
    config: ConfigStore,
    places: Places,
}

/// See [`PrismLauncher::instances_dir_for_maintenance`].
pub(crate) fn instances_dir_for_maintenance(config: &ConfigStore) -> Result<Option<PathBuf>> {
    let override_dir = config
        .get(&settings::PRISM_LAUNCHER_FOLDER)?
        .filter(|folder| !folder.trim().is_empty())
        .map(PathBuf::from);
    Ok(prism::find_data_dir(override_dir).map(|data_dir| prism::instances_dir(&data_dir)))
}

impl PrismLauncher {
    pub(crate) fn new(config: ConfigStore, places: Places) -> Self {
        Self { config, places }
    }

    /// The instances folder whatever the settings say, for keeping links
    /// Quadrant already made from going stale. A modpack renamed or deleted
    /// while Prism is no place for one must still not leave an instance pointing at a
    /// folder that is not there.
    pub(crate) fn instances_dir_for_maintenance(&self) -> Result<Option<PathBuf>> {
        instances_dir_for_maintenance(&self.config)
    }

    /// The instances folder for callers that list, or `None` when Prism is none
    /// of the other launchers or Prism is not installed where Quadrant can see it. The single
    /// gate every read-only Prism path goes through.
    pub(crate) fn instances_dir(&self) -> Result<Option<PathBuf>> {
        if !self.places.others()?.prism {
            return Ok(None);
        }
        self.instances_dir_for_maintenance()
    }

    /// [`Self::instances_dir`] for what copies instances out of it, which the
    /// user can start while they only play in Quadrant too.
    #[cfg(feature = "launcher")]
    pub(crate) fn instances_dir_for_import(&self) -> Result<Option<PathBuf>> {
        if self.places.is_launcher_only()? {
            return self.instances_dir_for_maintenance();
        }
        self.instances_dir()
    }

    /// The folder of an instance to act on. A disabled feature and a missing
    /// Prism install are different errors.
    pub(crate) fn instance_dir(&self, instance_id: &str) -> Result<PathBuf> {
        self.places.require_others()?;
        if !self.places.others()?.prism {
            return Err(ErrorCode::Forbidden.into());
        }
        let instances_dir = self
            .instances_dir_for_maintenance()?
            .ok_or(ErrorCode::PrismInstanceMissing)?;
        prism::resolve_instance_dir(&instances_dir, instance_id)
    }

    pub(crate) fn game_dir(&self, instance_id: &str) -> Result<GameDir> {
        Ok(GameDir::prism(&self.instance_dir(instance_id)?))
    }

    pub(crate) fn instances(&self) -> Result<Vec<PrismInstance>> {
        let Some(instances_dir) = self.instances_dir()? else {
            return Ok(Vec::new());
        };
        prism::list_instances(&instances_dir, &self.config.minecraft_folder()?)
    }

    pub(crate) async fn apply(&self, modpack: &str, instance_id: &str) -> Result<()> {
        let instance_dir = self.instance_dir(instance_id)?;
        let pack = PackDir::open(&self.config.minecraft_folder()?, modpack)?;
        prism::apply_modpack_to_instance(&pack, &instance_dir).await
    }

    pub(crate) fn detach(&self, instance_id: &str) -> Result<()> {
        let instance_dir = self.instance_dir(instance_id)?;
        prism::detach_instance(&self.config.minecraft_folder()?, &instance_dir)
    }

    pub(crate) async fn sync_plans(&self, modpack: &str) -> Result<Vec<PrismSyncPlan>> {
        let Some(instances_dir) = self.instances_dir()? else {
            return Ok(Vec::new());
        };
        let modpack = require_modpack(&self.config, modpack).await?;

        let mut plans = Vec::new();
        for instance in self.instances()? {
            let planned = prism::resolve_instance_dir(&instances_dir, &instance.id)
                .and_then(|instance_dir| prism::read_pack_manifest(&instance_dir))
                .and_then(|pack| {
                    prism::components::plan_sync(&pack, &modpack.version, modpack.mod_loader)
                });
            match planned {
                Ok(plan) => plans.push(PrismSyncPlan {
                    instance_id: instance.id,
                    minecraft_version: plan.minecraft_version,
                    mod_loader: plan.mod_loader,
                }),
                // One unreadable manifest must not cost the user the plans for
                // the instances Quadrant can read.
                Err(error) => log::warn!(
                    "Skipping Prism instance \"{}\" while planning: {error}",
                    instance.id
                ),
            }
        }
        Ok(plans)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Folders, write_components};
    use quadrant_core::models::{ModLoader, modpack_path};
    use serde_json::{Value, json};
    use std::fs;

    #[test]
    fn removing_the_prism_folder_override_falls_back_to_discovery() {
        let folders = Folders::new();
        let prism = folders.prism();
        let chosen = Some(folders.prism_dir.join("instances"));
        assert_eq!(prism.instances_dir().unwrap(), chosen);

        folders.set(&settings::PRISM_LAUNCHER_FOLDER, None);

        // Falls back to platform discovery, which finds nothing under a temp dir.
        assert_ne!(prism.instances_dir().unwrap(), chosen);
    }

    /// Older configs can still hold the JSON null the Tauri app used to write to
    /// clear a key, and that has to read as no override rather than as a path.
    #[test]
    fn a_stored_null_prism_folder_is_treated_as_no_override() {
        let folders = Folders::new();
        folders
            .config
            .edit(|values| {
                values.insert("prismLauncherFolder".to_string(), Value::Null);
            })
            .unwrap();

        assert_ne!(
            folders.prism().instances_dir().unwrap(),
            Some(folders.prism_dir.join("instances"))
        );
    }

    #[tokio::test]
    async fn prism_instances_are_hidden_while_the_feature_is_off() {
        let folders = Folders::new();
        folders.use_prism(false);
        folders.write_instance("alpha", "Alpha");

        let prism = folders.prism();
        assert!(prism.instances().unwrap().is_empty());
        assert!(prism.sync_plans("pack").await.unwrap().is_empty());
        for error in [
            prism.apply("pack", "alpha").await.unwrap_err(),
            // Unlinking is behind the flag like everything else Prism: a user
            // who wants it back turns the feature on again.
            prism.detach("alpha").unwrap_err(),
        ] {
            assert!(error.to_string().contains("errorForbidden"), "{error}");
        }
    }

    #[tokio::test]
    async fn sync_plans_report_the_move_each_instance_would_make() {
        let folders = Folders::new();
        write_components(
            &folders.write_instance("alpha", "Alpha"),
            json!([
                { "uid": "net.minecraft", "version": "1.21.1" },
                { "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" }
            ]),
        );
        write_components(
            &folders.write_instance("beta", "Beta"),
            json!([{ "uid": "net.minecraft", "version": "1.20.1" }]),
        );
        // The listing takes the version and loader to sync to from it.
        fs::write(
            modpack_path(&folders.mc_folder, "pack").join("modConfigV2.json"),
            json!({
                "modConfigVersion": "2",
                "quadrantVersion": "26.9.1",
                "name": "pack",
                "version": "1.21.1",
                "modLoader": "Fabric",
                "mods": []
            })
            .to_string(),
        )
        .unwrap();
        let prism = folders.prism();

        let plans = prism.sync_plans("pack").await.unwrap();

        assert_eq!(
            plans,
            [
                // Already on 1.21.1, and Fabric needs no build of its own.
                PrismSyncPlan {
                    instance_id: "alpha".to_string(),
                    minecraft_version: None,
                    mod_loader: None,
                },
                PrismSyncPlan {
                    instance_id: "beta".to_string(),
                    minecraft_version: Some("1.21.1".to_string()),
                    mod_loader: Some(ModLoader::Fabric),
                },
            ]
        );
        assert!(
            prism
                .sync_plans("ghost")
                .await
                .unwrap_err()
                .to_string()
                .contains("errorModpackMissing")
        );
    }
}
