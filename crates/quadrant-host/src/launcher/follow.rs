//! What becomes of the instances when their modpack is renamed or deleted, and
//! of the place that was chosen for it. This happens while the launcher is
//! hidden too, or it would all be lost by the time it is shown.
//!
//! The modpack has its new name by then, or is gone. So as for Prism's
//! instances, what can't follow is only logged.

use quadrant_core::{
    Result,
    entries::EntryKey,
    launcher::{instance::Instance, places},
    ports::SettingsStore as _,
    settings::PACK_PLACES,
};
use serde_json::Value;

use super::{Launcher, instance_name};
use crate::entries;

impl Launcher {
    /// The instances with this modpack, for [`Self::follow_modpack`].
    pub(crate) fn running_pack(&self, modpack: &str) -> Vec<String> {
        let running = self
            .inner
            .config
            .minecraft_folder()
            .and_then(|mc_folder| self.inner.instances.running_pack(&mc_folder, modpack));
        running.unwrap_or_else(|error| {
            log::warn!("Couldn't look for instances with {modpack:?}: {error:#}");
            Vec::new()
        })
    }

    /// Follows the modpack, which `running` had applied, after it got the name
    /// `to` or was deleted.
    pub(crate) fn follow_modpack(&self, running: &[String], modpack: &str, to: Option<&str>) {
        for id in running {
            if let Err(error) = self.follow_link(id, to) {
                log::warn!("The instance {id:?} lost its modpack: {error:#}");
            }
        }
        // It goes by the binding.
        if let Some(to) = to
            && let Err(error) = self.follow_name(running, modpack, to)
        {
            log::warn!("The instance of {modpack:?} keeps its name: {error:#}");
        }
        if let Some(to) = to
            && let Err(error) = self.inner.instances.follow_searches(modpack, to)
        {
            log::warn!("A search among the mods of {modpack:?} lost it: {error:#}");
        }
        if let Err(error) = self.inner.instances.follow_binding(modpack, to) {
            log::warn!("The modpack {modpack:?} lost its instance: {error:#}");
        }
        if let Err(error) = self.follow_place(modpack, to) {
            log::warn!("The modpack {modpack:?} lost its place: {error:#}");
        }
    }

    /// Keeps the instance with its modpack, or gives it its own mods back.
    fn follow_link(&self, id: &str, to: Option<&str>) -> Result<()> {
        let mc_folder = self.inner.config.minecraft_folder()?;
        match to {
            // Its game can be running. What is new of the modpack comes later.
            Some(name) => self.inner.instances.follow_modpack(id, &mc_folder, name),
            None => self.inner.instances.detach_modpack(id, &mc_folder),
        }
    }

    /// Renames the instances of the modpack that are called as it was. One with
    /// a name of its own keeps it.
    fn follow_name(&self, running: &[String], modpack: &str, to: &str) -> Result<()> {
        let old = instance_name(modpack);
        for instance in self.inner.instances.list()?.instances {
            let is_its =
                instance.is_bound_to(modpack) || running.iter().any(|id| id == instance.id());
            if is_its && instance.name == old {
                self.edit(instance.id(), |instance| instance.name = instance_name(to))?;
            }
        }
        Ok(())
    }

    fn follow_place(&self, modpack: &str, to: Option<&str>) -> Result<()> {
        // Most have none, and this needs no lock.
        if self.inner.config.get_value(PACK_PLACES.key)?.is_none() {
            return Ok(());
        }
        self.inner.config.edit(|values| {
            places::follow(values, modpack, to);
        })
    }

    /// Where the modpack was last played or applied, while it is deleted.
    pub(crate) fn kept_place(&self, modpack: &str) -> Option<Value> {
        places::kept(&self.inner.config.entries().ok()?, modpack)
    }

