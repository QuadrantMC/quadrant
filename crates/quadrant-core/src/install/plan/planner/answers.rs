//! Asking the providers for what files need, and what they said.

use std::{collections::HashMap, ops::Range};

use super::{Held, Planner, Wanted, reason_of};
use crate::{
    Error, Result,
    error::{ErrorCode, is_temporary},
    install::{
        ProjectRef,
        choose::{Chosen, newest_of_either, wants_prereleases},
        plan::PlannedFile,
    },
    ports::SettingsStore,
    providers::{FileTarget, Project, Provider},
};

/// What the providers said about what files need, so that it can be kept when
/// only the rest is asked for again.
#[derive(Clone, Default)]
pub(in crate::install) struct Answers {
    /// The projects the files name, `None` for one that isn't there.
    pub(super) projects: HashMap<(Provider, String), Option<Project>>,
    /// The file for each that is needed, by the file that was named for it, or
    /// why there is none.
    pub(super) files: HashMap<Needed, Result<(Project, Chosen), String>>,
}

type Needed = (Provider, String, Option<String>);

impl Wanted {
    pub fn key(&self) -> Needed {
        let Self {
            details, file_id, ..
        } = self;
        (self.provider, details.id.clone(), file_id.clone())
    }
}

impl Planner<'_> {
    /// The file for what is needed, or why there is none. An error is one that
    /// may go away.
    pub(super) async fn answer_for(
        &self,
        wanted: &Wanted,
        settings: &impl SettingsStore,
    ) -> Result<Result<(Project, Chosen), String>> {
        if let Some(known) = self.answers.files.get(&wanted.key()) {
            return Ok(known.clone());
        }
        let chosen = self
            .patience
            .ask(|| self.choose_needed(wanted, settings))
            .await;
        match chosen {
            Ok(chosen) => Ok(Ok(chosen)),
            Err(error) if is_temporary(&error) => Err(error),
            Err(error) => Ok(Err(reason_of(error))),
        }
    }

    /// Reads the records of everything the files in `level` name.
    pub(super) async fn look_up(&mut self, level: Range<usize>) -> Result<(), Held> {
        let mut ids: HashMap<Provider, Vec<String>> = HashMap::new();
        for file in &self.plan.files[level.clone()] {
            let provider = file.chosen.project.provider;
            for dependency in file.follows() {
                let id = &dependency.project_id;
                let ids = ids.entry(provider).or_default();
                let key = (provider, id.clone());
                if !ids.contains(id) && !self.answers.projects.contains_key(&key) {
                    ids.push(id.clone());
                }
            }
        }
        for (provider, ids) in ids {
            let projects = self.patience.ask(|| provider.projects(&ids)).await;
            let projects = match projects {
                Ok(projects) => projects,
                Err(error) => {
                    let files = self.plan.files[level.clone()].iter();
                    let names_one = |file: &&PlannedFile| {
                        file.chosen.project.provider == provider
                            && file.follows().iter().any(|it| ids.contains(&it.project_id))
                    };
                    let waiting = files.filter(names_one);
                    let mods = waiting.map(|file| file.details.name.clone()).collect();
                    self.hold(Held { mods, error })?;
                    continue;
                }
            };
            let known = &mut self.answers.projects;
            known.extend(ids.into_iter().map(|id| ((provider, id), None)));
            let projects = projects.into_iter();
            known.extend(projects.map(|it| ((provider, it.id.clone()), Some(it))));
        }
        Ok(())
    }

    /// The file for something that is needed: the one that was named, if it is
    /// for this version and loader, or the newest, from the same provider if
    /// that has one.
    async fn choose_needed(
        &self,
        wanted: &Wanted,
        settings: &impl SettingsStore,
    ) -> Result<(Project, Chosen)> {
        let details = &wanted.details;
        let provider = wanted.provider;
        let target = FileTarget {
            mod_type: details.mod_type,
            ..self.target.clone()
        };
        let project = ProjectRef {
            provider,
            id: details.id.clone(),
        };
        if let Some(file_id) = &wanted.file_id {
            match provider.release(&project.id, file_id).await {
                Ok(release) if release.fits(&target) && !release.file.is_barred() => {
                    return Ok((details.clone(), Chosen::new(project, release)));
                }
                Ok(_) => {}
                Err(error) if is_temporary(&error) => return Err(error),
                Err(error) => log::info!("{} has no file {file_id}: {error:#}", details.name),
            }
        }
        let target = FileTarget {
            prereleases: wants_prereleases(&project, Some(details), None, settings)?,
            ..target
        };
        let others = self.enabled.iter().filter(|it| **it != provider);
        let order: Vec<_> = [provider].into_iter().chain(others.copied()).collect();
        let newest = newest_of_either(&project, details, &target, &order).await;
        let (found, release) = match (newest, self.also) {
            (Err(error), Some(loader)) if is_no_version(&error) || is_temporary(&error) => {
                let target = FileTarget { loader, ..target };
                let newest = newest_of_either(&project, details, &target, &order).await;
                match newest {
                    // Somebody who didn't answer before may have one.
                    Err(other) if !is_temporary(&other) => return Err(error),
                    newest => newest?,
                }
            }
            (newest, _) => newest?,
        };
        let details = if found == project {
            details.clone()
        } else {
            found.provider.project(&found.id).await?
        };
        Ok((details, Chosen::new(found, release)))
    }
}

fn is_no_version(error: &Error) -> bool {
    ErrorCode::classify(error) == Some(ErrorCode::NoVersion)
}
