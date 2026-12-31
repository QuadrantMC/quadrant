//! Copies of instances, of their own and for a modpack.

use quadrant_core::{Result, entries::EntryKey, launcher::instance::Instance};

use super::{Launcher, instance_name};
use crate::entries;

impl Launcher {
    /// See [`Instances::duplicate`](quadrant_core::launcher::instance::Instances::duplicate).
    /// The copy is in the same group and has the same icon.
    pub async fn duplicate(&self, id: &str, name: String, with_worlds: bool) -> Result<Instance> {
        let copy = self.copy(id, name, with_worlds).await?;
        let (from, to) = (EntryKey::own(id), EntryKey::own(copy.id()));
        entries::copy_entry(&self.inner.config, &from, &to);
        Ok(copy)
    }

    async fn copy(&self, id: &str, name: String, with_worlds: bool) -> Result<Instance> {
        self.require_quadrant_id()?;
        let slot = self.claim(id).await?;
        let instances = self.inner.instances.clone();
        let from = id.to_string();
        let copy = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            instances.duplicate(&from, &name, with_worlds)
        });
        copy.await?.map(|copy| self.as_new(copy))
    }

    /// Makes an instance like `id` that plays the modpack `pack`, a copy of the
    /// one that `id` plays.
    pub(crate) async fn copy_for(&self, id: &str, pack: &str, with_worlds: bool) -> Result<()> {
        let copy = self.copy(id, instance_name(pack), with_worlds).await?;
        let given = self.give(&copy, pack);
        let bound = given.and_then(|()| self.bind_modpack(pack, Some(copy.id())));
        self.or_erase(&copy, bound)
    }

    /// Makes another instance called `name` that has the mods of the modpack
    /// `pack`, so that a change to them is one to both. `pack` stays with the
    /// instance it is played with, `plays`, or gets one. The new one is like
    /// that and has its worlds if they are wanted.
    pub async fn play_apart(
        &self,
        pack: &str,
        plays: Option<&str>,
        name: String,
        with_worlds: bool,
    ) -> Result<Instance> {
        self.require_quadrant_id()?;
        let of = match plays {
            Some(id) => id.to_string(),
            None => self.for_modpack(pack)?.id().to_string(),
        };
        // Otherwise the modpack would go to whichever is played last.
        self.bind_modpack(pack, Some(&of))?;
        let copy = self.copy(&of, name, with_worlds).await?;
        self.or_erase(&copy, self.give(&copy, pack))?;
        let (from, to) = (EntryKey::pack(pack), EntryKey::own(copy.id()));
        entries::copy_entry(&self.inner.config, &from, &to);
        Ok(copy)
    }

    fn give(&self, copy: &Instance, pack: &str) -> Result<()> {
        let mc_folder = self.inner.config.minecraft_folder()?;
        let instances = &self.inner.instances;
        instances.apply_modpack(copy.id(), &mc_folder, pack)
    }

    /// Without its modpack the copy is not what anybody asked for.
    fn or_erase(&self, copy: &Instance, given: Result<()>) -> Result<()> {
        if given.is_err() {
            self.inner.instances.erase(copy.id())?;
        }
        given
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::entries::{
        Kept,
        icons::{EntryIcon, Icon},
    };

    use super::*;
    use crate::{
        entries::PackCopy,
        testing::{Folders, PACK},
    };

    fn icon() -> Kept {
        Kept {
            group: Some("Testing".into()),
            icon: EntryIcon {
                chosen: Some(Icon::Look(1)),
                website: None,
            },
        }
    }

    fn add_world(launcher: &Launcher, id: &str) {
        let world = launcher.game_folder(id).unwrap().join("saves/Home");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), "").unwrap();
    }

    #[tokio::test]
    async fn a_copy_with_mods_of_its_own_gets_an_instance_like_that_of_the_original() {
        let folders = Folders::new();
        folders.write_pack(&[]);
        let host = folders.host();
        let launcher = host.launcher();
        let id = launcher.new_for_modpack(PACK).unwrap().id().to_string();
        add_world(launcher, &id);
        launcher
            .edit(&id, |instance| instance.options.max_memory = Some(2048))
            .unwrap();
        for (name, with_worlds) in [("with", true), ("without", false)] {
            let copy = PackCopy {
                name: name.to_string(),
                plays: Some(id.clone()),
                with_worlds,
            };
            host.duplicate_modpack(PACK, copy).await.unwrap();
            let played = launcher.for_modpack(name).unwrap();
            assert_ne!(played.id(), id);
            assert_eq!(played.name, name);
            assert_eq!(played.options.max_memory, Some(2048));
            let worlds = launcher.worlds(played.id()).unwrap();
            assert_eq!(worlds.len(), usize::from(with_worlds));
        }
        assert_eq!(launcher.for_modpack(PACK).unwrap().id(), id);

        // There is no modpack without its instance.
        let copy = PackCopy {
            name: "gone".to_string(),
            plays: Some("nobody".to_string()),
            with_worlds: true,
        };
        host.duplicate_modpack(PACK, copy).await.unwrap_err();
        assert!(host.get_modpack("gone").await.is_err());
    }

    #[tokio::test]
    async fn one_with_the_same_mods_leaves_the_modpack_its_instance() {
        let folders = Folders::new();
        folders.write_pack(&[]);
        let host = folders.host();
        let launcher = host.launcher();
        entries::give(&launcher.inner.config, &EntryKey::pack(PACK), &icon());

        // It wasn't played yet.
        let made = launcher.play_apart(PACK, None, "Apart".into(), true).await;
        let made = made.unwrap();
        assert_eq!(made.name, "Apart");
        let played = launcher.for_modpack(PACK).unwrap();
        assert_ne!(played.id(), made.id());
        let modpack = |id: &str| launcher.get(id).unwrap().modpack;
        assert_eq!(modpack(made.id()).as_deref(), Some(PACK));
        assert_eq!(modpack(played.id()).as_deref(), Some(PACK));
        let of_made = EntryKey::own(made.id());
        assert_eq!(entries::kept(&launcher.inner.config, &of_made), icon());

        add_world(launcher, played.id());
        let again = launcher
            .play_apart(PACK, Some(played.id()), "Again".into(), true)
            .await
            .unwrap();
        assert_eq!(launcher.worlds(again.id()).unwrap(), ["Home"]);
        assert_eq!(launcher.for_modpack(PACK).unwrap().id(), played.id());
    }

    #[tokio::test]
    async fn a_copy_keeps_the_icon_and_a_new_one_has_none_of_one_that_is_gone() {
        let folders = Folders::new();
        folders.write_pack(&[]);
        let host = folders.host();
        let launcher = host.launcher();
        let config = &launcher.inner.config;
        let id = launcher.new_for_modpack(PACK).unwrap().id().to_string();
        entries::give(config, &EntryKey::own(&id), &icon());
        let copy = launcher.duplicate(&id, "Copy".into(), true).await.unwrap();
        assert_eq!(entries::kept(config, &EntryKey::own(copy.id())), icon());

        // Deleted and put back it has them still.
        let deleted = launcher.move_to_deleted(&id).await.unwrap();
        host.restore_deleted(&deleted.id).await.unwrap();
        assert_eq!(entries::kept(config, &EntryKey::own(&id)), icon());

        launcher.inner.instances.erase(&id).unwrap();
        assert_eq!(launcher.new_for_modpack(PACK).unwrap().id(), id);
        assert_eq!(entries::kept(config, &EntryKey::own(&id)), Kept::default());
    }
}
