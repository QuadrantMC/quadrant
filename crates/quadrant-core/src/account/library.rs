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
mod mark;
mod memory;
mod old_notes;
mod plan;
#[cfg(test)]
mod tests;

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use chrono::{DateTime, Utc};
use cloud::CloudLibrary;
use here::{Here, is_synced_copy, settle_favorites};
use item::{Item, Key};
use memory::Memory;
use plan::Plan;

use crate::{
    Error, Result,
    account::client::AccountClient,
    error::ErrorCode,
    fs::lock_file,
    models::ModNote,
    modpacks::items::PackItem,
    pack_dir::{PackDir, lock_packs},
    ports::{SecretStore, SettingsStore},
    settings::{LIBRARY_OF, LibraryOf, SYNC_LIBRARY, WhyOff},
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
    /// Another one for every sign-in.
    pub login: String,
    /// Whether the same account is still signed in, and a sync still wanted.
    pub is_current: F,
    /// By the clock of this computer.
    pub now: DateTime<Utc>,
}

/// Where a note is besides here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Nowhere, since no other computer could tell what it is about.
    Never,
    /// Nowhere while the modpack isn't in the account's Quadrant Sync.
    NotLinked,
    /// Nowhere, or another one is there.
    NotYet,
    Account,
}

#[derive(Debug, Default)]
pub struct Synced {
    /// Whether a favorite or a note here is another now.
    pub is_changed: bool,
    /// Why this turned syncing off and did nothing else.
    pub why_off: Option<WhyOff>,
    pub unsent: Unsent,
    /// Why the account lacks some of what is here. What others changed is here
    /// all the same.
    pub failed: Option<Error>,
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

    /// Asks whether the API has a library at all, which fails with
    /// [`ErrorCode::LibraryUnavailable`] at one from before that.
    pub async fn look<S: SecretStore>(&self, account: &AccountClient<S>) -> Result<()> {
        self.cloud(account).await.map(drop)
    }

    /// Where the note of `pack`, or of the mod `item` in it, is after the last
    /// sync.
    pub fn place_of(&self, mc_folder: &Path, pack: &PackDir, item: Option<&PackItem>) -> Place {
        let Some(id) = pack.sync_info().and_then(|link| link.modpack_id) else {
            return Place::NotLinked;
        };
        let key = match item {
            None => Some(Key::modpack(&id)),
            Some(PackItem::Mod { source, id: of }) => Key::of_mod(&id, source, of),
            Some(PackItem::File(_)) => None,
        };
        let Some(key) = key.filter(|_| is_synced_copy(mc_folder, pack, &id)) else {
            return Place::Never;
        };
        let memory = self.memory().unwrap_or_default();
        if memory.not_ours.contains(&id) {
            return Place::NotLinked;
        }
        let notes = pack.notes();
        let of_mod = |it: &ModNote| Key::of_mod(&id, &it.source, &it.id).as_ref() == Some(&key);
        let note = match item {
            None => Some(notes.pack),
            Some(_) => notes.mods.into_iter().find(of_mod).map(|it| it.note),
        };
        let there = memory.items().remove(&key).map(|known| known.item);
        match !memory.account.is_empty() && there == note.and_then(Item::note) {
            true => Place::Account,
            false => Place::NotYet,
        }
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
        if !(sync_for.is_current)() {
            return Err(ErrorCode::SignedOut.into());
        }
        let of = sync_for.settings.get(&LIBRARY_OF)?;
        let why_off = why_off(&of, &memory, &there);
        let is_asked = of.asked.as_ref() == Some(&sync_for.login);
        if let Some(why) = why_off.filter(|_| !is_asked) {
            return self.turn_off(sync_for, of, why).map(Some);
        }
        let of_account = match memory.is_of(&there) {
            true => memory.clone(),
            false => Memory::default(),
        };
        let mut here = {
            let (settings, mc_folder) = (sync_for.settings.clone(), sync_for.mc_folder.clone());
            let now = sync_for.now;
            let read = move || {
                let lock = lock_packs(&mc_folder)?;
                Here::read(&lock, &mc_folder, &settings.entries()?, now)
            };
            tokio::task::spawn_blocking(read).await??
        };
        let mut plan = Plan::of(&here, &there, &of_account);
        let mut not_ours = of_account.not_ours.clone();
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
            // The settings are others, or were lost, and the modpacks the same.
            let owners = here.packs.values().filter_map(|pack| pack.owner.as_ref());
            if !is_asked && { owners }.any(|owner| *owner != there.account_id) {
                return self.turn_off(sync_for, of, WhyOff::OtherAccount).map(Some);
            }
        }

