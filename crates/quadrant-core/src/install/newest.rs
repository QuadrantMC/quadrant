//! The newest file of a mod, from whichever provider it is to come from.

use super::ProjectRef;
use crate::{
    Result,
    error::ErrorCode,
    models::{ModLoader, ModType, UniversalModFile},
    providers::{Project, Provider},
};

/// What the file has to be for.
pub(super) struct Wanted {
    pub minecraft: String,
    pub loader: ModLoader,
    pub mod_type: ModType,
}

impl Wanted {
    /// The newest file of `project` that can be installed.
    pub async fn of(&self, project: &ProjectRef) -> Result<UniversalModFile> {
        let ProjectRef { provider, id } = project;
        let file = provider
            .latest_file(id, self.minecraft.clone(), self.loader, self.mod_type)
            .await?
            .ok_or(ErrorCode::NoVersion)?;
        if file.is_barred() {
            return Err(ErrorCode::ThirdPartyDownloadDisabled.into());
        }
        Ok(file)
    }

    /// The newest file of `project`, whose record is `record`, or of the same mod
    /// on the other provider: from the first of `enabled`, or the other when
    /// that has none. When neither has one, the error is `project`'s.
    pub async fn of_either(
        &self,
        project: &ProjectRef,
        record: &Project,
        enabled: &[Provider],
    ) -> Result<(ProjectRef, UniversalModFile)> {
        let Some(other) = enabled.iter().find(|it| **it != project.provider) else {
            return Ok((project.clone(), self.of(project).await?));
        };
        let prefers_other = enabled.first() == Some(other);
        if prefers_other && let Some(found) = self.of_twin(*other, record).await {
            return Ok(found);
        }
        match self.of(project).await {
            Ok(file) => Ok((project.clone(), file)),
            Err(error) if prefers_other => Err(error),
            Err(error) => {
                log::info!("Nothing to install from {project:?}: {error:#}");
                self.of_twin(*other, record).await.ok_or(error)
            }
        }
    }

    async fn of_twin(
        &self,
        provider: Provider,
        record: &Project,
    ) -> Option<(ProjectRef, UniversalModFile)> {
        let found = async {
            let Some(twin) = provider.twin_of(record).await? else {
                return Ok(None);
            };
            let twin = ProjectRef {
                provider,
                id: twin.id,
            };
            let file = self.of(&twin).await?;
            Ok(Some((twin, file)))
        };
        found.await.unwrap_or_else(|error: anyhow::Error| {
            log::info!("Nothing to install from {provider:?}: {error:#}");
            None
        })
    }
}
