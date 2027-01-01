//! Following what files need from one to the next.

use std::ops::Range;

use futures::{StreamExt as _, stream};

use super::{super::patience::Patience, InstallPlan, LOOKUPS_AT_ONCE, PlannedFile, Unavailable};
use crate::{
    Error, Result,
    error::{ErrorCode, user_facing},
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

mod answers;
mod clashes;

pub(in crate::install) use answers::Answers;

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
    pub patience: Patience,
    /// Whether what can't be asked for now goes to `held` and the rest goes on.
    pub goes_on: bool,
    pub held: Vec<Held>,
    pub answers: Answers,
    /// How many files too many there are.
    pub beyond: usize,
    plan: InstallPlan,
}

/// Something that can't be had, and the names of the mods that wait for it.
pub(super) struct Held {
    pub mods: Vec<String>,
    pub error: Error,
}

/// A project that is needed and gets a file.
struct Wanted {
    provider: Provider,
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
            patience: Patience::none(),
            goes_on: false,
            held: Vec::new(),
            answers: Answers::default(),
            beyond: 0,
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
                let key = (provider, dependency.project_id.clone());
                // Nobody could be asked for it.
                let Some(project) = self.answers.projects.get(&key).cloned() else {
                    continue;
                };
                match (dependency.kind, project) {
                    // A data pack or a modpack.
                    (kind, Some(project)) if !project.mod_type.is_in_modpacks() => {
                        if kind == DependencyKind::Required {
                            let error = ErrorCode::UnsupportedDownload.into();
                            let reason = reason_of(error);
                            self.miss(project.name, project.url, vec![name.clone()], reason);
                        }
                    }
                    (DependencyKind::Required, Some(project)) => {
                        let needed = Wanted {
                            provider,
                            details: project,
                            file_id: dependency.file_id,
                            needed_by: vec![name.clone()],
                        };
                        self.need(needed, &mut wanted);
                    }
                    (DependencyKind::Required, None) => self.miss(
                        dependency.project_id.clone(),
                        String::new(),
                        vec![name.clone()],
                        reason_of(ErrorCode::NotFound.into()),
                    ),
                    (DependencyKind::Optional, Some(project)) => self.offer(project),
                    _ => {}
                }
            }
        }

        let lookups: Vec<_> = wanted
            .iter()
            .map(|wanted| self.answer_for(wanted, settings))
            .collect();
        let chosen: Vec<_> = stream::iter(lookups)
            .buffered(LOOKUPS_AT_ONCE)
            .collect()
            .await;
        for (wanted, chosen) in wanted.into_iter().zip(chosen) {
            let chosen = match chosen {
                Ok(chosen) => chosen,
                Err(error) => {
                    let mods = wanted.needed_by;
                    self.hold(Held { mods, error })?;
                    continue;
                }
            };
            self.answers.files.insert(wanted.key(), chosen.clone());
            match chosen {
                Ok(_) if self.plan.came_along().count() >= MAX_FILES => {
                    log::warn!("Left {} out of an endless install", wanted.details.name);
                    self.beyond += 1;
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
                Err(reason) => {
                    let Project { name, url, .. } = wanted.details;
                    self.miss(name, url, wanted.needed_by, reason);
                }
            }
        }
        Ok(())
    }

    fn hold(&mut self, held: Held) -> Result<(), Held> {
        if !self.goes_on {
            return Err(held);
        }
        self.held.push(held);
        Ok(())
    }

    /// Notes that `needed` is, unless the pack or the plan has it.
    fn need(&mut self, needed: Wanted, wanted: &mut Vec<Wanted>) {
        let project = &needed.details;
        let by = &needed.needed_by[0];
        let note = |needed_by: &mut Vec<String>| {
            if !needed_by.iter().any(|name| name == by) {
                needed_by.push(by.clone());
            }
        };
        let mut is_off = false;
        if let Some(planned) = self.planned(project) {
            let planned = &mut self.plan.files[planned];
            is_off = planned.is_off;
            // What was asked for didn't come along.
            if !planned.needed_by.is_empty() {
                note(&mut planned.needed_by);
            }
            if !planned.is_off {
                return;
            }
        }
        let mut files = self.plan.files.iter();
        if files.any(|file| !file.is_off && brings(&file.details, project)) {
            return;
        }
        if let Some(entry) = project.installed_in(&self.mods) {
            let file = entry_file(&self.pack.path(), entry);
            if is_off || file.is_some_and(|file| !file.is_on) {
                let item = PackItem::of(entry);
                let name = entry.display_name().to_string();
                let mut off = self.plan.turned_on.iter_mut();
                match off.find(|related| related.item == item) {
                    Some(related) => note(&mut related.because_of),
                    None => self.plan.turned_on.push(RelatedMod {
                        item,
                        name,
                        because_of: vec![by.clone()],
                    }),
                }
            }
            self.has(project.clone());
        } else if self.is_brought(project) {
            self.has(project.clone());
        } else if let Some(known) = wanted
            .iter_mut()
            .find(|it| is_or_brings(&it.details, project))
        {
            note(&mut known.needed_by);
        } else {
            wanted.push(needed);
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

    fn miss(&mut self, name: String, url: String, needed_by: Vec<String>, reason: String) {
        self.plan.missing.push(Unavailable {
            name,
            url,
            needed_by,
            reason,
        });
    }

    fn planned(&self, project: &Project) -> Option<usize> {
        let mut files = self.plan.files.iter();
        files.position(|file| is_same(&file.details, project))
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

fn reason_of(error: Error) -> String {
    format!("{:#}", user_facing(error))
}

/// Quilt's own API has all of Fabric's inside, and the two don't start together.
fn brings(one: &Project, other: &Project) -> bool {
    let is_any_of = |slugs: [&str; 2]| slugs.contains(&one.slug.to_lowercase().as_str());
    other.slug.eq_ignore_ascii_case("fabric-api") && is_any_of(["qsl", "quilted-fabric-api"])
}

fn is_or_brings(one: &Project, other: &Project) -> bool {
    is_same(one, other) || brings(one, other)
}

fn is_same(one: &Project, other: &Project) -> bool {
    one.source == other.source && one.id == other.id || one.is_twin_of(other)
}
