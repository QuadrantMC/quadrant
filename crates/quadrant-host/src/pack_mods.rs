//! What the host does with the mods a modpack has, several at once: turning
//! them on and off, deleting them, and bringing in new ones and newer ones
//! with what they need. However many they are, Quadrant Sync is told once.

use futures::{StreamExt as _, stream};
use quadrant_core::{
    Result,
    install::{
        FileChoice, ProjectRef,
        plan::{self, InstallPlan, Undo, Wish, plan_install},
        several::{SeveralPlan, plan_several},
    },
    models::{InstalledMod, LocalModpack, Note},
    modpacks::{
        items::{PackItem, RulesChange, delete_mods, entry_of_file, set_rules, switch_mods},
        needs::PackNeeds,
        notes::{change_note, save_note},
    },
    pack_dir::{PackDir, history::Reason},
    providers::{Changelog, FileTarget, Project, Release, changelogs_since, newer_release},
    settings,
};
use tokio::task::spawn_blocking;

use crate::QuadrantHost;

/// How many mods are checked for updates at once.
const CHECKS_AT_ONCE: usize = 8;

/// What a check found for one of a modpack's mods.
#[derive(Debug)]
pub struct CheckedMod {
    pub entry: InstalledMod,
    /// An error when its provider couldn't say, or has no file for the pack's
    /// version and loader.
    pub offer: Result<UpdateOffer>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateOffer {
    /// A newer file. It can be a prerelease.
    Available(Box<Release>),
    /// There is a newer one, whose author bars other apps from downloading it.
    Barred,
    UpToDate,
    /// The user wants none.
    Locked,
    /// It is a link or an uploaded file, which nobody can check.
    Unknowable,
}

impl CheckedMod {
    /// What to give [`QuadrantHost::install_with_needed`] for the update.
    pub fn update(&self) -> Option<Wish> {
        let Ok(UpdateOffer::Available(release)) = &self.offer else {
            return None;
        };
        Some(Wish {
            project: ProjectRef {
                provider: self.entry.source.site()?,
                id: self.entry.id.clone(),
            },
            file: FileChoice::Resolved(release.file.clone()),
        })
    }
}

impl QuadrantHost {
    /// Turns mods of a pack on or off, all or none, and returns how many it had
    /// to. It is this computer's business, so nothing is synced.
    pub async fn switch_mods(
        &self,
        modpack: &str,
        items: Vec<PackItem>,
        on: bool,
    ) -> Result<usize> {
        self.require_stopped(modpack)?;
        self.finish_going_back(modpack).await?;
        self.switch_mods_in(&self.pack_dir(modpack)?, items, on)
            .await
    }

    pub(crate) async fn switch_mods_in(
        &self,
        pack: &PackDir,
        items: Vec<PackItem>,
        on: bool,
    ) -> Result<usize> {
        let changed = pack.clone();
        let switched = spawn_blocking(move || switch_mods(&changed, &items, on)).await?;
        self.inner.content.refresh(pack.name()).await;
        switched
    }

    /// Deletes mods of a pack with their files, and returns the point for
    /// [`Self::undo_change`]. When a file can't be deleted its mod stays and the
    /// others go.
    pub async fn delete_mods(&self, modpack: &str, items: Vec<PackItem>) -> Result<Option<u32>> {
        self.require_stopped(modpack)?;
        self.finish_going_back(modpack).await?;
        let pack = self.pack_dir(modpack)?.as_one(Reason::Deleted);
        self.delete_mods_in(&pack, items).await?;
        Ok(pack.point())
    }

    pub(crate) async fn delete_mods_in(&self, pack: &PackDir, items: Vec<PackItem>) -> Result<()> {
        let changes_manifest = items
            .iter()
            .any(|item| matches!(item, PackItem::Mod { .. }));
        let changed = pack.clone();
        let deleted = spawn_blocking(move || delete_mods(&changed, &items)).await?;
        self.inner.content.refresh(pack.name()).await;
        if changes_manifest {
            self.inner.pushes.push_change(pack.name()).await;
        }
        deleted
    }

    /// Decides which updates of these mods are offered, on this computer.
    pub fn set_mod_rules(
        &self,
        modpack: &str,
        items: &[PackItem],
        change: RulesChange,
    ) -> Result<()> {
        set_rules(&self.pack_dir(modpack)?, items, change)
    }

    /// Changes the note and the tags of the pack or, with `item`, of a mod in
    /// it, which then follow to the Quadrant ID, and returns what they are now.
    pub fn change_note(
        &self,
        modpack: &str,
        item: Option<&PackItem>,
        change: impl FnOnce(&mut Note),
    ) -> Result<Note> {
        let note = change_note(&self.pack_dir(modpack)?, item, change)?;
        self.inner.library.changed();
        Ok(note)
    }

