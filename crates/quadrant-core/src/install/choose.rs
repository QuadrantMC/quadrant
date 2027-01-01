//! Which file of a project an install gets, and from which provider.

use super::{FileChoice, ProjectRef};
use crate::{
    Result,
    error::{ErrorCode, is_temporary},
    models::{InstalledMod, ModSource, ModType, UniversalModFile},
    pack_dir::PackDir,
    ports::SettingsStore,
    providers::{FileDependency, FileTarget, Project, ProjectFile, Provider, Release},
    settings,
    twins::enabled_providers,
};

/// The file to install.
#[derive(Clone)]
pub(super) struct Chosen {
    /// Of the provider that has the file, which may not be the one asked for.
    pub project: ProjectRef,
    pub file: UniversalModFile,
    /// What the provider says about it. An update that was found earlier comes
    /// without.
    pub listed: Option<ProjectFile>,
    pub dependencies: Vec<FileDependency>,
    /// Whether it takes the place of a file that was there, so that it isn't
    /// counted as installed again.
    pub is_update: bool,
}

impl Chosen {
    pub fn new(project: ProjectRef, release: Release) -> Self {
        Self {
            project,
            file: release.file,
            listed: Some(release.listed),
            dependencies: release.dependencies,
            is_update: false,
        }
    }
}

/// The file `choice` means, for `pack` or, without one, for a game's folder.
pub(super) async fn choose(
    project: &ProjectRef,
    choice: FileChoice,
    mod_type: ModType,
    pack: Option<&PackDir>,
    settings: &impl SettingsStore,
) -> Result<Chosen> {
    match choice {
        FileChoice::Newest {
            minecraft,
            loader,
            record,
        } => {
            let target = FileTarget {
                minecraft: Some(minecraft),
                loader,
                mod_type,
                prereleases: wants_prereleases(project, record.as_deref(), pack, settings)?,
            };
            let (project, release) = match record {
                Some(record) => {
                    let enabled = enabled_providers(&settings.entries()?);
                    newest_of_either(project, &record, &target, &enabled).await?
                }
                None => (project.clone(), newest_of(project, &target).await?),
            };
            Ok(Chosen::new(project, release))
        }
        FileChoice::Exact(file_id) => {
            let release = project.provider.release(&project.id, &file_id).await?;
            Ok(Chosen::new(project.clone(), release))
        }
        FileChoice::Resolved(file) => Ok(Chosen {
            project: project.clone(),
            file,
            listed: None,
            dependencies: Vec::new(),
            is_update: true,
        }),
    }
}

/// Whether prereleases of the project count: what was decided about the mod in
/// this pack, or else the setting.
pub(super) fn wants_prereleases(
    project: &ProjectRef,
    record: Option<&Project>,
    pack: Option<&PackDir>,
    settings: &impl SettingsStore,
) -> Result<bool> {
    let setting = settings.get(&settings::MOD_PRERELEASES)?;
    let Some(pack) = pack else {
        return Ok(setting);
    };
    let mods = pack.manifest_or_empty()?.mods;
    let source = ModSource::from(project.provider);
    let is_it = |entry: &&InstalledMod| entry.id == project.id && entry.source == source;
    let entry = mods
        .iter()
        .find(is_it)
        .or_else(|| record?.installed_in(&mods));
    Ok(entry.map_or(setting, |entry| {
        pack.rules_of(entry).prereleases.allows(setting)
    }))
}

/// The newest file of `project` that can be installed.
pub(super) async fn newest_of(project: &ProjectRef, target: &FileTarget) -> Result<Release> {
    let newest = project.provider.newest(&project.id, target).await?;
    if newest.file.is_barred() {
        return Err(ErrorCode::ThirdPartyDownloadDisabled.into());
    }
    Ok(newest)
}

/// The newest file of `project`, whose record is `record`, or of the same mod
/// on the other provider: from the first of `enabled`, or the other when that
/// has none. When neither has one, the error is `project`'s, unless the other
/// provider only couldn't say: then it may have one, and the error is its own.
pub(super) async fn newest_of_either(
    project: &ProjectRef,
    record: &Project,
    target: &FileTarget,
    enabled: &[Provider],
) -> Result<(ProjectRef, Release)> {
    let Some(other) = enabled.iter().find(|it| **it != project.provider) else {
        return Ok((project.clone(), newest_of(project, target).await?));
    };
    let asked_first = match enabled.first() == Some(other) {
        true => Some(newest_of_twin(*other, record, target).await),
        false => None,
    };
    if let Some(Ok(Some(found))) = asked_first {
        return Ok(found);
    }
    let error = match newest_of(project, target).await {
        Ok(release) => return Ok((project.clone(), release)),
        Err(error) => error,
    };
    let twin = match asked_first {
        Some(answer) => answer,
        None => {
            log::info!("Nothing to install from {project:?}: {error:#}");
            newest_of_twin(*other, record, target).await
        }
    };
    match twin {
        Ok(Some(found)) => Ok(found),
        Ok(None) => Err(error),
        Err(unsure) if is_temporary(&unsure) => Err(unsure),
        Err(other) => {
            log::info!("Nothing to install from the other provider: {other:#}");
            Err(error)
        }
    }
}

/// `None` if `provider` doesn't have the mod.
async fn newest_of_twin(
    provider: Provider,
    record: &Project,
    target: &FileTarget,
) -> Result<Option<(ProjectRef, Release)>> {
    let Some(twin) = provider.twin_of(record).await? else {
        return Ok(None);
    };
    let twin = ProjectRef {
        provider,
        id: twin.id,
    };
    let release = newest_of(&twin, target).await?;
    Ok(Some((twin, release)))
}
