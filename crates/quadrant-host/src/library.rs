//! When favorites, notes and tags are synced with the Quadrant ID. Core's
//! `account::library` says what a sync does. This decides for whom, as
//! [`crate::minecraft`] does for skins: a sync is about the account that was
//! signed in when it began, or it ends.
//!
//! The background work syncs when it starts, a moment after something was
//! written or a modpack was linked, and every two minutes. A process without
//! that work calls [`QuadrantHost::sync_library`] by itself.
//!
//! The notes about mods that were deleted long ago go whether or not anybody is
//! signed in.

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use quadrant_core::{
    Result,
    account::library::{Library, Place, SyncFor, Synced, Unsent},
    error::{ErrorCode, is_signed_out},
    events::HostEvent,
    models::ModSource,
    modpacks::items::PackItem,
    pack_dir::PackDir,
    ports::{EventSink as _, SettingsStore as _},
    settings::{LIBRARY_OF, SYNC_LIBRARY, WhyOff},
};
use tokio::{
    sync::{Mutex as AsyncMutex, Notify, broadcast::error::RecvError},
    time::{sleep, timeout},
};

use crate::{
    QuadrantHost,
    config_store::ConfigStore,
    events::Events,
    keyring::{Account, LAST_LOGIN},
};

const INTERVAL: Duration = Duration::from_secs(120);
/// How often old notes are looked for.
const TIDY_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// So that several changes one after another are synced together.
const AFTER_A_CHANGE: Duration = Duration::from_secs(3);
/// Signing out and the end of a command wait this long for the account to get the last changes.
const LAST_SYNC_TIMEOUT: Duration = Duration::from_secs(5);

/// What the last sync found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LibraryState {
    /// Whether the API has a library, once it has said so. Nothing may be said of
    /// syncing before that, or at one from before the library.
    pub is_there: Option<bool>,
    pub unsent: Unsent,
    /// Why it is off, unless the user turned it off.
    pub why_off: Option<WhyOff>,
}

/// Where else the notes of a modpack and its mods are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesPlace {
    /// Nowhere, and nobody has a say in that here.
    OnlyHere,
    /// Nowhere until the modpack is in the user's Quadrant Sync.
    OnlyHereUntilSynced,
    /// Nowhere until the next sync, or for as long as the account is full.
    OnlyHereSoFar,
    /// With the Quadrant ID.
    Synced,
}

pub(crate) struct LibrarySync {
    account: Arc<Account>,
    config: ConfigStore,
    events: Events,
    library: Library,
    syncing: AsyncMutex<()>,
    changed: Notify,
    /// Whether something was changed since the last sync began.
    is_pending: AtomicBool,
    state: Mutex<LibraryState>,
}

impl LibrarySync {
    pub(crate) fn new(account: Arc<Account>, config: ConfigStore, events: Events) -> Self {
        Self {
            library: Library::new(config.folder()),
            account,
            config,
            events,
            syncing: AsyncMutex::default(),
            changed: Notify::new(),
            is_pending: AtomicBool::new(false),
            state: Mutex::default(),
        }
    }

    /// Has the background work sync soon.
    pub(crate) fn changed(&self) {
        self.is_pending.store(true, Ordering::SeqCst);
        self.changed.notify_one();
    }

    pub(crate) async fn keep_synced(&self) {
        loop {
            if !self.is_on() && self.state().is_there.is_none() {
                self.look().await;
            }
            match self.sync().await {
                Err(error) if is_signed_out(&error) => log::debug!("Nobody's library to sync"),
                Err(error) => log::warn!("Couldn't sync the favorites and notes: {error:#}"),
                Ok(()) => {}
            }
            tokio::select! {
                () = self.wait_for_a_change() => {}
                () = sleep(INTERVAL) => {}
            }
        }
    }

    pub(crate) async fn keep_tidy(&self) {
        loop {
            self.tidy().await;
            sleep(TIDY_INTERVAL).await;
        }
    }

    /// Deletes the notes about mods that left their modpack long ago.
    async fn tidy(&self) {
        let (library, config) = (self.library.clone(), self.config.clone());
        let tidy =
            move || library.delete_old_notes(&config.minecraft_folder()?, chrono::Utc::now());
        let tidied = tokio::task::spawn_blocking(tidy).await;
        if let Err(error) = tidied.map_err(Into::into).flatten() {
            log::warn!("Couldn't look for old notes: {error:#}");
        }
    }