    /// [`Self::change_note`] by what somebody made of it in a form: it was
    /// `before` when they began, and is `after` now. What came meanwhile stays.
    pub fn save_note(
        &self,
        modpack: &str,
        item: Option<&PackItem>,
        before: &Note,
        after: &Note,
    ) -> Result<Note> {
        let note = save_note(&self.pack_dir(modpack)?, item, before, after)?;
        self.inner.library.changed();
        Ok(note)
    }

    /// The mod of the pack whose jar is called `file`, unless it is one the
    /// pack doesn't list.
    pub fn mod_in_file(&self, modpack: &str, file: &str) -> Result<Option<InstalledMod>> {
        let pack = self.pack_dir(modpack)?.manifest()?;
        Ok(pack.and_then(|pack| entry_of_file(&pack.mods, file).cloned()))
    }

    /// What the pack's mods need of each other.
    pub async fn mod_needs(&self, modpack: &str) -> Result<PackNeeds> {
        PackNeeds::read(&self.pack_dir(modpack)?).await
    }

    /// What installing `wishes` into the pack takes. Changes nothing.
    pub async fn plan_install(&self, modpack: &str, wishes: &[Wish]) -> Result<InstallPlan> {
        plan_install(wishes, &self.pack_dir(modpack)?, &self.inner.config_store).await
    }

    /// Which of `projects` the pack can have, and what those bring along.
    /// Changes nothing. [`Self::install_with_needed`] takes its wishes.
    pub async fn plan_several(&self, modpack: &str, projects: Vec<Project>) -> Result<SeveralPlan> {
        plan_several(projects, &self.pack_dir(modpack)?, &self.inner.config_store).await
    }

    /// Installs `wishes`, new mods and updates, into the pack with everything
    /// they need that it doesn't have, and returns what it did. A mod that is
    /// off stays off. Of several updates those that can't be had are
    /// [left out](InstallPlan::failed).
    pub async fn install_with_needed(&self, modpack: &str, wishes: &[Wish]) -> Result<InstallPlan> {
        self.install_with_needed_in(&self.pack_dir(modpack)?, wishes)
            .await
    }

    pub(crate) async fn install_with_needed_in(
        &self,
        pack: &PackDir,
        wishes: &[Wish],
    ) -> Result<InstallPlan> {
        let modpack = pack.name();
        self.finish_going_back(modpack).await?;
        let mods = pack.manifest()?.map_or_else(Vec::new, |pack| pack.mods);
        let may_change = |plan: &InstallPlan| {
            let mut files = plan.files.iter();
            let replaces = files.any(|file| file.details.installed_in(&mods).is_some());
            if replaces || !plan.turned_on.is_empty() {
                self.require_stopped(modpack)?;
            }
            Ok(())
        };
        let (settings, events) = (&self.inner.config_store, &self.inner.events);
        let installed = plan::install_with_needed(wishes, pack, settings, events, may_change).await;
        // One that failed halfway changed the pack too.
        if installed.as_ref().is_ok_and(|plan| !plan.files.is_empty())
            || pack.changed_since_sync().unwrap_or(false)
        {
            self.modpack_changed(modpack).await;
        }
        installed
    }

    /// Takes an install back, as long as its mods are still there.
    pub async fn undo_install(&self, modpack: &str, install: Undo) -> Result<()> {
        self.require_stopped(modpack)?;
        self.finish_going_back(modpack).await?;
        let pack = self.pack_dir(modpack)?.as_one(Reason::Deleted);
        self.delete_mods_in(&pack, install.installed).await?;
        self.switch_mods_in(&pack, install.turned_on, false).await?;
        Ok(())
    }

    /// Looks for updates of those of the pack's mods that are `items`, or of
    /// all, in the pack's order.
    pub async fn check_mods(
        &self,
        modpack: &LocalModpack,
        items: Option<&[PackItem]>,
    ) -> Result<Vec<CheckedMod>> {
        let setting = self.setting(&settings::MOD_PRERELEASES)?;
        let asked = modpack
            .mods
            .iter()
            .filter(|entry| items.is_none_or(|items| items.contains(&PackItem::of(entry))));
        let checks: Vec<_> = asked
            .map(|entry| async move {
                CheckedMod {
                    offer: check_mod(modpack, entry, setting).await,
                    entry: entry.clone(),
                }
            })
            .collect();
        Ok(stream::iter(checks)
            .buffered(CHECKS_AT_ONCE)
            .collect()
            .await)
    }

