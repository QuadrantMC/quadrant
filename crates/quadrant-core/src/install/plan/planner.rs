//! Following what files need from one to the next.

use std::{collections::HashMap, ops::Range};

use futures::{StreamExt as _, stream};

use super::{
    super::{
        ProjectRef,
        choose::{Chosen, newest_of_either, wants_prereleases},
    },
    Clash, InstallPlan, LOOKUPS_AT_ONCE, PlannedFile, Unavailable,
};
use crate::{
    Error, Result,
    error::{ErrorCode, is_temporary, user_facing},
    models::{InstalledMod, ModLoader},
    modpacks::{
        items::PackItem,
        needs::{PackNeeds, RelatedMod},
    },
    on_off::entry_file,
    pack_dir::PackDir,
    ports::SettingsStore,
    providers::{DependencyKind, FileDependency, FileTarget, Project, Provider},
    twins::enabled_providers,
};

/// More than any mod needs. Files that name each other without end stop here.
const MAX_FILES: usize = 100;

pub(super) struct Planner<'a> {
    pack: &'a PackDir,
    target: FileTarget,
    /// The loader of files that run too, where there is none for the target's.
    pub also: Option<ModLoader>,
    mods: Vec<InstalledMod>,
    /// What the jars of the pack bring, nothing unless it is read.
    pub needs: PackNeeds,
    enabled: Vec<Provider>,
    /// The projects the files name.
    known: HashMap<(Provider, String), Project>,
    plan: InstallPlan,
}

/// Something that can't be had, and the names of the mods that wait for it.
pub(super) struct Held {
    pub mods: Vec<String>,
    pub error: Error,
}

/// A project that is needed and gets a file.
struct Wanted {
    details: Project,
    file_id: Option<String>,
    needed_by: Vec<String>,
}

impl<'a> Planner<'a> {
    pub fn new(
        pack: &'a PackDir,
        mods: Vec<InstalledMod>,
        target: FileTarget,
        asked: Vec<PlannedFile>,
        settings: &impl SettingsStore,
    ) -> Result<Self> {
        Ok(Self {
            pack,
            target,
            also: None,
            mods,
            needs: PackNeeds::default(),
            enabled: enabled_providers(&settings.entries()?),
            known: HashMap::new(),
            plan: InstallPlan {
                files: asked,
                ..InstallPlan::default()
            },
        })
    }

    pub fn files(&self) -> &[PlannedFile] {
        &self.plan.files
    }

