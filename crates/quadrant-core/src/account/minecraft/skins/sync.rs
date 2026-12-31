//! Brings the library in line with the skins that the account keeps.
//!
//! A sync reads the account's list and then the library, and goes through what
//! follows from both one step at a time. The network is never waited for under
//! the library's lock, so the user and other Quadrants can change it in
//! between. So each step looks again before it acts, and what it no longer fits
//! is left to the next sync. A sync deletes no picture from a computer.

#[cfg(test)]
mod tests;

use std::mem::discriminant;

use super::{
    super::{
        cloud_skins::{CloudSkin, CloudSkins, SkinId},
        skin_image::SkinModel,
    },
    Skin, SkinChange, SkinRef, Skins,
    cloud::{Cloud, Here, Link, Step, steps, steps_for},
    index::Index,
    name_of,
    outcome::{SkinSyncError, SyncedSkins},
};
use crate::{
    Result,
    account::client::AccountClient,
    error::{ErrorCode, is_signed_out},
    ports::SecretStore,
};

/// What a sync does before it brings everything in line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncChange {
    Nothing,
    /// Has the account keep this skin.
    Start(SkinRef),
    /// Has the account no longer keep it. It stays on every computer.
    Stop(SkinId),
}

impl Skins {
    /// Makes `change` and brings the library and the account in line.
    ///
    /// `account` has to be [pinned](AccountClient::pinned), so that all of it
    /// is about one account. `is_current` says whether that is still the one
    /// that is signed in. Once it isn't, this fails with
    /// [`ErrorCode::SignedOut`] and keeps nothing.
    ///
    /// One at a time is enough: another process can sync meanwhile, which can
    /// only leave something to the next sync.
    pub async fn sync<S: SecretStore>(
        &self,
        account: &AccountClient<S>,
        change: SyncChange,
        is_current: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<SyncedSkins, SkinSyncError> {
        // Before the list, which doesn't have what others link after it was read.
        let known = self.remembered().await?;
        let CloudSkins {
            account_id,
            limit,
            skins: mut there,
        } = account.cloud_skins().await?;
        self.begin(account_id.clone(), is_current).await?;
        let sync = Syncing {
            skins: self,
            account,
            account_id,
            known,
        };
        match change {
            SyncChange::Nothing => {}
            SyncChange::Start(seen) => {
                let skin = sync.wanted(seen).await?;
                if !there.iter().any(|there| there.id == skin.id) {
                    sync.make_room(&mut there).await?;
                    let added = account
                        .add_cloud_skin(skin.name(), skin.model, &skin.image)
                        .await;
                    there.push(added.map_err(|error| match error.downcast_ref() {
                        Some(ErrorCode::SkinLimitReached) => SkinSyncError::LimitReached(limit),
                        _ => error.into(),
                    })?);
                }
            }
            SyncChange::Stop(id) => {
                account.delete_cloud_skin(&id).await?;
                there.retain(|skin| skin.id != id);
                sync.forget(id).await?;
            }
        }
        Ok(sync.bring_in_line(there, limit).await?)
    }

    /// Whether there is a skin that a sync would be missed for.
    pub fn has_synced(&self) -> bool {
        let index = self.index().unwrap_or_default();
        !index.cloud.links.is_empty() || !index.cloud.removed.is_empty()
    }

    /// Deletes from the account what was deleted here since the last sync,
    /// before a sign-out forgets that. Whoever else is signed in by now loses
    /// nothing.
    pub async fn send_deleted<S: SecretStore>(&self, account: &AccountClient<S>) -> Result<()> {
        let known = self.remembered().await?;
        if known.removed.is_empty() {
            return Ok(());
        }
        let mut there = account.cloud_skins().await?;
        if there.account_id != known.account {
            return Ok(());
        }
        let sync = Syncing {
            skins: self,
            account,
            account_id: there.account_id,
            known,
        };
        sync.make_room(&mut there.skins).await
    }

    async fn remembered(&self) -> Result<Cloud> {
        let skins = self.clone();
        let index = tokio::task::spawn_blocking(move || skins.index()).await??;
        Ok(index.cloud)
    }

    /// Remembers whose skins these are from now on. What is remembered of
    /// another account's goes.
    async fn begin(
        &self,
        account: String,
        is_current: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<()> {
        self.edit_elsewhere(move |_, index| {
            // Whoever signs out does that before they wait for the lock to
            // forget this.
            if !is_current() {
                return Err(ErrorCode::SignedOut.into());
            }
            if index.cloud.account != account {
                index.cloud = Cloud::of(account);
            }
            Ok(())
        })
        .await
    }

    /// [`Self::edit_index`] away from the async workers.
    async fn edit_elsewhere<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Skins, &mut Index) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let skins = self.clone();
        let edit = move || skins.edit_index(|index| work(&skins, index));
        tokio::task::spawn_blocking(edit).await?
    }

