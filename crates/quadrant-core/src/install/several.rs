//! Adding several projects to a modpack at once, when not all of them may
//! exist for it.

use serde::Serialize;

use super::{
    FileChoice, ProjectRef,
    plan::{FailedUpdate, InstallPlan, Wish, plan_what_exists},
};
use crate::{
    Result, error::ErrorCode, pack_dir::PackDir, ports::SettingsStore, providers::Project,
};

/// What comes of adding them.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeveralPlan {
    /// Those the modpack has already, from either provider. They stay as they
    /// are.
    pub present: Vec<Project>,
    /// Those without a file for the modpack's version and loader, or whose
    /// author bars other apps from it.
    pub unavailable: Vec<FailedUpdate>,
    /// What the others bring.
    pub plan: InstallPlan,
    /// The others, for [`install_with_needed`](super::plan::install_with_needed).
    #[serde(skip)]
    pub wishes: Vec<Wish>,
}

/// Finds out which of `projects` can be added to `pack`, in its version and for
/// its loader. An error when a provider can't say.
pub async fn plan_several(
    projects: Vec<Project>,
    pack: &PackDir,
    settings: &impl SettingsStore,
) -> Result<SeveralPlan> {
    let manifest = pack.manifest_or_empty()?;
    let (present, new): (Vec<_>, Vec<_>) = projects
        .into_iter()
        .partition(|project| project.installed_in(&manifest.mods).is_some());
    let mut unavailable = Vec::new();
    let mut wishes: Vec<Wish> = Vec::new();
    for project in new {
        let provider = match project.source.provider() {
            Ok(provider) if project.mod_type.is_in_modpacks() => provider,
            other => {
                let code = other.err().unwrap_or(ErrorCode::UnsupportedDownload);
                unavailable.push(FailedUpdate {
                    id: project.id,
                    name: project.name,
                    reason: code.key().to_string(),
                });
                continue;
            }
        };
        let project_ref = ProjectRef {
            provider,
            id: project.id.clone(),
        };
        if wishes.iter().any(|wish| wish.project == project_ref) {
            continue;
        }
        wishes.push(Wish {
            project: project_ref,
            file: FileChoice::Newest {
                minecraft: manifest.version.clone(),
                loader: manifest.mod_loader,
                record: Some(Box::new(project)),
            },
        });
    }
    let mut plan = plan_what_exists(&wishes, pack, settings).await?;
    let failed = std::mem::take(&mut plan.failed);
    wishes.retain(|wish| !failed.iter().any(|it| it.id == wish.project.id));
    unavailable.extend(failed);
    Ok(SeveralPlan {
        present,
        unavailable,
        plan,
        wishes,
    })
}