        if !plan.telling.is_empty() {
            let (mc_folder, asked) = (sync_for.mc_folder.clone(), plan.telling);
            let find = move || -> Result<Here> {
                here.find_silent(&lock_packs(&mc_folder)?, &asked);
                Ok(here)
            };
            here = tokio::task::spawn_blocking(find).await??;
            plan = Plan::of(&here, &there, &of_account);
        }

        if of.account != there.account_id {
            // Before the account has any of it.
            let account = there.account_id.clone();
            let of = LibraryOf { account, ..of };
            sync_for.settings.set(&LIBRARY_OF, of)?;
        }
        let changes = std::mem::take(&mut plan.changes);
        let sent = plan.send(account, changes).await;
        if sent.has_conflicts && sent.failed.is_none() {
            return Ok(None);
        }
        let unsent = plan.unsent;
        let mut after = Memory::of(&there, not_ours);
        after.revision = after.revision.max(sent.revision);
        after.invalid = std::mem::take(&mut plan.invalid);
        let keep = {
            let (library, sync_for) = (self.clone(), sync_for.clone());
            move || library.keep(&sync_for, &memory, after, &here, plan)
        };
        let is_changed = tokio::task::spawn_blocking(keep).await??;
        Ok(is_changed.map(|is_changed| Synced {
            is_changed,
            why_off: None,
            unsent,
            failed: sent.failed,
        }))
    }

    fn turn_off<C: SettingsStore, F>(
        &self,
        sync_for: &SyncFor<C, F>,
        of: LibraryOf,
        why: WhyOff,
    ) -> Result<Synced> {
        let why_off = Some(why);
        sync_for.settings.edit(|values| {
            SYNC_LIBRARY.write(values, false);
            LIBRARY_OF.write(values, LibraryOf { why_off, ..of });
        })?;
        if why == WhyOff::Cleared {
            self.forget()?;
        }
        Ok(Synced {
            why_off,
            ..Synced::default()
        })
    }

    /// The account's library, which isn't sent again while it is the same.
    async fn cloud<S: SecretStore>(&self, account: &AccountClient<S>) -> Result<CloudLibrary> {
        let token = account.access_token()?;
        let last = {
            let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
            let of_it = last.as_ref().filter(|(of, _)| *of == token);
            of_it.map(|(_, library)| library.clone())
        };
        let library = account.library(last).await?;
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
            told,
            before: mut remembered,
            ..
        } = plan;
        let _lock = self.lock()?;
        if !(sync_for.is_current)() {
            return Err(ErrorCode::SignedOut.into());
        }
        if self.memory()? != *before {
            return Ok(None);
        }
        let packs = lock_packs(&sync_for.mc_folder)?;
        let now = Here::read(
            &packs,
            &sync_for.mc_folder,
            &sync_for.settings.entries()?,
            sync_for.now,
        )?;
        let mut is_changed = false;
        for (id, pack) in &here.packs {
            let whose = (id.as_str(), after.account.as_str());
            match pack.settle(&packs, &now, whose, (&outcomes, &told), &mut known) {
                Ok(changed) => is_changed |= changed,
                Err(error) => {
                    log::warn!("Couldn't keep the synced notes of a modpack: {error:#}");
                    let of_it = |key: &Key| key.modpack_id() == Some(id);
                    known.retain(|key, _| !of_it(key));
                    known.extend(remembered.extract_if(.., |key, _| of_it(key)));
                }
            }
        }
        drop(packs);
        sync_for.settings.edit(|values| {
            is_changed |= settle_favorites(values, &outcomes, &known);
            let of = LIBRARY_OF.read(values);
            if of.asked.is_some() || of.why_off.is_some() {
                let account = of.account;
                let of = LibraryOf {
                    account,
                    ..LibraryOf::default()
                };
                LIBRARY_OF.write(values, of);
            }
        })?;
        after.remember(&known);
        if after != *before {
            after.write(&self.file())?;
        }
        Ok(Some(is_changed))
    }
}

/// Why nothing of this computer may go to the account by itself. After a backup
/// of the server was brought back, a deletion that it has is from before what
/// the user synced since.
fn why_off(of: &LibraryOf, memory: &Memory, there: &CloudLibrary) -> Option<WhyOff> {
    // The settings can have been lost.
    let mut last = [&of.account, &memory.account].into_iter();
    let last = last.find(|account| !account.is_empty());
    if last.is_some_and(|last| *last != there.account_id) {
        return Some(WhyOff::OtherAccount);
    }
    let cleared = there.cleared?;
    let is_cleared = match memory.account == there.account_id {
        true => memory.is_of(there) && memory.is_older_than(cleared),
        false => there.items.is_empty(),
    };
    is_cleared.then_some(WhyOff::Cleared)
}