    /// What changed in a mod of the pack from the file it has to the one with
    /// the id `offered`.
    pub async fn changelogs_since(
        &self,
        modpack: &LocalModpack,
        entry: &InstalledMod,
        offered: &str,
    ) -> Result<Vec<Changelog>> {
        let setting = self.setting(&settings::MOD_PRERELEASES)?;
        changelogs_since(entry, offered, &target_of(modpack, entry, setting)).await
    }

    pub(crate) fn pack_dir(&self, modpack: &str) -> Result<PackDir> {
        PackDir::open(&self.get_minecraft_folder()?, modpack)
    }

    /// Refuses to change files that a game which runs has open.
    pub(crate) fn require_stopped(&self, modpack: &str) -> Result<()> {
        #[cfg(feature = "launcher")]
        self.inner.launcher.require_stopped(modpack)?;
        #[cfg(not(feature = "launcher"))]
        let _ = modpack;
        Ok(())
    }
}

async fn check_mod(
    modpack: &LocalModpack,
    entry: &InstalledMod,
    prereleases: bool,
) -> Result<UpdateOffer> {
    if entry.source.site().is_none() {
        return Ok(UpdateOffer::Unknowable);
    }
    if modpack.state_of(entry).locked {
        return Ok(UpdateOffer::Locked);
    }
    let target = target_of(modpack, entry, prereleases);
    Ok(match newer_release(entry, &target).await? {
        None => UpdateOffer::UpToDate,
        Some(release) if release.file.is_barred() => UpdateOffer::Barred,
        Some(release) => UpdateOffer::Available(Box::new(release)),
    })
}

/// What a newer file of the pack's `entry` has to be for.
fn target_of(modpack: &LocalModpack, entry: &InstalledMod, prereleases: bool) -> FileTarget {
    FileTarget {
        minecraft: Some(modpack.version.clone()),
        loader: modpack.mod_loader,
        mod_type: entry.content_type(),
        prereleases: modpack.state_of(entry).prereleases.allows(prereleases),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Fixture, PACK, named_mod};
    use quadrant_core::models::PrereleaseChoice;
    use serde_json::{Value, json};

    /// `id` at Modrinth with the version that [`named_mod`] installs and newer
    /// ones, as `(version, kind)`, the oldest first.
    async fn versions_of(fixture: &Fixture, id: &str, newer: &[(&str, &str)], needs: Value) {
        let mut versions = Vec::new();
        for (day, (version, kind)) in [("1", "release")].iter().chain(newer).enumerate() {
            let name = format!("{id}-{version}");
            let file = fixture.cached_file(&name).await;
            versions.push(json!({
                "id": version, "project_id": id, "version_type": kind,
                "date_published": format!("2026-01-0{}T00:00:00Z", day + 1),
                "dependencies": needs,
                "files": [{
                    "hashes": { "sha1": file.sha1, "sha512": "" },
                    "url": format!(
                        "https://cdn.modrinth.com/data/{id}/versions/{version}/{}", file.file_name
                    ),
                    "filename": file.file_name, "primary": true, "size": file.size
                }]
            }));
        }
        for version in &versions {
            // A version id of the tests is one of several mods.
            let path = format!("/v2/version/{}", version["id"].as_str().unwrap());
            fixture.server.mock(|when, then| {
                when.path(path);
                then.status(200).json_body(version.clone());
            });
        }
        let project = json!({ "id": id, "slug": id, "title": id, "project_type": "mod" });
        fixture.server.mock(|when, then| {
            when.path(format!("/v2/project/{id}"));
            then.status(200).json_body(project.clone());
        });
        fixture.server.mock(|when, then| {
            when.path("/v2/projects")
                .query_param("ids", json!([id]).to_string());
            then.status(200).json_body(json!([project]));
        });
        fixture.server.mock(|when, then| {
            when.path(format!("/v2/project/{id}/version"));
            then.status(200).json_body(json!(versions));
        });
    }

    fn items(ids: &[&str]) -> Vec<PackItem> {
        ids.iter().map(|id| PackItem::of(&named_mod(id))).collect()
    }

    #[tokio::test]
    async fn a_note_is_nobody_elses_business_and_goes_where_the_modpack_goes() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let (host, folders) = (&fixture.host, &fixture.folders);
        folders.write_pack(&["a", "b"].map(named_mod));
        let item = &items(&["a"])[0];
        let write = |note: &mut Note| note.text = "For the boss".into();
        host.change_note(PACK, Some(item), write).unwrap();
        let tag = |note: &mut Note| note.add_tags(&["friends".into()]);
        assert_eq!(host.change_note(PACK, None, tag).unwrap().tags, ["friends"]);
        assert_eq!(pushes.count(), 0);

        let renamed = host.update_modpack(PACK.into(), Some("new".into()), None, None);
        renamed.await.unwrap();
        let deleted = host.move_modpack_to_deleted("new").unwrap();
        host.restore_deleted(&deleted.id).await.unwrap();
        let packs = host.get_modpacks(true).await.unwrap();
        let pack = packs.iter().find(|pack| pack.name == "new").unwrap();
        assert!(pack.matches("friends"));
        let note = pack.notes.of(&named_mod("a")).unwrap();
        assert_eq!(note.text, "For the boss");
    }