    /// Adds what the files need, and what those need, to the end. Stops at what
    /// can't be asked for now.
    pub async fn follow_all(&mut self, settings: &impl SettingsStore) -> Result<(), Held> {
        let mut done = 0;
        while done < self.plan.files.len() {
            let level = done..self.plan.files.len();
            done = level.end;
            self.follow(level, settings).await?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> InstallPlan {
        self.look_for_clashes();
        self.turn_on_what_is_off();
        let files = &self.plan.files;
        self.plan
            .optional
            .retain(|project| !files.iter().any(|file| is_same(&file.details, project)));
        self.plan
    }

    /// Adds what the files in `level` need.
    async fn follow(
        &mut self,
        level: Range<usize>,
        settings: &impl SettingsStore,
    ) -> Result<(), Held> {
        self.look_up(level.clone()).await?;
        let mut wanted: Vec<Wanted> = Vec::new();
        for place in level {
            let file = &self.plan.files[place];
            let name = file.details.name.clone();
            let provider = file.chosen.project.provider;
            for dependency in file.follows().to_vec() {
                let project = self
                    .known
                    .get(&(provider, dependency.project_id.clone()))
                    .cloned();
                match (dependency.kind, project) {
                    // A data pack or a modpack.
                    (kind, Some(project)) if !project.mod_type.is_in_modpacks() => {
                        if kind == DependencyKind::Required {
                            let error = ErrorCode::UnsupportedDownload.into();
                            self.miss(project.name, project.url, vec![name.clone()], error);
                        }
                    }
                    (DependencyKind::Required, Some(project)) => {
                        self.need(project, dependency.file_id, &name, &mut wanted);
                    }
                    (DependencyKind::Required, None) => self.miss(
                        dependency.project_id.clone(),
                        String::new(),
                        vec![name.clone()],
                        ErrorCode::NotFound.into(),
                    ),
                    (DependencyKind::Optional, Some(project)) => self.offer(project),
                    _ => {}
                }
            }
        }

        let lookups: Vec<_> = wanted
            .iter()
            .map(|wanted| self.choose_needed(wanted, settings))
            .collect();
        let chosen: Vec<_> = stream::iter(lookups)
            .buffered(LOOKUPS_AT_ONCE)
            .collect()
            .await;
        for (wanted, chosen) in wanted.into_iter().zip(chosen) {
            match chosen {
                Ok(_) if self.plan.came_along().count() >= MAX_FILES => {
                    log::warn!("Left {} out of an endless install", wanted.details.name);
                }
                Ok((details, chosen)) => self.plan.files.push(PlannedFile {
                    mod_type: details.mod_type,
                    details,
                    listed: chosen.listed.clone(),
                    needed_by: wanted.needed_by,
                    progress_id: chosen.project.id.clone(),
                    chosen,
                    is_off: false,
                    is_new: true,
                }),
                Err(error) if is_temporary(&error) => {
                    let mods = wanted.needed_by;
                    return Err(Held { mods, error });
                }
                Err(error) => {
                    let Project { name, url, .. } = wanted.details;
                    self.miss(name, url, wanted.needed_by, error);
                }
            }
        }
        Ok(())
    }

    /// Reads the records of everything the files in `level` name.
    async fn look_up(&mut self, level: Range<usize>) -> Result<(), Held> {
        let mut ids: HashMap<Provider, Vec<String>> = HashMap::new();
        for file in &self.plan.files[level.clone()] {
            let provider = file.chosen.project.provider;
            for dependency in file.follows() {
                let id = &dependency.project_id;
                let ids = ids.entry(provider).or_default();
                if !ids.contains(id) && !self.known.contains_key(&(provider, id.clone())) {
                    ids.push(id.clone());
                }
            }
        }
        for (provider, ids) in ids {
            let projects = provider.projects(&ids).await.map_err(|error| {
                let files = self.plan.files[level.clone()].iter();
                let waiting = files.filter(|file| {
                    file.chosen.project.provider == provider && !file.follows().is_empty()
                });
                let mods = waiting.map(|file| file.details.name.clone()).collect();
                Held { mods, error }
            })?;
            let projects = projects.into_iter();
            self.known
                .extend(projects.map(|project| ((provider, project.id.clone()), project)));
        }
        Ok(())
    }

    /// Notes that `project` is needed, by a mod called `by`.
    fn need(
        &mut self,
        project: Project,
        file_id: Option<String>,
        by: &str,
        wanted: &mut Vec<Wanted>,
    ) {
        let note = |needed_by: &mut Vec<String>| {
            if !needed_by.iter().any(|name| name == by) {
                needed_by.push(by.to_string());
            }
        };
        if let Some(planned) = self.planned(&project) {
            let planned = &mut self.plan.files[planned];
            // What was asked for didn't come along.
            if !planned.needed_by.is_empty() {
                note(&mut planned.needed_by);
            }
            if !planned.is_off {
                return;
            }
        }
        if let Some(entry) = project.installed_in(&self.mods) {
            let is_off = entry_file(&self.pack.path(), entry).is_some_and(|file| !file.is_on);
            if is_off {
                let item = PackItem::of(entry);
                let name = entry.display_name().to_string();
                let mut off = self.plan.turned_on.iter_mut();
                match off.find(|related| related.item == item) {
                    Some(related) => note(&mut related.because_of),
                    None => self.plan.turned_on.push(RelatedMod {
                        item,
                        name,
                        because_of: vec![by.to_string()],
                    }),
                }
            }
            self.has(project);
        } else if self.is_brought(&project) {
            self.has(project);
        } else if let Some(known) = wanted.iter_mut().find(|it| is_same(&it.details, &project)) {
            note(&mut known.needed_by);
        } else {
            wanted.push(Wanted {
                details: project,
                file_id,
                needed_by: vec![by.to_string()],
            });
        }
    }

    /// Whether a jar brings it that is there after the install, so none that a
    /// planned file takes the place of.
    fn is_brought(&self, project: &Project) -> bool {
        let is_replaced = |entry: &&InstalledMod| {
            self.plan.files.iter().any(|file| {
                let it = &file.details;
                entry.is_mod(&it.id, &it.source, &it.slug, file.mod_type)
            })
        };
        let replaced = self.mods.iter().filter(is_replaced);
        let replaced: Vec<_> = replaced.map(PackItem::of).collect();
        self.needs.is_brought(&project.slug, &replaced)
    }

    fn has(&mut self, project: Project) {
        if !self.plan.present.iter().any(|it| is_same(it, &project)) {
            self.plan.present.push(project);
        }
    }

    fn offer(&mut self, project: Project) {
        let is_known = project.installed_in(&self.mods).is_some()
            || self.is_brought(&project)
            || self.plan.optional.iter().any(|it| is_same(it, &project));
        if !is_known && project.distributable {
            self.plan.optional.push(project);
        }
    }

    fn miss(&mut self, name: String, url: String, needed_by: Vec<String>, error: Error) {
        self.plan.missing.push(Unavailable {
            name,
            url,
            needed_by,
            reason: format!("{:#}", user_facing(error)),
        });
    }

    fn planned(&self, project: &Project) -> Option<usize> {
        let mut files = self.plan.files.iter();
        files.position(|file| is_same(&file.details, project))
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
        let provider = details.source.provider()?;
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
            (Err(error), Some(loader)) if is_no_version(&error) => {
                let target = FileTarget { loader, ..target };
                newest_of_either(&project, details, &target, &order).await?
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

    fn look_for_clashes(&mut self) {
        let mut clashes = Vec::new();
        for file in &self.plan.files {
            let provider = file.chosen.project.provider;
            let name = &file.details.name;
            for dependency in file.follows() {
                let Some(project) = self
                    .known
                    .get(&(provider, dependency.project_id.clone()))
                    .filter(|_| dependency.kind == DependencyKind::Incompatible)
                else {
                    continue;
                };
                // Sometimes only one file of the other is meant.
                let is_meant = |id: Option<&str>| {
                    dependency.file_id.is_none() || dependency.file_id.as_deref() == id
                };
                let with = match self.planned(project) {
                    Some(planned) => {
                        let planned = &self.plan.files[planned];
                        let id = planned.listed.as_ref().map(|listed| listed.id.as_str());
                        (is_meant(id) && !planned.is_off).then(|| planned.details.name.clone())
                    }
                    None => project
                        .installed_in(&self.mods)
                        .filter(|entry| {
                            let site = entry.source.site();
                            let id = site.and_then(|site| site.file_id_in(&entry.download_url));
                            let file = entry_file(&self.pack.path(), entry);
                            is_meant(id.as_deref()) && file.is_some_and(|file| file.is_on)
                        })
                        .map(|entry| entry.display_name().to_string()),
                };
                clashes.extend(with.map(|with| Clash {
                    name: name.clone(),
                    with,
                }));
            }
        }
        self.plan.clashes = clashes;
    }

    fn turn_on_what_is_off(&mut self) {
        let off: Vec<_> = self
            .plan
            .turned_on
            .iter()
            .map(|related| related.item.clone())
            .collect();
        for related in self.needs.lacking(&off).off {
            if !off.contains(&related.item) {
                self.plan.turned_on.push(related);
            }
        }
    }
}

impl PlannedFile {
    fn follows(&self) -> &[FileDependency] {
        if self.is_off {
            &[]
        } else {
            &self.chosen.dependencies
        }
    }
}

fn is_no_version(error: &Error) -> bool {
    ErrorCode::classify(error) == Some(ErrorCode::NoVersion)
}

fn is_same(one: &Project, other: &Project) -> bool {
    one.source == other.source && one.id == other.id || one.is_twin_of(other)
}
