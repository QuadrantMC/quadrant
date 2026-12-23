//! The modpacks in the Minecraft folder.

use quadrant_core::{Result, error::ErrorCode, models::LocalModpack, modpacks::get_modpack};

use crate::config_store::ConfigStore;

/// The named modpack as the listing shows it, or `ModpackMissing`.
pub(crate) async fn require_modpack(config: &ConfigStore, name: &str) -> Result<LocalModpack> {
    Ok(get_modpack(&config.minecraft_folder()?, name)
        .await?
        .ok_or(ErrorCode::ModpackMissing)?)
}

#[cfg(test)]
mod tests {
    use crate::testing::Folders;
    use quadrant_core::models::modpack_path;

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn deleting_a_modpack_gives_its_prism_instances_their_mods_back() {
        let folders = Folders::new();
        let host = folders.host();
        let instance = folders.write_instance("alpha", "Alpha");
        // "pack" has no manifest, so it reports version "-" and applying it
        // syncs no components and resolves no loader build.
        let mods_path = instance.join("minecraft").join("mods");
        std::fs::create_dir_all(&mods_path).unwrap();
        std::fs::write(mods_path.join("loose.jar"), "jar").unwrap();
        folders.use_prism(true);
        host.apply_modpack_to_prism_instance("pack".to_string(), "alpha".to_string())
            .await
            .unwrap();
        // Unlinking is maintenance, so it happens with the feature off too.
        folders.use_prism(false);

        host.delete_modpack("pack".to_string()).await.unwrap();

        assert!(!mods_path.is_symlink());
        assert!(mods_path.join("loose.jar").exists());
        assert!(
            !instance
                .join(quadrant_core::prism::PACK_MANIFEST_BACKUP)
                .exists()
        );
        assert!(!modpack_path(&folders.mc_folder, "pack").exists());
    }

    /// Before Quadrant knew Prism, the way to use both was to choose an
    /// instance's folder as the Minecraft folder.
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn deleting_a_modpack_keeps_the_mods_of_an_instance_that_is_the_minecraft_folder() {
        let folders = Folders::new();
        let host = folders.host();
        let mc_folder = folders.write_instance("alpha", "Alpha").join("minecraft");
        folders.set(
            &quadrant_core::settings::MC_FOLDER,
            mc_folder.to_string_lossy().into_owned(),
        );
        std::fs::create_dir_all(modpack_path(&mc_folder, "pack")).unwrap();
        let mods_path = mc_folder.join("mods");
        std::fs::create_dir_all(&mods_path).unwrap();
        std::fs::write(mods_path.join("loose.jar"), "jar").unwrap();
        host.apply_modpack_to_prism_instance("pack".to_string(), "alpha".to_string())
            .await
            .unwrap();
        assert!(host.get_modpacks(false).await.unwrap()[0].is_applied);

        host.delete_modpack("pack".to_string()).await.unwrap();

        assert!(mods_path.join("loose.jar").exists());
        assert!(!modpack_path(&mc_folder, "pack").exists());
    }

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn renaming_a_modpack_follows_it_in_every_prism_instance() {
        let folders = Folders::new();
        let host = folders.host();
        let instance = folders.write_instance("alpha", "Alpha");
        folders.use_prism(true);
        host.apply_modpack_to_prism_instance("pack".to_string(), "alpha".to_string())
            .await
            .unwrap();
        folders.use_prism(false);

        host.update_modpack("pack".to_string(), Some("renamed".to_string()), None, None)
            .await
            .unwrap();

        let mods_path = instance.join("minecraft").join("mods");
        assert_eq!(
            mods_path.read_link().unwrap(),
            modpack_path(&folders.mc_folder, "renamed")
        );
        folders.use_prism(true);
        assert_eq!(
            host.get_prism_instances().unwrap()[0]
                .applied_modpack
                .as_deref(),
            Some("renamed")
        );
    }

    #[tokio::test]
    async fn modpack_lifecycle_link_maintenance_is_a_no_op_without_prism() {
        let folders = Folders::new();
        let host = folders.host();
        std::fs::remove_dir_all(&folders.prism_dir).unwrap();

        host.update_modpack("pack".to_string(), Some("renamed".to_string()), None, None)
            .await
            .unwrap();
        host.delete_modpack("renamed".to_string()).await.unwrap();

        assert!(!modpack_path(&folders.mc_folder, "renamed").exists());
    }
}
