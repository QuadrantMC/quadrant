//! Repairing a modpack whose game crashed: getting a mod that is missing, or
//! another version of one that doesn't fit.
//!
//! A mod is only taken from a project that a mod of the pack names as needed on
//! its provider, or that has the one the pack has now. No project is guessed
//! from an id in a log, since anybody can give theirs any name. And whether a
//! file fits is read out of its jar, which is downloaded for that.

use serde::Serialize;

use crate::{
    Result,
    download::get_file,
    error::ErrorCode,
    install::{FileChoice, ProjectRef, plan::Wish},
    models::{InstalledMod, InstalledModpack, ModLoader, ModType, stated_version},
    modpacks::{
        items::{PackItem, entry_of_file},
        needs::{Fit, PackNeeds, Wanted},
    },
    pack_dir::PackDir,
    providers::{DependencyKind, FileTarget, Provider, Release, candidates},
};

/// How many files of a project are looked into.
const MAX_LOOKS: usize = 10;

/// The game that crashed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub minecraft: String,
    pub loader: Option<ModLoader>,
}

/// Something to do about a mod.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Repair {
    /// Get what goes by this id in jars.
    Install { id: String },
    /// Take another version of the mod whose jar this is.
    Change { file: String },
}

/// What a repair takes.
#[derive(Debug, Clone, PartialEq)]
pub enum Remedy {
    Install {
        wish: Wish,
        /// The version, as its provider lists it.
        version: String,
        /// The id of the file that it takes the place of, if that is known.
        replaces: Option<String>,
    },
    /// The pack has it, but it is off.
    TurnOn(Vec<PackItem>),
    /// It was repaired meanwhile.
    Nothing,
    None(Lack),
}

/// Why there is no remedy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Lack {
    /// No mod of the pack says where to get what it needs.
    Unknown,
    /// The mod has no version for the pack's Minecraft and loader.
    NoneForGame,
    /// It has some, but none was found that works here and wasn't tried.
    NoneFits,
    /// Nor was one among these, but its author bars other apps from
    /// downloading some, which may.
    Barred,
}

/// Finds out how to do `repair` in `pack`. What the pack doesn't say of its game
/// is as `runs_on` has it. The files with the ids in `tried`
/// didn't help. Changes nothing.
pub async fn find(
    repair: &Repair,
    runs_on: &Game,
    tried: &[String],
    pack: &PackDir,
    prereleases: bool,
) -> Result<Remedy> {
    let mut manifest = pack.manifest()?.ok_or(ErrorCode::ModpackMissing)?;
    if stated_version(&manifest.version).is_none() {
        manifest.version.clone_from(&runs_on.minecraft);
    }
    if let (ModLoader::Unknown, Some(loader)) = (manifest.mod_loader, runs_on.loader) {
        manifest.mod_loader = match loader {
            // It runs those too, and few mods are listed for Quilt.
            ModLoader::Quilt => ModLoader::Fabric,
            loader => loader,
        };
    }
    let search = Search {
        manifest,
        needs: PackNeeds::read(pack).await?,
        tried,
        pack,
        prereleases,
    };
    match repair {
        Repair::Install { id } => search.missing(id).await,
        Repair::Change { file } => search.another(file).await,
    }
}

struct Search<'a> {
    manifest: InstalledModpack,
    needs: PackNeeds,
    tried: &'a [String],
    pack: &'a PackDir,
    prereleases: bool,
}

