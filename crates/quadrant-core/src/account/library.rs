//! Keeping favorites, notes and tags with the Quadrant ID, for every computer.
//! They are the account's own: no member of a synced modpack sees what another
//! one wrote about it.
//!
//! An [`item`] goes by a name that is the same everywhere. That is why the notes
//! of a modpack follow once it is in Quadrant Sync, and those of a mod that no
//! provider has never do.
//!
//! A sync compares three things: what is [`here`], what the account has
//! ([`cloud`]), and what it had when this computer last looked ([`memory`]). What
//! follows is a [`plan`], made without the network. Nothing here changes before the
//! account has answered everything, and what the user does meanwhile is merged
//! once more. Whatever goes wrong in between leaves both sides as they are or
//! only brings them together later, and deletes nothing.

pub mod cloud;
mod here;
mod item;
mod memory;
mod plan;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use cloud::CloudLibrary;
use here::{Here, settle_favorites};
use memory::Memory;
use plan::Plan;

use crate::{
    Result,
    account::client::AccountClient,
    error::ErrorCode,
    fs::lock_file,
    pack_dir::lock_packs,
    ports::{SecretStore, SettingsStore},
    settings::SYNC_LIBRARY,
};

/// How often a sync starts again because somebody else changed something.
const ROUNDS: usize = 5;

/// What this computer knows of the account's library. Clones share it.
#[derive(Clone)]
pub struct Library {
    folder: PathBuf,
    /// The last answer, and the token it was for. An ETag is only good for the
    /// account that it came from.
    last: Arc<Mutex<Option<(String, CloudLibrary)>>>,
}

/// Who a sync is for, and where the favorites and notes are.
#[derive(Clone)]
pub struct SyncFor<C, F> {
    pub settings: C,
    pub mc_folder: PathBuf,
    /// Whether the same account is still signed in, and a sync still wanted.
    pub is_current: F,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Synced {
    /// Whether a favorite or a note here is another now.
    pub is_changed: bool,
    /// Whether the user deleted everything from the account on another computer,
    /// so that this one no longer syncs either.
    pub is_cleared: bool,
    pub unsent: Unsent,
}

/// What is only here because the account doesn't take it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unsent {
    /// Whether the account keeps as much as it may.
    pub is_full: bool,
    /// How many notes are too long or have too many tags.
    pub too_long: usize,
}

