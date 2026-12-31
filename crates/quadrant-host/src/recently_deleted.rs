//! What the user deleted and can put back, from every folder that Quadrant
//! deletes something in. Core has one
//! [`RecentlyDeleted`](quadrant_core::recently_deleted::RecentlyDeleted) for each.

use quadrant_core::{
    Result,
    entries::EntryKey,
    error::ErrorCode,
    modpacks::edit::restore_modpack,
    recently_deleted::{DeletedItem, DeletedKind, RecentlyDeleted},
};

use crate::{QuadrantHost, entries};

/// One of the folders that deleted things are kept in.
#[derive(Clone)]
pub(crate) struct Root {
    pub(crate) deleted: RecentlyDeleted,
    /// Whether it belongs to Quadrant's own instances.
    #[cfg_attr(not(feature = "launcher"), expect(dead_code))]
    is_launcher: bool,
    /// Whether only the modpacks in it count, since the game that keeps its
    /// packs beside them is no place.
    only_modpacks: bool,
}

impl Root {
    fn has(&self, kind: DeletedKind) -> bool {
        kind == DeletedKind::Modpack || !self.only_modpacks
    }
}

/// Something that is where it was again.
#[derive(Debug, Default)]
pub struct PutBack {
    /// What it is called there: an instance's id, a modpack's name or the name of
    /// a file or folder. If that was taken meanwhile, it got a number.
    pub name: String,
    /// The games that had this modpack and can't have it now, and why. The
    /// Minecraft folder has no name.
    pub without: Vec<(String, anyhow::Error)>,
    /// The instance that this modpack is always played with, if it couldn't have
    /// it now either. It gets it as the modpack is played, but not when it is
    /// started by itself.
    pub waits: Option<String>,
}

impl PutBack {
    fn named(name: String) -> Self {
        Self {
            name,
            ..Self::default()
        }
    }
}

impl QuadrantHost {
    /// Everything that can be put back, the latest first. What was deleted from
    /// a game is only there while that game is.
    ///
    /// The first time after something large was deleted this takes a while, to
    /// count its size.
    pub async fn recently_deleted(&self) -> Result<Vec<DeletedItem>> {
        let roots = self.deleted_roots()?;
        let listed = tokio::task::spawn_blocking(move || {
            let mut items: Vec<_> = roots
                .iter()
                .flat_map(|root| {
                    let items = root.deleted.list().into_iter();
                    items.filter(|item| root.has(item.kind))
                })
                .collect();
            items.sort_by_key(|item| std::cmp::Reverse(item.deleted));
            items
        });
        Ok(listed.await?)
    }

    /// Puts something back where it was. A modpack is applied again to the games
    /// that had it, except for Prism's, for those that have other mods now and for
    /// those of Quadrant's own that run.
    pub async fn restore_deleted(&self, id: &str) -> Result<PutBack> {
        let (root, kind, folder) = self.find_deleted(id)?;
        #[cfg(feature = "launcher")]
        let launcher = self.inner.launcher.clone();
        #[cfg(feature = "launcher")]
        let slot = match kind {
            // The game only writes screenshots and never looks at them.
            DeletedKind::Instance | DeletedKind::Screenshot => None,
            _ if root.is_launcher => Some(launcher.claim_if_there(&folder).await?),
            _ => None,
        };
        #[cfg(not(feature = "launcher"))]
        drop(folder);
        let mc_folder = self.get_minecraft_folder()?;
        let config = self.inner.config_store.clone();
        let id = id.to_string();
        #[cfg(feature = "launcher")]
        let runtime = tokio::runtime::Handle::current();
        let restored = tokio::task::spawn_blocking(move || {
            #[cfg(feature = "launcher")]
            let _slot = slot;
            match kind {
                #[cfg(feature = "launcher")]
                DeletedKind::Instance => launcher.restore(&id).map(PutBack::named),
                DeletedKind::Modpack => {
                    let pack = restore_modpack(&mc_folder, &id)?;
                    entries::give(&config, &EntryKey::pack(&pack.name), &pack.places.entry);
                    let mut back = PutBack::named(pack.name);
                    let minecraft = pack.not_applied.map(|error| (String::new(), error));
                    back.without.extend(minecraft);
                    #[cfg(feature = "launcher")]
                    runtime.block_on(launcher.give_back_modpack(
                        &mut back,
                        &pack.places,
                        pack.deleted,
                    ));
                    Ok(back)
                }
                _ => {
                    let path = root.deleted.restore(&id)?.path;
                    let name = path.file_name().unwrap_or_default();
                    Ok(PutBack::named(name.to_string_lossy().into_owned()))
                }
            }
        });
        restored.await?
    }