    pub(super) fn all_here(&self, index: &Index) -> Result<Vec<Here>> {
        let mut files = self.files()?;
        files.sort_by_cached_key(|file| file.to_lowercase());
        let here = files.into_iter();
        Ok(here
            .filter_map(|file| self.here(file, index).ok())
            .collect())
    }

    fn here(&self, file: String, index: &Index) -> Result<Here> {
        let skin = self.read(file, index)?;
        let noted = index.skins.get(&skin.file);
        Ok(Here {
            id: skin.id,
            chosen: noted.and_then(|noted| noted.model),
            model: skin.model,
            file: skin.file,
        })
    }

    /// Notes that the user deleted a skin, so that the account's goes too. One
    /// whose picture is still in another file isn't deleted.
    pub(super) fn deleted(&self, index: &mut Index, id: &SkinId) -> Result<()> {
        if index.cloud.links.contains_key(id)
            && !self.all_here(index)?.iter().any(|here| here.id == *id)
        {
            index.cloud.links.remove(id);
            index.cloud.removed.insert(id.clone());
        }
        Ok(())
    }
}

/// A sync that is under way.
struct Syncing<'a, S> {
    skins: &'a Skins,
    account: &'a AccountClient<S>,
    account_id: String,
    /// What was remembered before the account was asked for its list.
    known: Cloud,
}

