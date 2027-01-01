//! When favorites, notes and tags are synced with the Quadrant ID. Core's
//! `account::library` says what a sync does. This decides for whom, as
//! [`crate::minecraft`] does for skins: a sync is about the account that was
//! signed in when it began, or it ends.
//!
//! The background work syncs when it starts, a moment after something was
//! written or a modpack was linked, and every two minutes. A process without
//! that work calls [`QuadrantHost::sync_library`] by itself.

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use quadrant_core::{
    Result,
    account::library::{Library, SyncFor, Synced, Unsent},
    error::{ErrorCode, is_signed_out},
    events::HostEvent,
    models::ModSource,
    modpacks::items::PackItem,
    ports::{EventSink as _, SettingsStore as _},
    settings::SYNC_LIBRARY,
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
/// So that several changes one after another are synced together.
const AFTER_A_CHANGE: Duration = Duration::from_secs(3);
/// Signing out and the end of a command wait this long for the account to get the last changes.
const LAST_SYNC_TIMEOUT: Duration = Duration::from_secs(5);

/// What the last sync found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LibraryState {
    /// The API is from before the library, so nothing may be said of it.
    pub is_unavailable: bool,
    pub unsent: Unsent,
}

/// Where else the notes of a modpack and its mods are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesPlace {
    /// Nowhere, and nobody has a say in that here.
    OnlyHere,
    /// Nowhere until the modpack is in the user's Quadrant Sync.
    OnlyHereUntilSynced,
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
        };
        let _syncing = self.syncing.lock().await;
        self.is_pending.store(false, Ordering::SeqCst);
        let mut is_renewed = false;
        let synced = loop {
            let account = self.account.pinned()?;
            match self.library.sync(&account, sync_for.clone()).await {
                // Its token ran out. Doing it all again is fine, since what is
                // done already is skipped.
                Err(error) if is_signed_out(&error) && !is_renewed && (sync_for.is_current)() => {
                    self.account.refresh().await?;
                    is_renewed = true;
                }
                synced => break synced,
            }
        };
        self.note(&synced);
        match synced {
            Err(error) if is_unavailable(&error) => {
                log::debug!("The API keeps no favorites and notes: {error:#}");
                Ok(())
            }
            synced => synced.map(drop),
        }
    }

    /// Keeps what came of a sync, and tells whoever shows something of it.
    fn note(&self, synced: &Result<Synced>) {
        let found = match synced {
            Ok(synced) => LibraryState {
                is_unavailable: false,
                unsent: synced.unsent,
            },
            Err(error) if is_unavailable(error) => LibraryState {
                is_unavailable: true,
                unsent: Unsent::default(),
            },
            // It says nothing about the API or what it takes.
            Err(_) => self.state(),
        };
        if let Ok(synced) = synced
            && synced.is_cleared
        {
            log::info!("The favorites and notes were deleted from the Quadrant ID");
            let key = SYNC_LIBRARY.key.to_string();
            self.events.publish(HostEvent::SettingChanged(key));
        }
        let is_changed = synced.as_ref().is_ok_and(|synced| synced.is_changed);
        if self.set_state(found) || is_changed {
            self.events.publish(HostEvent::LibraryChanged);
        }
    }

    pub(crate) fn state(&self) -> LibraryState {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// Forgets what the account had. Everything here stays.
    pub(crate) fn forget(&self) -> Result<()> {
        self.set_state(LibraryState::default());
        self.library.forget()
    }

    async fn clear(&self) -> Result<()> {
        // No sync of this process puts anything back.
        let _syncing = self.syncing.lock().await;
        let cleared = self.library.clear(&*self.account, &self.config).await;
        let key = SYNC_LIBRARY.key.to_string();
        self.events.publish(HostEvent::SettingChanged(key));
        cleared
    }

    fn place_of(&self, modpack_id: Option<&str>) -> NotesPlace {
        if !self.is_on()
            || self.state().is_unavailable
            || !self.account.is_signed_in().unwrap_or(false)
        {
            return NotesPlace::OnlyHere;
        }
        match modpack_id {
            Some(id) if !self.library.is_not_ours(id) => NotesPlace::Synced,
            _ => NotesPlace::OnlyHereUntilSynced,
        }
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
        if library.is_pending.load(Ordering::SeqCst)
            && library.account.is_signed_in().unwrap_or(false)
        {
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
        let link = self.pack_dir(modpack)?.sync_info();
        let id = link.and_then(|link| link.modpack_id);
        Ok(self.inner.library.place_of(id.as_deref()))
    }
}

#[cfg(test)]
mod tests;