    /// Deletes something for good, before its time is over. This can take a
    /// while.
    pub async fn delete_for_good(&self, id: &str) -> Result<()> {
        let (root, ..) = self.find_deleted(id)?;
        let id = id.to_string();
        tokio::task::spawn_blocking(move || root.deleted.delete(&id)).await?
    }

    /// Deletes for good what was kept for its time, or longer than the drive has
    /// room for, also where nobody sees it right now.
    pub(crate) async fn empty_recently_deleted(&self) -> Result<()> {
        let everywhere = self.deleted_anywhere()?;
        tokio::task::spawn_blocking(move || {
            for deleted in everywhere {
                if let Err(error) = deleted.empty_old() {
                    log::warn!("Couldn't delete what was kept long enough: {error:#}");
                }
            }
        })
        .await?;
        Ok(())
    }

    /// What was deleted in every folder that Quadrant has deleted something in,
    /// whatever the settings say about that place now and whether or not the
    /// launcher is shown.
    pub(crate) fn deleted_anywhere(&self) -> Result<Vec<RecentlyDeleted>> {
        let mut found = vec![RecentlyDeleted::of(&self.get_minecraft_folder()?)];
        #[cfg(feature = "launcher")]
        match self
            .inner
            .launcher
            .instances_for_maintenance()
            .recently_deleted()
        {
            Ok(deleted) => found.push(deleted),
            Err(error) => log::warn!("Ignoring what was deleted from instances: {error:#}"),
        }
        match self.inner.prism.instances_dir_for_maintenance() {
            Ok(dir) => found.extend(dir.map(|dir| RecentlyDeleted::of(&dir))),
            Err(error) => log::warn!("Ignoring what was deleted from Prism's: {error:#}"),
        }
        Ok(found)
    }

    /// The folders whose deleted things the user sees.
    fn deleted_roots(&self) -> Result<Vec<Root>> {
        let root = |deleted, is_launcher| Root {
            deleted,
            is_launcher,
            only_modpacks: false,
        };
        let mut roots = vec![Root {
            deleted: RecentlyDeleted::of(&self.get_minecraft_folder()?),
            is_launcher: false,
            only_modpacks: !self.other_launchers()?.minecraft,
        }];
        #[cfg(feature = "launcher")]
        if let Some(instances) = self.inner.launcher.shown_instances() {
            match instances.recently_deleted() {
                Ok(deleted) => roots.push(root(deleted, true)),
                Err(error) => log::warn!("Ignoring what was deleted from instances: {error:#}"),
            }
        }
        match self.inner.prism.instances_dir() {
            Ok(dir) => roots.extend(dir.map(|dir| root(RecentlyDeleted::of(&dir), false))),
            Err(error) => log::warn!("Ignoring what was deleted from Prism's: {error:#}"),
        }
        Ok(roots)
    }

    fn find_deleted(&self, id: &str) -> Result<(Root, DeletedKind, String)> {
        let found = self.deleted_roots()?.into_iter().find_map(|root| {
            let (kind, folder) = root.deleted.find_origin(id)?;
            root.has(kind).then_some((root, kind, folder))
        });
        Ok(found.ok_or(ErrorCode::DeletedMissing)?)
    }
}
