//! What the host does with single mods: installing them and uploading those no
//! provider has.

use quadrant_core::{
    Result,
    account::mod_uploads::{UnknownModFiles, UploadOutcome, list_unknown_mods},
    mc_mod::{
        FileChoice, IdentifiedMod, InstallTarget, ModType, ProjectRef, UniversalModFile,
        identify_modpack, install,
    },
    models::{InstalledMod, ModLoader, ModSource},
    modpacks::{delete_mod, register_mod},
    settings,
};

use crate::QuadrantHost;

impl QuadrantHost {
    /// Installs one of a project's files: a mod into `modpack`, a resource or
    /// shader pack to `content_location`, or else to wherever `modpack` is
    /// applied, or else into the Minecraft folder.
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
        let changed = match &target {
            InstallTarget::Pack(pack) => Some(pack.name().to_string()),
            InstallTarget::GameDirs { .. } => None,
        };
        install(project, file, target, &inner.config_store, &inner.events).await?;
        if let Some(modpack) = changed {
            inner.pushes.push_change(&modpack).await;
        }
        Ok(())
    }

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
        let provider = source.provider()?;
        let file = match file_id {
            Some(file_id) => FileChoice::Exact(file_id),
            None => FileChoice::Newest {
                minecraft: minecraft_version,
                loader: mod_loader,
            },
        };
        self.install(
            &ProjectRef { provider, id },
            file,
            mod_type,
            modpack.as_deref(),
            content_location.as_deref(),
        )
        .await
    }

    pub async fn install_remote_file(
        &self,
        file: UniversalModFile,
        mod_type: ModType,
        modpack: Option<String>,
        source: ModSource,
        id: String,
    ) -> Result<()> {
        let provider = source.provider()?;
        self.install(
            &ProjectRef { provider, id },
            FileChoice::Resolved(file),
            mod_type,
            modpack.as_deref(),
            None,
        )
        .await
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