impl Search<'_> {
    async fn missing(&self, id: &str) -> Result<Remedy> {
        if self.needs.is_brought(id, &[]) {
            return Ok(Remedy::Nothing);
        }
        if let Some(off) = self.needs.off_with(id) {
            let mut items = vec![off.clone()];
            let also = self.needs.lacking(&items).off;
            items.extend(also.into_iter().map(|it| it.item));
            return Ok(Remedy::TurnOn(items));
        }
        let (minecraft, loader) = (&self.manifest.version, self.manifest.mod_loader);
        let wanted = self.needs.wanted_for(id, minecraft, loader);
        let mut lack = Lack::Unknown;
        for project in self.named_for(id).await? {
            match self.fitting(&project, &wanted, None).await? {
                Ok(release) => return Ok(remedy(project, release, None)),
                // Another project may still have the id.
                Err(Lack::Barred) => lack = Lack::Barred,
                Err(_) if lack != Lack::Barred => lack = Lack::NoneFits,
                Err(_) => {}
            }
        }
        Ok(Remedy::None(lack))
    }

    /// The projects that the mods which need `id` name as needed and that the
    /// pack doesn't have, the one called like it first.
    async fn named_for(&self, id: &str) -> Result<Vec<ProjectRef>> {
        let mut found: Vec<(bool, ProjectRef)> = Vec::new();
        for item in self.needs.asking_for(id) {
            let mut mods = self.manifest.mods.iter();
            let Some(entry) = mods.find(|entry| PackItem::of(entry) == *item) else {
                continue;
            };
            let Ok(provider) = entry.source.provider() else {
                continue;
            };
            let Some(file_id) = provider.file_id_in(&entry.download_url) else {
                continue;
            };
            let release = match provider.release(&entry.id, &file_id).await {
                Ok(release) => release,
                Err(error) if crate::error::is_not_found(&error) => continue,
                Err(error) => return Err(error),
            };
            let needed = release.dependencies.into_iter();
            let needed: Vec<_> = needed
                .filter(|it| it.kind == DependencyKind::Required)
                .map(|it| it.project_id)
                .collect();
            for project in provider.projects(&needed).await? {
                let is_new = !found.iter().any(|(_, it)| it.id == project.id);
                if is_new && project.installed_in(&self.manifest.mods).is_none() {
                    let is_called_so = plain(&project.slug) == plain(id);
                    let id = project.id;
                    found.push((is_called_so, ProjectRef { provider, id }));
                }
            }
        }
        found.sort_by_key(|(is_called_so, _)| !is_called_so);
        Ok(found.into_iter().map(|(_, project)| project).collect())
    }

    async fn another(&self, file: &str) -> Result<Remedy> {
        let entry = entry_of_file(&self.manifest.mods, file).ok_or(ErrorCode::ModMissing)?;
        let project = ProjectRef {
            provider: entry.source.provider()?,
            id: entry.id.clone(),
        };
        let (minecraft, loader) = (&self.manifest.version, self.manifest.mod_loader);
        let item = PackItem::of(entry);
        let wanted = self.needs.wanted_instead(&item, minecraft, loader);
        Ok(match self.fitting(&project, &wanted, Some(entry)).await? {
            Ok(release) => {
                let replaces = project.provider.file_id_in(&entry.download_url);
                remedy(project, release, replaces)
            }
            Err(lack) => Remedy::None(lack),
        })
    }

    /// The newest file of `project` that is as `wanted` and neither the one of
    /// `now` nor tried before.
    async fn fitting(
        &self,
        project: &ProjectRef,
        wanted: &Wanted,
        now: Option<&InstalledMod>,
    ) -> Result<Result<Release, Lack>> {
        let provider = project.provider;
        let target = self.target(now);
        let releases = provider.releases_for(&project.id, &target).await?;
        let mut releases = candidates(releases, &target);
        if releases.is_empty() {
            return Ok(Err(Lack::NoneForGame));
        }
        releases.retain(|release| {
            !self.tried.contains(&release.listed.id)
                && !now.is_some_and(|now| is_file_of(provider, now, release))
        });
        let may_help =
            |release: &Release| release.file.is_barred() && wanted.may_fit(&release.listed.version);
        let lack = match releases.iter().any(may_help) {
            true => Lack::Barred,
            false => Lack::NoneFits,
        };
        releases.retain(|release| !release.file.is_barred());
        releases.sort_by_key(|release| {
            let may_fit = wanted.may_fit(&release.listed.version);
            (!may_fit, std::cmp::Reverse(release.listed.published))
        });
        let mut second = None;
        for release in releases.into_iter().take(MAX_LOOKS) {
            let path = get_file(release.file.clone(), |_| {}).await?;
            let wanted = wanted.clone();
            match tokio::task::spawn_blocking(move || wanted.fit(&path)).await? {
                Fit::Yes => return Ok(Ok(release)),
                Fit::AsksForMore => drop(second.get_or_insert(release)),
                Fit::No => {}
            }
        }
        Ok(second.ok_or(lack))
    }

    fn target(&self, now: Option<&InstalledMod>) -> FileTarget {
        let setting = self.prereleases;
        FileTarget {
            minecraft: Some(self.manifest.version.clone()),
            loader: self.manifest.mod_loader,
            mod_type: ModType::Mod,
            prereleases: now.map_or(setting, |now| {
                self.pack.rules_of(now).prereleases.allows(setting)
            }),
        }
    }
}

fn remedy(project: ProjectRef, release: Release, replaces: Option<String>) -> Remedy {
    Remedy::Install {
        wish: Wish {
            project,
            file: FileChoice::Exact(release.listed.id),
        },
        version: release.listed.version,
        replaces,
    }
}

fn is_file_of(provider: Provider, entry: &InstalledMod, release: &Release) -> bool {
    release.file.download_url == entry.download_url
        || provider.file_id_in(&entry.download_url).as_ref() == Some(&release.listed.id)
}

/// A slug and an id in jars differ in these.
fn plain(name: &str) -> String {
    name.to_lowercase().replace('_', "-")
}

#[cfg(test)]
mod tests;