    async fn wait_for_a_change(&self) {
        let mut events = self.events.subscribe();
        let linked = async {
            loop {
                match events.recv().await {
                    Ok(HostEvent::SyncedModpacksChanged { .. }) => break,
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => std::future::pending().await,
                }
            }
        };
        tokio::select! {
            () = self.changed.notified() => {}
            () = linked => {}
        }
        while timeout(AFTER_A_CHANGE, self.changed.notified())
            .await
            .is_ok()
        {}
    }

    /// Finds out whether the API has a library while the switch for it is off,
    /// which only shows where there is one.
    async fn look(&self) {
        let looked = match self.account.pinned() {
            Ok(account) => self.library.look(&account).await,
            Err(error) => Err(error),
        };
        let is_there = match looked {
            Ok(()) => true,
            Err(error) if is_unavailable(&error) => false,
            Err(error) => return log::debug!("Couldn't ask about the library: {error:#}"),
        };
        self.tell(LibraryState {
            is_there: Some(is_there),
            ..LibraryState::default()
        });
    }

    fn is_on(&self) -> bool {
        self.config.get(&SYNC_LIBRARY).unwrap_or(false)
    }

    /// Does nothing while the user has it turned off.
    async fn sync(&self) -> Result<()> {
        if !self.is_on() {
            return Ok(());
        }
        // Before waiting for another sync, during which somebody else can sign in.
        let login = self.config.get(&LAST_LOGIN)?;
        let is_current = {
            let (account, config, login) =
                (self.account.clone(), self.config.clone(), login.clone());
            move || {
                account.is_signed_in().unwrap_or(false)
                    && config.get(&LAST_LOGIN).is_ok_and(|last| last == login)
                    && config.get(&SYNC_LIBRARY).unwrap_or(false)
            }
        };
        let sync_for = SyncFor {
            settings: self.config.clone(),
            mc_folder: self.config.minecraft_folder()?,
            login: login.unwrap_or_default(),
            is_current,
            now: chrono::Utc::now(),
        };
        let _syncing = self.syncing.lock().await;
        self.is_pending.store(false, Ordering::SeqCst);
        let mut is_renewed = false;
        let synced = loop {
            let account = self.account.pinned()?;
            let synced = self.library.sync(&account, sync_for.clone()).await;
            let failed = match &synced {
                Ok(synced) => synced.failed.as_ref(),
                Err(error) => Some(error),
            };
            let is_over = failed.is_some_and(is_signed_out);
            if !is_over || is_renewed || !(sync_for.is_current)() {
                break synced;
            }
            // Its token ran out. Doing it all again is fine, since what is done
            // already is skipped.
            self.account.refresh().await?;
            is_renewed = true;
        };
        self.note(&synced);
        match synced.and_then(|synced| synced.failed.map_or(Ok(()), Err)) {
            Err(error) if is_unavailable(&error) => {
                log::debug!("The API keeps no favorites and notes: {error:#}");
                Ok(())
            }
            synced => synced,
        }
    }

    /// Keeps what came of a sync, and tells whoever shows something of it.
    fn note(&self, synced: &Result<Synced>) {
        let found = match synced {
            Ok(synced) => LibraryState {
                is_there: Some(true),
                unsent: synced.unsent,
                why_off: None,
            },
            Err(error) if is_unavailable(error) => LibraryState {
                is_there: Some(false),
                ..LibraryState::default()
            },
            // It says nothing about the API or what it takes.
            Err(_) => self.state(),
        };
        if let Ok(Synced {
            why_off: Some(why), ..
        }) = synced
        {
            log::info!("Stopped syncing favorites and notes: {why:?}");
            let key = SYNC_LIBRARY.key.to_string();
            self.events.publish(HostEvent::SettingChanged(key));
        }
        let is_changed = synced.as_ref().is_ok_and(|synced| synced.is_changed);
        if self.set_state(found) || is_changed {
            self.events.publish(HostEvent::LibraryChanged);
        }
    }

    fn tell(&self, state: LibraryState) {
        if self.set_state(state) {
            self.events.publish(HostEvent::LibraryChanged);
        }
    }