impl Library {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            folder: data_dir.to_path_buf(),
            last: Arc::default(),
        }
    }

    fn file(&self) -> PathBuf {
        self.folder.join("library.json")
    }

    /// Held for every change to what is remembered, and never while the network
    /// is waited for.
    fn lock(&self) -> Result<std::fs::File> {
        Ok(lock_file(&self.folder.join("library.lock"))?)
    }

    fn memory(&self) -> Result<Memory> {
        Memory::read(&self.file())
    }

    /// Whether the last sync found that the account isn't a member of the
    /// synced modpack `id`, which keeps its notes here.
    pub fn is_not_ours(&self, id: &str) -> bool {
        self.memory()
            .is_ok_and(|memory| memory.not_ours.contains(id))
    }

    /// Forgets what the account had. Favorites and notes stay, and the next sync
    /// brings both sides together.
    pub fn forget(&self) -> Result<()> {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = None;
        if !self.file().exists() {
            return Ok(());
        }
        let _lock = self.lock()?;
        match std::fs::remove_file(self.file()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// Deletes everything from the account and stops syncing. Every computer
    /// keeps what it has, and stops too when it hears of it.
    pub async fn clear<S: SecretStore>(
        &self,
        account: &AccountClient<S>,
        settings: &impl SettingsStore,
    ) -> Result<()> {
        account.clear_library().await?;
        settings.set(&SYNC_LIBRARY, false)?;
        self.forget()
    }

    /// Brings this computer and the account in line.
    ///
    /// `account` has to be [pinned](AccountClient::pinned), so that all of it is
    /// about one account. Once the sync isn't current any more, it fails with
    /// [`ErrorCode::SignedOut`] and changes nothing here.
    ///
    /// One at a time is enough in a process. Another process can sync meanwhile:
    /// whoever comes second starts again.
    pub async fn sync<S, C, F>(
        &self,
        account: &AccountClient<S>,
        sync_for: SyncFor<C, F>,
    ) -> Result<Synced>
    where
        S: SecretStore,
        C: SettingsStore + Clone + Send + 'static,
        F: Fn() -> bool + Clone + Send + 'static,
    {
        for _ in 0..ROUNDS {
            if let Some(synced) = self.round(account, &sync_for).await? {
                return Ok(synced);
            }
        }
        Err(ErrorCode::Busy.into())
    }

    /// `None` if somebody else changed something on either side meanwhile.
    async fn round<S, C, F>(
        &self,
        account: &AccountClient<S>,
        sync_for: &SyncFor<C, F>,
    ) -> Result<Option<Synced>>
    where
        S: SecretStore,
        C: SettingsStore + Clone + Send + 'static,
        F: Fn() -> bool + Clone + Send + 'static,
    {
        // Before the account is asked: what another process remembers after
        // that isn't in the answer, and would look deleted.
        let memory = self.memory()?;
        let there = self.cloud(account).await?;
        // A revision only grows. A lower one is from a backup of the server, which
        // lacks what came after it: that wasn't deleted by anybody.
        let is_same = memory.account == there.account_id && memory.revision <= there.revision;
        if is_same && there.cleared.is_some_and(|at| at > memory.revision) {
            if !(sync_for.is_current)() {
                return Err(ErrorCode::SignedOut.into());
            }
            sync_for.settings.set(&SYNC_LIBRARY, false)?;
            self.forget()?;
            return Ok(Some(Synced {
                is_cleared: true,
                ..Synced::default()
            }));
        }
        let of_account = match is_same {
            true => memory.items(),
            false => BTreeMap::new(),
        };
        let mut here = {
            let (settings, mc_folder) = (sync_for.settings.clone(), sync_for.mc_folder.clone());
            let read = move || {
                let lock = lock_packs(&mc_folder)?;
                Here::read(&lock, &mc_folder, &settings.entries()?)
            };
            tokio::task::spawn_blocking(read).await??
        };
        let mut plan = Plan::of(&here, &there, &of_account);
        let mut not_ours = match is_same {
            true => memory.not_ours.clone(),
            false => BTreeSet::new(),
        };
        not_ours.retain(|id| here.packs.contains_key(id));
        // After the library: of a modpack that the account leaves in between,
        // the notes would be missing there and not be taken for deleted.
        if plan.is_about_packs() {
            let joined = account.get_synced_modpacks(false, None).await?;
            let joined: BTreeSet<_> = joined.into_iter().map(|pack| pack.modpack_id).collect();
            let linked = here.packs.keys().filter(|id| !joined.contains(*id));
            not_ours = linked.cloned().collect();
            here.packs.retain(|id, _| joined.contains(id));
            plan = Plan::of(&here, &there, &of_account);
        }

        let changes = std::mem::take(&mut plan.changes);
        let Some(revision) = plan.send(account, changes).await? else {
            return Ok(None);
        };
        let unsent = plan.unsent;
        let revision = revision.max(there.revision);
        let after = Memory::of(there.account_id, revision, not_ours);
        let keep = {
            let (library, sync_for) = (self.clone(), sync_for.clone());
            move || library.keep(&sync_for, &memory, after, &here, plan)
        };
        let is_changed = tokio::task::spawn_blocking(keep).await??;
        Ok(is_changed.map(|is_changed| Synced {
            is_changed,
            is_cleared: false,
            unsent,
        }))
    }

    /// The account's library, which isn't sent again while it is the same.
    async fn cloud<S: SecretStore>(&self, account: &AccountClient<S>) -> Result<CloudLibrary> {
        let token = account.access_token()?;
        let last = {
            let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
            let of_it = last.as_ref().filter(|(of, _)| *of == token);
            of_it.map(|(_, library)| library.clone())
        };
        let etag = last.as_ref().and_then(|last| last.etag.as_deref());
        let Some(library) = account.library(etag).await? else {
            return Ok(last.ok_or(ErrorCode::BadResponse)?);
        };
        let kept = Some((token, library.clone()));
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = kept;
        Ok(library)
    }

    /// Does here what the sync came to, and remembers what the account has now.
    /// `None` if another process did meanwhile.
    fn keep<C: SettingsStore, F: Fn() -> bool>(
        &self,
        sync_for: &SyncFor<C, F>,
        before: &Memory,
        mut after: Memory,
        here: &Here,
        plan: Plan,
    ) -> Result<Option<bool>> {
        let Plan {
            outcomes,
            mut known,
            ..
        } = plan;
        let _lock = self.lock()?;
        // Whoever signs out does that before they wait for the lock to forget
        // this.
        if !(sync_for.is_current)() {
            return Err(ErrorCode::SignedOut.into());
        }
        if self.memory()? != *before {
            return Ok(None);
        }
        let packs = lock_packs(&sync_for.mc_folder)?;
        let now = Here::read(&packs, &sync_for.mc_folder, &sync_for.settings.entries()?)?;
        let mut is_changed = false;
        for (id, pack) in &here.packs {
            is_changed |= pack.settle(&packs, &now, id, &outcomes, &mut known)?;
        }
        drop(packs);
        sync_for.settings.edit(|values| {
            is_changed |= settle_favorites(values, &outcomes, &known);
        })?;
        after.remember(&known);
        if after != *before {
            after.write(&self.file())?;
        }
        Ok(Some(is_changed))
    }
}
