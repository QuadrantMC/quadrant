//! The groups and the icons of what is in the list of modpacks, which follow it
//! whatever happens to it, and copies of a modpack.
//!
//! What they belong to is renamed or gone by then, so what can't follow is only
//! logged.

use std::path::PathBuf;

use quadrant_core::{
    Result,
    entries::{self, EntryKey, Kept, icons, pictures},
    modpacks::duplicate::duplicate_modpack,
    ports::SettingsStore as _,
    settings::Values,
};

use crate::{QuadrantHost, config_store::ConfigStore};

/// A copy of a modpack that is to be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackCopy {
    pub name: String,
    /// The instance the modpack is played with, whose settings the copy gets.
    #[cfg(feature = "launcher")]
    pub plays: Option<String>,
    /// Whether it gets the worlds of that instance too.
    #[cfg(feature = "launcher")]
    pub with_worlds: bool,
}

impl QuadrantHost {
    /// Keeps a small copy of the picture at `path` for an icon, and returns the
    /// name of it. See [`pictures::keep`].
    pub async fn keep_picture(&self, path: PathBuf) -> Result<String> {
        let folder = self.pictures();
        tokio::task::spawn_blocking(move || pictures::keep(&folder, &path)).await?
    }

    /// The folder that [`Self::keep_picture`] puts the copies in.
    pub fn pictures(&self) -> PathBuf {
        self.inner.config_store.folder().join(pictures::FOLDER)
    }

    /// Deletes the pictures that are no icon of anything any more.
    pub(crate) fn prune_pictures(&self) -> Result<()> {
        let roots = self.deleted_roots()?;
        let icons = icons::Icons::read(&self.config_values()?);
        pictures::prune(&self.pictures(), |name| {
            icons.have_picture(name) || roots.iter().any(|root| root.deleted.have_picture(name))
        });
        Ok(())
    }

    /// Remembers the picture that the modpack has on the website it is from.
    pub fn came_with_icon(&self, modpack: &str, address: &str) -> Result<()> {
        let key = EntryKey::pack(modpack);
        self.change_settings(|values| icons::came_with(values, &key, address))
    }

    /// Makes a modpack with mods of its own out of `of`, which can take a while.
    /// It is in the same group and has the same icon. With the launcher the copy
    /// gets an instance like that of the original, or it isn't made at all.
    pub async fn duplicate_modpack(&self, of: &str, copy: PackCopy) -> Result<()> {
        let mc_folder = self.get_minecraft_folder()?;
        #[cfg(feature = "launcher")]
        let plays = copy.plays.clone().filter(|_| self.shows_launcher());
        let (from, name) = (of.to_string(), copy.name.clone());
        tokio::task::spawn_blocking(move || duplicate_modpack(&mc_folder, &from, &name)).await??;
        let (from, to) = (EntryKey::pack(of), EntryKey::pack(&copy.name));
        copy_entry(&self.inner.config_store, &from, &to);
        #[cfg(feature = "launcher")]
        if let Some(id) = plays {
            let copied = self.launcher().copy_for(&id, &copy.name, copy.with_worlds);
            if let Err(error) = copied.await {
                quadrant_core::modpacks::edit::erase_modpack(
                    &self.get_minecraft_folder()?,
                    None,
                    &copy.name,
                )?;
                follow(&self.inner.config_store, &to, None);
                return Err(error);
            }
        }
        Ok(())
    }
}

/// Changes what is kept for the entries, unless that changes nothing.
fn change(config: &ConfigStore, change: impl Fn(&mut Values)) {
    let changed = config.entries().and_then(|mut values| {
        let before = values.clone();
        change(&mut values);
        // Most entries have nothing, and then nobody waits for a lock.
        if values == before {
            return Ok(());
        }
        config.edit(change)
    });
    if let Err(error) = changed {
        log::warn!("An entry lost its group or its icon: {error:#}");
    }
}

pub(crate) fn kept(config: &ConfigStore, key: &EntryKey) -> Kept {
    let values = config.entries().unwrap_or_default();
    entries::of(&values, key)
}

pub(crate) fn give(config: &ConfigStore, key: &EntryKey, kept: &Kept) {
    change(config, |values| entries::give(values, key, kept));
}

/// The entry is new, and what is kept under its name is about one that is gone.
pub(crate) fn is_new(config: &ConfigStore, key: &EntryKey) {
    give(config, key, &Kept::default());
}

pub(crate) fn follow(config: &ConfigStore, from: &EntryKey, to: Option<&EntryKey>) {
    change(config, |values| entries::follow(values, from, to));
}

