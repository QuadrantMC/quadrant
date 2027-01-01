//! What the host does with single mods: installing them and uploading those no
//! provider has.

use quadrant_core::{
    Result,
    account::mod_uploads::UploadOutcome,
    install::{FileChoice, ProjectRef, install},
    models::{InstalledMod, ModType},
    modpacks::edit::{delete_mod, register_mod},
    providers::{IdentifiedMod, Project, Provider},
    settings,
    twins::{enabled_providers, find_twin},
    unknown_mods::{UnknownModFiles, identify_modpack, list_unknown_mods},
};

use crate::QuadrantHost;

impl QuadrantHost {
    /// Installs one of a project's files into `modpack`, or a resource pack or
    /// shader to `content_location` if there is one, and into the Minecraft
    /// folder if there is neither.
    pub async fn install(
        &self,
        project: &ProjectRef,
        file: FileChoice,
        mod_type: ModType,
        modpack: Option<&str>,
        content_location: Option<&str>,
    ) -> Result<()> {
        let inner = &self.inner;
        let target = inner
            .content
            .install_target(mod_type, modpack, content_location)?;
        let changed = target.modpack().map(str::to_string);
        // A file that takes the place of another one.
        if let (FileChoice::Resolved(_), Some(modpack)) = (&file, &changed) {
            self.require_stopped(modpack)?;
        }
        if let Some(modpack) = &changed {
            self.finish_going_back(modpack).await?;
        }
        install(project, file, target, &inner.config_store, &inner.events).await?;
        if let Some(modpack) = changed {
            self.modpack_changed(&modpack).await;
        }
        Ok(())
    }

    /// The providers that are on in the settings, the preferred one first.
    pub fn enabled_providers(&self) -> Result<Vec<Provider>> {
        Ok(enabled_providers(&self.config_values()?))
    }

    /// The same mod on the other provider, if that is on and has it.
    pub async fn find_twin(&self, project: &Project) -> Result<Option<Project>> {
        find_twin(project, &self.enabled_providers()?).await
    }

    pub async fn register_mod(&self, mod_: InstalledMod, modpack: String) -> Result<()> {
        self.finish_going_back(&modpack).await?;
        register_mod(&self.get_minecraft_folder()?, &modpack, mod_).await?;
        self.modpack_changed(&modpack).await;
        Ok(())
    }

    pub async fn delete_mod(&self, modpack_name: String, mod_id: String) -> Result<()> {
        self.require_stopped(&modpack_name)?;
        self.finish_going_back(&modpack_name).await?;
        delete_mod(&self.get_minecraft_folder()?, &modpack_name, &mod_id)?;
        self.modpack_changed(&modpack_name).await;
        Ok(())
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
            | UploadOutcome::ReferencedExisting { .. } => self.modpack_changed(&modpack).await,
            UploadOutcome::ExistingCopyAvailable { .. }
            | UploadOutcome::Refused { .. }
            | UploadOutcome::AlreadyInPack { .. } => {}
        }
        Ok(outcome)
    }
}