    #[tokio::test]
    async fn several_mods_are_deleted_with_one_push_and_turned_off_with_none() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let (host, folders) = (&fixture.host, &fixture.folders);
        folders.write_pack(&["a", "b", "c"].map(named_mod));
        for name in ["a.jar", "b.jar", "c.jar"] {
            std::fs::write(folders.pack_file(name), name).unwrap();
        }

        assert_eq!(
            host.switch_mods(PACK, items(&["a", "b"]), false)
                .await
                .unwrap(),
            2
        );
        assert!(folders.pack_file("a.jar.disabled").is_file());
        assert_eq!(pushes.count(), 0);

        host.delete_mods(PACK, items(&["a", "c"])).await.unwrap();
        assert_eq!(pushes.count(), 1);
        assert_eq!(pushes.last_mods(), ["b"]);
        assert!(!folders.pack_file("a.jar.disabled").exists());
        assert!(folders.pack_file("b.jar.disabled").is_file());
    }

    #[tokio::test]
    async fn mods_are_updated_with_what_they_need_in_one_push() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let (host, folders) = (&fixture.host, &fixture.folders);
        let needs = json!([{ "project_id": "api", "dependency_type": "required" }]);
        versions_of(&fixture, "a", &[("a2", "release"), ("a3", "beta")], needs).await;
        versions_of(&fixture, "locked", &[("l2", "release")], json!([])).await;
        versions_of(&fixture, "eager", &[("e2", "beta")], json!([])).await;
        versions_of(&fixture, "same", &[], json!([])).await;
        versions_of(&fixture, "api", &[("api2", "release")], json!([])).await;
        folders.write_pack(&["a", "locked", "eager", "same"].map(named_mod));
        for name in ["a.jar", "locked.jar", "eager.jar.disabled", "same.jar"] {
            std::fs::write(folders.pack_file(name), name).unwrap();
        }
        let change = |locked, prereleases| RulesChange {
            locked,
            prereleases,
        };
        host.set_mod_rules(PACK, &items(&["locked"]), change(Some(true), None))
            .unwrap();
        let always = change(None, Some(PrereleaseChoice::Always));
        host.set_mod_rules(PACK, &items(&["eager"]), always)
            .unwrap();

        let pack = folders.pack(PACK).await;
        let checked = host.check_mods(&pack, None).await.unwrap();
        let wishes: Vec<_> = checked.iter().filter_map(CheckedMod::update).collect();
        let installed = host.install_with_needed(PACK, &wishes).await.unwrap();

        let others: Vec<_> = checked
            .iter()
            .filter(|it| it.update().is_none())
            .map(|it| (it.entry.id.as_str(), it.offer.as_ref().unwrap()))
            .collect();
        assert_eq!(
            others,
            [
                ("locked", &UpdateOffer::Locked),
                ("same", &UpdateOffer::UpToDate)
            ]
        );
        let came: Vec<_> = installed
            .came_along()
            .map(|file| file.details.id.as_str())
            .collect();
        assert_eq!(came, ["api"]);
        assert!(folders.pack_file("a-a2.jar").is_file());
        assert!(folders.pack_file("api-api2.jar").is_file());
        // The beta of the one that is off is off too.
        assert!(folders.pack_file("eager-e2.jar.disabled").is_file());
        assert!(folders.pack_file("locked.jar").is_file());
        assert_eq!(pushes.count(), 1);
        assert_eq!(pushes.last_mods(), ["a", "api", "eager", "locked", "same"]);

        let point = installed.point.unwrap();
        host.undo_change(PACK, point).await.unwrap();
        for name in ["a.jar", "locked.jar", "eager.jar.disabled", "same.jar"] {
            let text = std::fs::read_to_string(folders.pack_file(name)).unwrap();
            assert_eq!(text, name);
        }
        assert!(!folders.pack_file("api-api2.jar").exists());
        assert_eq!(pushes.last_mods(), ["a", "eager", "locked", "same"]);
    }
}