pub(crate) fn copy_entry(config: &ConfigStore, from: &EntryKey, to: &EntryKey) {
    give(config, to, &kept(config, from));
}

#[cfg(test)]
mod tests {
    use quadrant_core::{
        entries::icons::{EntryIcon, Icon},
        models::ModLoader,
        settings::{ENTRY_GROUPS, ENTRY_ICONS},
    };

    use super::*;
    use crate::testing::{Folders, PACK};

    fn testing(icon: Icon) -> Kept {
        Kept {
            group: Some("Testing".to_string()),
            icon: EntryIcon {
                chosen: Some(icon),
                website: Some("https://cdn.modrinth.com/a.png".to_string()),
            },
        }
    }

    #[tokio::test]
    async fn a_group_and_an_icon_follow_their_modpack_with_and_without_the_launcher() {
        for features in [&["launcher"][..], &[]] {
            let folders = Folders::new();
            folders.write_pack(&[]);
            let host = folders.host_with(features);
            let config = &host.inner.config_store;
            let of = |name: &str| kept(config, &EntryKey::pack(name));
            let rename = |from: &str, to: &str| {
                host.update_modpack(from.to_string(), Some(to.to_string()), None, None)
            };
            rename(PACK, "renamed").await.unwrap();
            let values = host.config_values().unwrap();
            assert!(!values.contains_key(ENTRY_GROUPS.key), "it had none");

            let had = testing(Icon::Look(2));
            give(config, &EntryKey::pack("renamed"), &had);
            host.create_modpack("taken".into(), "1.21.1".into(), ModLoader::Fabric)
                .await
                .unwrap();
            rename("renamed", "taken").await.unwrap_err();
            assert_eq!(of("renamed"), had);
            rename("renamed", "again").await.unwrap();
            assert_eq!((of("again"), of("renamed")), (had.clone(), Kept::default()));

            // Another one gets the name while it is deleted.
            let deleted = host.move_modpack_to_deleted("again").unwrap();
            assert_eq!(of("again"), Kept::default());
            host.create_modpack("again".into(), "1.21.1".into(), ModLoader::Fabric)
                .await
                .unwrap();
            let back = host.restore_deleted(&deleted.id).await.unwrap();
            assert_ne!(back, "again");
            assert_eq!((of(&back), of("again")), (had.clone(), Kept::default()));

            // Its folder is gone without Quadrant, and then there is a new one.
            std::fs::remove_dir_all(quadrant_core::models::modpack_path(
                &folders.mc_folder,
                &back,
            ))
            .unwrap();
            host.create_modpack(back.clone(), "1.21.1".into(), ModLoader::Fabric)
                .await
                .unwrap();
            assert_eq!(of(&back), Kept::default());
        }
    }

    #[tokio::test]
    async fn a_copy_of_a_modpack_is_beside_it_and_looks_like_it() {
        let folders = Folders::new();
        folders.write_pack(&[]);
        let host = folders.host_with(&[]);
        let config = &host.inner.config_store;
        let had = testing(Icon::Name);
        give(config, &EntryKey::pack(PACK), &had);
        let copy = PackCopy {
            name: "copy".to_string(),
            #[cfg(feature = "launcher")]
            plays: Some("not asked for while hidden".to_string()),
            #[cfg(feature = "launcher")]
            with_worlds: true,
        };
        host.duplicate_modpack(PACK, copy.clone()).await.unwrap();
        assert_eq!(folders.pack("copy").await.name, "copy");
        assert_eq!(kept(config, &EntryKey::pack("copy")), had);
        assert_eq!(kept(config, &EntryKey::pack(PACK)), had);
        host.duplicate_modpack(PACK, copy).await.unwrap_err();
    }

    #[tokio::test]
    async fn a_picture_stays_as_long_as_a_deleted_modpack_has_it() {
        let folders = Folders::new();
        folders.write_pack(&[]);
        let host = folders.host();
        let folder = host.pictures();
        std::fs::create_dir_all(&folder).unwrap();
        let [shown, unused] = ["a", "b"].map(|letter| format!("{}.png", letter.repeat(64)));
        for name in [&shown, &unused] {
            let file = std::fs::File::create(folder.join(name)).unwrap();
            file.set_modified(std::time::UNIX_EPOCH).unwrap();
        }
        let icon = testing(Icon::Picture(shown.clone()));
        give(&host.inner.config_store, &EntryKey::pack(PACK), &icon);
        host.move_modpack_to_deleted(PACK).unwrap();
        assert!(!host.config_values().unwrap().contains_key(ENTRY_ICONS.key));
        host.prune_pictures().unwrap();
        assert!(folder.join(&shown).exists());
        assert!(!folder.join(&unused).exists());
    }
}
