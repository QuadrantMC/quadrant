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
    /// The games that had this modpack and can't have it now, and why.
    pub without: Vec<(String, anyhow::Error)>,
}

impl PutBack {
    fn named(name: String) -> Self {
        Self {
            name,
            without: Vec::new(),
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
                    let (name, places, deleted) = restore_modpack(&mc_folder, &id)?;
                    #[cfg(not(feature = "launcher"))]
                    let _ = deleted;
                    entries::give(&config, &EntryKey::pack(&name), &places.entry);
                    let back = PutBack::named(name);
                    #[cfg(feature = "launcher")]
                    let back = PutBack {
                        without: runtime
                            .block_on(launcher.give_back_modpack(&back.name, &places, deleted)),
                        ..back
                    };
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
    /// room for.
    pub(crate) async fn empty_recently_deleted(&self) -> Result<()> {
        let roots = self.deleted_roots()?;
        tokio::task::spawn_blocking(move || {
            for root in roots {
                if let Err(error) = root.deleted.empty_old() {
                    log::warn!("Couldn't delete what was kept long enough: {error:#}");
                }
            }
        })
        .await?;
        Ok(())
    }

    pub(crate) fn deleted_roots(&self) -> Result<Vec<Root>> {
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