impl<S: SecretStore> Syncing<'_, S> {
    /// Works on the library while the account's skins are remembered there,
    /// which ends when somebody signs out.
    async fn edit<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Skins, &mut Index) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let account_id = self.account_id.clone();
        self.skins
            .edit_elsewhere(move |skins, index| {
                if index.cloud.account != account_id {
                    return Err(ErrorCode::SignedOut.into());
                }
                work(skins, index)
            })
            .await
    }

    /// The skin that the user wants at the account, whatever they did to it
    /// before.
    async fn wanted(&self, seen: SkinRef) -> Result<Skin> {
        self.edit(move |skins, index| {
            index.cloud.removed.remove(&seen.id);
            skins.find(index, &seen)
        })
        .await
    }

    async fn forget(&self, id: SkinId) -> Result<()> {
        self.edit(move |_, index| {
            index.cloud.links.remove(&id);
            index.cloud.removed.remove(&id);
            Ok(())
        })
        .await
    }

    async fn bring_in_line(&self, there: Vec<CloudSkin>, limit: usize) -> Result<SyncedSkins> {
        let mut count = there.len();
        let steps =
            self.edit(move |skins, index| Ok(steps(&skins.all_here(index)?, &index.cloud, &there)));
        let mut failed = None;
        for step in steps.await? {
            match self.carry_out(step, &mut count).await {
                Ok(()) => {}
                Err(error) if is_signed_out(&error) => return Err(error),
                Err(error) => {
                    log::warn!("Couldn't sync a skin: {error:#}");
                    // The others would only fail in the same way.
                    let ends = matches!(
                        ErrorCode::classify(&error),
                        Some(ErrorCode::Network | ErrorCode::Timeout | ErrorCode::RateLimited)
                    );
                    failed.get_or_insert(error);
                    if ends {
                        break;
                    }
                }
            }
        }
        let synced = self.edit(|skins, index| {
            let mut here = skins.all_here(index)?;
            here.retain(|here| index.cloud.links.contains_key(&here.id));
            Ok(here.into_iter().map(|here| here.file).collect())
        });
        Ok(SyncedSkins {
            files: synced.await?,
            count,
            limit,
            failed,
        })
    }

    /// Deletes what was deleted here from the account, so that it doesn't count
    /// towards the limit when another one is added.
    async fn make_room(&self, there: &mut Vec<CloudSkin>) -> Result<()> {
        let removed = self.edit(|_, index| Ok(index.cloud.removed.clone()));
        for id in removed.await? {
            if there.iter().any(|skin| skin.id == id) {
                self.account.delete_cloud_skin(&id).await?;
                there.retain(|skin| skin.id != id);
                self.forget(id).await?;
            }
        }
        Ok(())
    }

    /// `count` is how many the account keeps.
    async fn carry_out(&self, step: Step, count: &mut usize) -> Result<()> {
        match step {
            Step::Delete(id) => {
                let removed = id.clone();
                let is_removed =
                    self.edit(move |_, index| Ok(index.cloud.removed.contains(&removed)));
                if is_removed.await? {
                    self.account.delete_cloud_skin(&id).await?;
                    *count -= 1;
                    self.forget(id).await?;
                }
                Ok(())
            }
            Step::Forget(id) if self.known.has(&id) => self.forget(id).await,
            Step::Forget(_) => Ok(()),
            Step::Download(there) => self.download(there).await,
            Step::Link { .. } | Step::Take { .. } | Step::Send { .. } => {
                match self.settle(step).await? {
                    Some(change) => self.send(change).await,
                    None => Ok(()),
                }
            }
        }
    }

    async fn download(&self, there: CloudSkin) -> Result<()> {
        // It may be gone since the list was read.
        let Some(image) = self.account.cloud_skin_image(&there.id).await? else {
            return Ok(());
        };
        self.edit(move |skins, index| {
            if !index.cloud.removed.contains(&there.id) {
                let kept = skins.add_to(index, &there.name, &image, Some(there.model))?;
                let link = Link::new(&there, &kept.file);
                index.cloud.links.insert(there.id, link);
            }
            Ok(())
        })
        .await
    }

    /// Does what `step` is about to the file that has the skin now, as far as
    /// that is still to be done, and returns what is to be sent.
    async fn settle(&self, step: Step) -> Result<Option<ToSend>> {
        self.edit(move |skins, index| {
            let (Step::Link { file, there }
            | Step::Take { file, there, .. }
            | Step::Send { file, there, .. }) = &step
            else {
                return Ok(None);
            };
            let here = match skins.here(file.clone(), index) {
                Ok(here) if here.id == there.id => vec![here],
                _ => skins.all_here(index)?,
            };
            let mut now = steps_for(&here, &index.cloud, there).into_iter();
            match now.find(|now| discriminant(now) == discriminant(&step)) {
                Some(Step::Link { file, there }) => {
                    let change = SkinChange {
                        model: Some(there.model),
                        ..SkinChange::default()
                    };
                    let kept = skins.change_in(index, file, change)?;
                    let link = Link::new(&there, &kept.file);
                    index.cloud.links.insert(there.id, link);
                }
                Some(Step::Take {
                    file,
                    there,
                    name,
                    model,
                }) => {
                    let change = SkinChange {
                        name: name.then(|| there.name.clone()),
                        model: model.then_some(there.model),
                        cape: None,
                    };
                    let kept = skins.change_in(index, file, change)?;
                    if let Some(link) = index.cloud.links.get_mut(&there.id) {
                        if name {
                            link.name = there.name;
                            link.kept_as = kept.name().to_string();
                        }
                        link.model = there.model;
                    }
                }
                Some(Step::Send {
                    file,
                    there,
                    name,
                    model,
                }) => {
                    return Ok(Some(ToSend {
                        id: there.id,
                        kept_as: name_of(&file).to_string(),
                        name,
                        model,
                    }));
                }
                _ => {}
            }
            Ok(None)
        })
        .await
    }

    async fn send(&self, change: ToSend) -> Result<()> {
        let ToSend {
            id,
            kept_as,
            name,
            model,
        } = change;
        let sent = self
            .account
            .change_cloud_skin(&id, name.as_deref(), model)
            .await?;
        // It may be gone since the list was read.
        let Some(there) = sent else {
            return Ok(());
        };
        self.edit(move |_, index| {
            // Only what was sent, so that another change there isn't missed.
            if let Some(link) = index.cloud.links.get_mut(&id) {
                if name.is_some() {
                    link.name = there.name;
                    link.kept_as = kept_as;
                }
                if model.is_some() {
                    link.model = there.model;
                }
            }
            Ok(())
        })
        .await
    }
}

/// A change to a skin of the account's.
struct ToSend {
    id: SkinId,
    /// What the skin is called here.
    kept_as: String,
    name: Option<String>,
    model: Option<SkinModel>,
}