    pub(super) fn give_back_place(&self, modpack: &str, place: Option<Value>) {
        // The one of a modpack that is gone was forgotten with it.
        if place.is_none() {
            return;
        }
        let given = self
            .inner
            .config
            .edit(|values| places::give(values, modpack, place));
        if let Err(error) = given {
            log::warn!("The modpack {modpack:?} didn't get its place back: {error:#}");
        }
    }

    /// Forgets what an instance that is gone had under the id of this new one.
    pub(super) fn as_new(&self, instance: Instance) -> Instance {
        entries::is_new(&self.inner.config, &EntryKey::own(instance.id()));
        instance
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use quadrant_core::{
        launcher::places::{Place, choose, read},
        models::ModLoader,
    };

    use super::*;
    use crate::PutBack;
    use crate::testing::{Folders, PACK};

    #[tokio::test]
    async fn the_place_of_a_modpack_follows_it_also_while_hidden() {
        for features in [&["launcher"][..], &[]] {
            let folders = Folders::new();
            folders.write_pack(&[]);
            let host = folders.host_with(features);
            assert_eq!(host.launcher().is_shown(), !features.is_empty());
            let places = || read(&folders.config.entries().unwrap());
            let rename = |from: &str, to: &str| {
                host.update_modpack(from.to_string(), Some(to.to_string()), None, None)
            };

            rename(PACK, "renamed").await.unwrap();
            let entries = folders.config.entries().unwrap();
            assert!(!entries.contains_key("packPlaces"), "nothing was chosen");

            let place = Place::Prism("alpha".to_string());
            let chosen = |values: &mut _| choose(values, "renamed", &place);
            folders.config.edit(chosen).unwrap();
            host.create_modpack("taken".into(), "1.21.1".into(), ModLoader::Fabric)
                .await
                .unwrap();
            rename("renamed", "taken").await.unwrap_err();
            assert_eq!(places()["renamed"].place, place);

            rename("renamed", "again").await.unwrap();
            assert_eq!(places().keys().collect::<Vec<_>>(), ["again"]);
            assert_eq!(places()["again"].place, place);

            let deleted = host.move_modpack_to_deleted("again").unwrap();
            assert!(places().is_empty());
            // Another one has its name when it is back.
            host.create_modpack("again".into(), "1.21.1".into(), ModLoader::Fabric)
                .await
                .unwrap();
            let back = host.restore_deleted(&deleted.id).await.unwrap().name;
            assert_eq!(places().keys().collect::<Vec<_>>(), [&back]);
            assert_eq!(places()[&back].place, place);
        }
    }

    #[tokio::test]
    async fn an_instance_called_as_its_modpack_gets_its_new_name() {
        let folders = Folders::new();
        folders.write_pack(&[]);
        let host = folders.host();
        let launcher = host.launcher();
        let [bound, running, own, other] =
            std::array::from_fn(|_| launcher.new_for_modpack(PACK).unwrap());
        launcher.bind_modpack(PACK, Some(bound.id())).unwrap();
        launcher.detach_modpack(bound.id()).await.unwrap();
        let mine = |instance: &mut quadrant_core::launcher::instance::Instance| {
            instance.name = "Mine".to_string();
        };
        launcher.edit(own.id(), mine).unwrap();
        // Called as the modpack by chance.
        launcher.detach_modpack(other.id()).await.unwrap();

        let long = "x".repeat(120);
        host.update_modpack(PACK.to_string(), Some(long.clone()), None, None)
            .await
            .unwrap();

        let name = |id: &str| launcher.get(id).unwrap().instance.name;
        assert_eq!(name(bound.id()), long[..100]);
        assert_eq!(name(running.id()), long[..100]);
        assert_eq!(name(own.id()), "Mine");
        assert_eq!(name(other.id()), PACK);
        let bound = launcher.get(bound.id()).unwrap().instance;
        assert!(bound.is_bound_to(&long));

        host.update_modpack(long, Some("short".to_string()), None, None)
            .await
            .unwrap();
        assert_eq!(name(running.id()), "short");
        host.delete_modpack("short".to_string()).await.unwrap();
        assert_eq!(name(running.id()), "short", "its worlds are still there");
    }

    /// Deletes the modpack of an instance, does `meanwhile` to the instance's
    /// folder of mods, puts the modpack back and returns whether the instance has
    /// it again. `bound` is what the modpack is always played with.
    async fn put_back(own_mods: bool, meanwhile: impl AsyncFnOnce(&Launcher, &Path)) -> bool {
        let (has_it, back) = put_back_into(true, own_mods, meanwhile).await;
        assert!(back.without.is_empty() && back.waits.is_none(), "{back:?}");
        has_it
    }

    /// The same, and what is said about it.
    async fn put_back_into(
        bound: bool,
        own_mods: bool,
        meanwhile: impl AsyncFnOnce(&Launcher, &Path),
    ) -> (bool, PutBack) {
        let folders = Folders::new();
        folders.write_pack(&[]);
        let host = folders.host();
        let launcher = host.launcher();
        let id = launcher.new_for_modpack(PACK).unwrap().id().to_string();
        let binds = bound.then_some(&id[..]);
        launcher.bind_modpack(PACK, binds).unwrap();
        let mods = launcher.game_folder(&id).unwrap().join("mods");
        if own_mods {
            launcher.detach_modpack(&id).await.unwrap();
            std::fs::write(mods.join("old.jar"), "").unwrap();
            launcher.apply_modpack(&id, PACK, false).await.unwrap();
        }
        // The clock of the files is a little behind.
        let wait = || tokio::time::sleep(std::time::Duration::from_millis(50));
        wait().await;
        let deleted = host.move_modpack_to_deleted(PACK).unwrap();
        assert_eq!(mods.join("old.jar").exists(), own_mods);
        wait().await;
        meanwhile(launcher, &mods).await;
        let back = host.restore_deleted(&deleted.id).await.unwrap();
        (launcher.get(&id).unwrap().modpack.is_some(), back)
    }

    #[tokio::test]
    async fn a_modpack_that_is_back_takes_no_mods_away() {
        assert!(put_back(false, async |_, _| {}).await);
        // Those it had before the modpack are set aside again.
        assert!(put_back(true, async |_, _| {}).await);
        let add = async |_: &Launcher, mods: &Path| {
            std::fs::write(mods.join("new.jar"), "").unwrap();
        };
        assert!(!put_back(false, add).await);
        assert!(!put_back(true, add).await);
        let play = async |launcher: &Launcher, _: &Path| {
            let id = launcher.list().unwrap().instances[0]
                .instance
                .id()
                .to_string();
            let played = |it: &mut Instance| it.last_played = Some(chrono::Utc::now());
            launcher.edit(&id, played).unwrap();
        };
        assert!(put_back(false, play).await);
        assert!(!put_back(true, play).await);
    }

    #[tokio::test]
    async fn a_modpack_that_is_back_leaves_a_running_game_alone() {
        let slot = std::cell::RefCell::new(None);
        let run = async |launcher: &Launcher, _: &Path| {
            let id = launcher.list().unwrap().instances[0]
                .instance
                .id()
                .to_string();
            *slot.borrow_mut() = Some(launcher.claim(&id).await.unwrap());
        };
        // The game it is always played with gets it as the modpack is played.
        let (has_it, back) = put_back_into(true, false, run).await;
        assert!(!has_it && back.without.is_empty());
        assert_eq!(back.waits.as_deref(), Some(PACK));
        slot.take();
        let (has_it, back) = put_back_into(false, false, run).await;
        assert!(!has_it && back.waits.is_none());
        let [(name, error)] = <[_; 1]>::try_from(back.without).unwrap();
        assert_eq!(name, PACK);
        assert_eq!(
            quadrant_core::error::user_facing(error).to_string(),
            "errorInstanceRunning"
        );
    }
}