    pub(crate) fn state(&self) -> LibraryState {
        let found = *self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let of = self.config.get(&LIBRARY_OF).unwrap_or_default();
        LibraryState {
            why_off: of.why_off.filter(|_| !self.is_on()),
            ..found
        }
    }

    fn set_state(&self, state: LibraryState) -> bool {
        let mut known = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut *known, state) != state
    }

    /// Gives the account what was changed here since the last sync, before a
    /// sign-out or the end of the process. That goes on whatever comes of this.
    pub(crate) async fn sync_in_time(&self) {
        match timeout(LAST_SYNC_TIMEOUT, self.sync()).await {
            Ok(Err(error)) if !is_signed_out(&error) => {
                log::warn!("The account lacks the last favorites and notes: {error:#}");
            }
            Ok(_) => {}
            Err(_) => log::warn!("The account lacks the last favorites and notes: no answer"),
        }
    }

    /// Forgets what the last sync found, for when nobody is signed in any more or
    /// it is off. What the account had stays known: if the same one is synced
    /// again, that tells what was changed and deleted meanwhile.
    pub(crate) fn stopped(&self) {
        // What the API is doesn't depend on who is signed in.
        let is_there = self.state().is_there;
        self.set_state(LibraryState {
            is_there,
            ..LibraryState::default()
        });
    }

    async fn clear(&self) -> Result<()> {
        // No sync of this process puts anything back.
        let _syncing = self.syncing.lock().await;
        let cleared = self.library.clear(&*self.account, &self.config).await;
        let key = SYNC_LIBRARY.key.to_string();
        self.events.publish(HostEvent::SettingChanged(key));
        cleared
    }

    pub(crate) fn is_signed_in(&self) -> bool {
        self.account.is_signed_in().unwrap_or(false)
    }

    fn place_of(&self, pack: &PackDir, item: Option<&PackItem>) -> Result<NotesPlace> {
        if !self.is_on() || self.state().is_there == Some(false) || !self.is_signed_in() {
            return Ok(NotesPlace::OnlyHere);
        }
        let mc_folder = self.config.minecraft_folder()?;
        Ok(match self.library.place_of(&mc_folder, pack, item) {
            Place::Never => NotesPlace::OnlyHere,
            Place::NotLinked => NotesPlace::OnlyHereUntilSynced,
            Place::NotYet => NotesPlace::OnlyHereSoFar,
            Place::Account => NotesPlace::Synced,
        })
    }
}

fn is_unavailable(error: &quadrant_core::Error) -> bool {
    ErrorCode::classify(error) == Some(ErrorCode::LibraryUnavailable)
}

impl QuadrantHost {
    /// Brings favorites, notes and tags in line with the Quadrant ID, if the
    /// user has that on. At an API from before that it does nothing, which
    /// [`Self::library_state`] tells.
    pub async fn sync_library(&self) -> Result<()> {
        self.inner.library.tidy().await;
        self.inner.library.sync().await
    }

    pub fn library_state(&self) -> LibraryState {
        self.inner.library.state()
    }

    /// Deletes all favorites, notes and tags from the Quadrant ID and turns
    /// syncing them off. Every computer keeps its own, and stops syncing too.
    pub async fn clear_library(&self) -> Result<()> {
        self.inner.library.clear().await
    }

    /// [`Self::sync_library`] after something was changed, for a process that
    /// soon ends. What doesn't get to the account in time does with the next
    /// sync.
    pub async fn sync_changed_library(&self) {
        let library = &self.inner.library;
        if library.is_pending.load(Ordering::SeqCst) && library.is_signed_in() {
            library.sync_in_time().await;
        }
    }

    /// Where the note of `modpack`, or of the mod `item` in it, is besides here.
    pub fn place_of_notes(&self, modpack: &str, item: Option<&PackItem>) -> Result<NotesPlace> {
        let is_from_nowhere = match item {
            None => false,
            Some(PackItem::Mod { source, .. }) => *source == ModSource::Online,
            Some(PackItem::File(_)) => true,
        };
        if is_from_nowhere {
            return Ok(NotesPlace::OnlyHere);
        }
        self.inner.library.place_of(&self.pack_dir(modpack)?, item)
    }
}

#[cfg(test)]
mod tests;
