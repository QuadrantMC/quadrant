//! What the host does with single mods: installing them, looking for updates and
//! uploading those no provider has.

use quadrant_core::{
    Result,
    account::mod_uploads::{UnknownModFiles, UploadOutcome, list_unknown_mods},
    mc_mod::{
        IdentifiedMod, Mod, ModType, UniversalModFile, check_mod_updates, identify_modpack,
        install_mod, install_remote_file,
    },
    models::{InstalledMod, ModLoader, ModSource},
    modpacks::{delete_mod, register_mod},
    pack_dir::PackDir,
    settings,
};

use crate::QuadrantHost;

impl QuadrantHost {
    pub async fn install_mod(
        &self,
        id: String,
        minecraft_version: String,
        mod_loader: ModLoader,
        source: ModSource,
        modpack: Option<String>,
        mod_type: ModType,
        file_id: Option<String>,
        content_location: Option<String>,
    ) -> Result<()> {
        let install_roots = self.inner.content.install_roots(
            mod_type,
            modpack.as_deref(),
            content_location.as_deref(),
        )?;
        install_mod(
            &install_roots,
            &self.inner.config_store,
            &self.inner.events,
            id,
            minecraft_version,
            mod_loader,
            source,
            modpack.clone(),
            mod_type,
            file_id,
        )
        .await?;
        if let (ModType::Mod, Some(modpack)) = (mod_type, modpack) {
            self.inner.pushes.push_change(&modpack).await;
        }
        Ok(())
    }

    pub async fn install_remote_file(
        &self,
        file: UniversalModFile,
        mod_type: ModType,
        modpack: Option<String>,
        source: ModSource,
        id: String,
    ) -> Result<()> {
        let install_roots = self
            .inner
            .content
            .install_roots(mod_type, modpack.as_deref(), None)?;
        install_remote_file(
            &install_roots,
            &self.inner.events,
            file,
            mod_type,
            modpack.clone(),
            source,
            id,
        )
        .await?;
        if let (ModType::Mod, Some(modpack)) = (mod_type, modpack) {
            self.inner.pushes.push_change(&modpack).await;
        }
        Ok(())
    }

    pub async fn register_mod(&self, mod_: InstalledMod, modpack: String) -> Result<()> {
        register_mod(&self.get_minecraft_folder()?, &modpack, mod_).await?;
        self.inner.pushes.push_change(&modpack).await;
        Ok(())
    }

    pub async fn delete_mod(&self, modpack_name: String, mod_id: String) -> Result<()> {
        delete_mod(&self.get_minecraft_folder()?, &modpack_name, &mod_id)?;
        self.inner.pushes.push_change(&modpack_name).await;
        Ok(())
    }

    pub async fn check_mod_updates(
        &self,
        mod_to_update: Mod,
        minecraft_version: String,
        mod_loader: ModLoader,
        modpack_name: String,
    ) -> Result<Option<Mod>> {
        let manifest = PackDir::open(&self.get_minecraft_folder()?, &modpack_name)?.manifest()?;
        let installed = manifest
            .iter()
            .flat_map(|manifest| &manifest.mods)
            .find(|mod_| mod_.id == mod_to_update.id);
        let show_unupgradeable_mods = self.setting(&settings::SHOW_UNUPGRADEABLE_MODS)?;

        check_mod_updates(
            mod_to_update,
            minecraft_version,
            mod_loader,
            installed,
            show_unupgradeable_mods,
        )
        .await
    }

    pub async fn identify_modpack(&self, modpack: String) -> Result<Vec<IdentifiedMod>> {
        identify_modpack(
            &self.get_minecraft_folder()?,
            modpack,
            self.setting(&settings::CURSEFORGE)?,
            self.setting(&settings::MODRINTH)?,
        )
        .await
    }

    /// The pack's unknown jars, with what blocks their upload and the provider
    /// projects that publish them.
    pub async fn list_unknown_mods(&self, modpack: String) -> Result<UnknownModFiles> {
        list_unknown_mods(
            &self.get_minecraft_folder()?,
            &modpack,
            self.setting(&settings::CURSEFORGE)?,
            self.setting(&settings::MODRINTH)?,
        )
        .await
    }

    pub async fn upload_unknown_mod(
        &self,
        modpack: String,
        file_name: String,
        reference_existing: bool,
    ) -> Result<UploadOutcome> {
        let outcome = self
            .account()
            .upload_unknown_mod(
                &self.get_minecraft_folder()?,
                &modpack,
                &file_name,
                reference_existing,
            )
            .await?;
        match outcome {
            UploadOutcome::Uploaded { .. }
            | UploadOutcome::AlreadyOwned { .. }
            | UploadOutcome::ReferencedExisting { .. } => {
                self.inner.pushes.push_change(&modpack).await
            }
            UploadOutcome::ExistingCopyAvailable { .. }
            | UploadOutcome::Refused { .. }
            | UploadOutcome::AlreadyInPack { .. } => {}
        }
        Ok(outcome)
    }
}
