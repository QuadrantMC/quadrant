//! Whether there is a file for the target of one thing in a modpack.

use std::collections::HashSet;

use super::{Fate, MoveTarget, ProjectRef, Why};
use crate::{
    Result,
    error::is_not_found,
    install::choose::Chosen,
    install::patience::Patience,
    models::{InstalledMod, ModLoader, ModSource, ModType},
    providers::{FileTarget, Project, Provider, Release, pick},
    rules::RulesFile,
};

type Found = (Fate, Option<(Project, Chosen)>);

/// What one provider has of a project.
enum Has {
    File {
        release: Box<Release>,
        is_first: bool,
    },
    /// Its author bars other apps from it.
    Barred,
    Nothing,
}

/// Looks for the files of one pack.
pub(super) struct Search<'a> {
    target: &'a MoveTarget,
    rules: RulesFile,
    /// Whether the settings let betas and alphas count like releases.
    prereleases: bool,
    enabled: Vec<Provider>,
    patience: Patience,
    /// The ids of the projects that say themselves that they have nothing.
    without: HashSet<String>,
}

impl<'a> Search<'a> {
    /// Asks first, for all at once, which of `mods` need no look.
    pub async fn start(
        target: &'a MoveTarget,
        mods: impl Iterator<Item = &InstalledMod>,
        rules: RulesFile,
        prereleases: bool,
        enabled: Vec<Provider>,
        patience: Patience,
    ) -> Self {
        let ids: Vec<_> = mods
            .filter(|entry| entry.source == ModSource::Modrinth)
            .map(|entry| entry.id.clone())
            .collect();
        let loaders = target.loaders();
        let ask = || Provider::Modrinth.without_files_for(&ids, &target.minecraft, &loaders);
        let without = patience.ask(ask).await.unwrap_or_else(|error| {
            log::info!("Each mod has to be asked for: {error:#}");
            HashSet::new()
        });
        Self {
            target,
            rules,
            prereleases,
            enabled,
            patience,
            without,
        }
    }

    pub async fn find(&self, entry: &InstalledMod) -> Found {
        let unknown = |why| (Fate::Unknown { why }, None);
        let own = match (&entry.source, entry.source.provider()) {
            (ModSource::Online, _) => return unknown(Why::Link),
            (ModSource::Quadrant, _) => return unknown(Why::Upload),
            (_, Ok(own)) => own,
            (_, Err(_)) => return unknown(Why::NoCurseForge),
        };
        let failed = |error: anyhow::Error| {
            log::warn!("Can't tell what there is of {}: {error:#}", entry.id);
            unknown(Why::Failed)
        };
        let project = ProjectRef {
            provider: own,
            id: entry.id.clone(),
        };
        let mut details = Project::from(entry);
        let here = match self.look(&project, entry, Some(entry)).await {
            Ok(here) => here,
            Err(error) => return failed(error),
        };
        if let Has::File { release, is_first } = here {
            let version = release.listed.version.clone();
            let fate = if is_first {
                Fate::Prerelease {
                    version,
                    release_type: release.listed.release_type,
                }
            } else {
                Fate::Ready { version }
            };
            return (fate, Some((details, Chosen::new(project, *release))));
        }

        let nothing = match here {
            Has::Barred => unknown(Why::Barred),
            _ => (Fate::NotYet, None),
        };
        let other = self.enabled.iter().find(|it| **it != own);
        let Some(other) = other.copied() else {
            return nothing;
        };
        // One that was never looked up has nothing to go by there.
        if entry.name.is_empty() {
            details = match self.patience.ask(|| own.project(&entry.id)).await {
                Ok(details) => details,
                Err(error) if is_not_found(&error) => return unknown(Why::Nameless),
                Err(error) => return failed(error),
            };
        }
        match self.look_elsewhere(other, &details, entry).await {
            Ok(Some((twin, Has::File { release, .. }))) => {
                let fate = Fate::Elsewhere {
                    provider: other,
                    name: twin.name.clone(),
                    version: release.listed.version.clone(),
                    release_type: release.listed.release_type,
                };
                let project = ProjectRef {
                    provider: other,
                    id: twin.id.clone(),
                };
                (fate, Some((twin, Chosen::new(project, *release))))
            }
            Ok(Some((_, Has::Barred))) => unknown(Why::Barred),
            Ok(_) => nothing,
            Err(error) => failed(error),
        }
    }

    async fn look_elsewhere(
        &self,
        provider: Provider,
        details: &Project,
        entry: &InstalledMod,
    ) -> Result<Option<(Project, Has)>> {
        let twin = self.patience.ask(|| provider.twin_of(details)).await?;
        let Some(twin) = twin else {
            return Ok(None);
        };
        let project = ProjectRef {
            provider,
            id: twin.id.clone(),
        };
        let has = self.look(&project, entry, None).await?;
        Ok(Some((twin, has)))
    }

    /// The file of `project` for the target. `entry` is what the pack has of it,
    /// and `now` the same if that is from this provider.
    async fn look(
        &self,
        project: &ProjectRef,
        entry: &InstalledMod,
        now: Option<&InstalledMod>,
    ) -> Result<Has> {
        if project.provider == Provider::Modrinth && self.without.contains(&project.id) {
            return Ok(Has::Nothing);
        }
        let rules = self.rules.of(&entry.source, &entry.id);
        let locked = now.filter(|_| rules.locked);
        let mod_type = entry.content_type();
        let mut is_barred = false;
        for loader in self.loaders(project.provider, mod_type) {
            let for_releases = FileTarget {
                minecraft: Some(self.target.minecraft.clone()),
                loader,
                mod_type,
                prereleases: false,
            };
            let ask = || project.provider.releases_for(&project.id, &for_releases);
            let releases = match self.patience.ask(ask).await {
                Ok(releases) => releases,
                Err(error) if is_not_found(&error) => return Ok(Has::Nothing),
                Err(error) => return Err(error),
            };
            let mut fitting = releases.iter().filter(|it| it.fits(&for_releases));
            let has_release = fitting.clone().any(|it| !it.is_prerelease());
            let kept = locked.and_then(|entry| {
                fitting.find(|it| it.is_file_of(project.provider, entry) && !it.file.is_barred())
            });
            let target = FileTarget {
                prereleases: rules.prereleases.allows(self.prereleases),
                ..for_releases.clone()
            };
            let Some(release) = kept.cloned().or_else(|| pick(releases, &target)) else {
                continue;
            };
            if release.file.is_barred() {
                is_barred = true;
                continue;
            }
            let is_first = release.is_prerelease() && !has_release;
            return Ok(Has::File {
                release: Box::new(release),
                is_first,
            });
        }
        Ok(match is_barred {
            true => Has::Barred,
            false => Has::Nothing,
        })
    }

    /// What to ask `provider` for, one after the other.
    fn loaders(&self, provider: Provider, mod_type: ModType) -> Vec<ModLoader> {
        let mut loaders = self.target.loaders();
        if mod_type != ModType::Mod {
            loaders.truncate(1);
            return loaders;
        }
        loaders.retain(|loader| *loader == ModLoader::Unknown || provider.supports(*loader));
        loaders
    }
}
