//! Keeping skins of the library with the Quadrant ID, for every computer. Core's
//! `account::minecraft::skins` says what a sync does. This decides for whom: a
//! sync is about the account that was signed in when it was asked for, or it
//! ends.
//!
//! A frontend calls [`Minecraft::sync_skins`] when it shows the skins and after
//! every change to one that is synced. What was synced last time is known
//! without a network, by `Skin::is_synced` in the library.

use std::time::Duration;

use quadrant_core::{
    account::minecraft::{
        cloud_skins::SkinId,
        skins::{SkinRef, SkinSyncError, SyncChange, SyncedSkins},
    },
    error::is_signed_out,
    ports::SettingsStore as _,
};

use super::Minecraft;
use crate::keyring::LAST_LOGIN;

/// Signing out waits this long for the account to delete what was deleted here.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

impl Minecraft {
    /// Brings the library and the account in line. The library can have other
    /// files and names afterwards, so it is to be listed again.
    pub async fn sync_skins(&self) -> Result<SyncedSkins, SkinSyncError> {
        self.sync(SyncChange::Nothing).await
    }

    /// Has the account keep `skin` from now on, then does what
    /// [`Self::sync_skins`] does. Fails with [`SkinSyncError::LimitReached`]
    /// when the account may keep no more.
    pub async fn start_syncing_skin(&self, skin: &SkinRef) -> Result<SyncedSkins, SkinSyncError> {
        self.sync(SyncChange::Start(skin.clone())).await
    }

    /// Has the account no longer keep `skin`, then does what
    /// [`Self::sync_skins`] does. Every computer keeps the skin.
    pub async fn stop_syncing_skin(&self, skin: &SkinId) -> Result<SyncedSkins, SkinSyncError> {
        self.sync(SyncChange::Stop(skin.clone())).await
    }

    /// Has the account delete the synced skins that were deleted here while it
    /// couldn't be reached, before a sign-out forgets which. That goes on
    /// whatever comes of this.
    pub(crate) async fn send_deleted_skins(&self) {
        let send = async || self.skins.send_deleted(&self.account.pinned()?).await;
        let sent = tokio::time::timeout(SEND_TIMEOUT, async {
            match send().await {
                Err(error) if is_signed_out(&error) => {
                    self.account.refresh().await?;
                    send().await
                }
                sent => sent,
            }
        });
        match sent.await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log::warn!("The account keeps a skin deleted here: {error:#}"),
            Err(_) => log::warn!("The account keeps a skin deleted here: no answer in time"),
        }
    }

    async fn sync(&self, change: SyncChange) -> Result<SyncedSkins, SkinSyncError> {
        // Before waiting for another sync, during which somebody else can sign in.
        let login = self.config.get(&LAST_LOGIN)?;
        let is_current = {
            let (account, config) = (self.account.clone(), self.config.clone());
            move || {
                account.is_signed_in().unwrap_or(false)
                    && config.get(&LAST_LOGIN).is_ok_and(|last| last == login)
            }
        };
        let _syncing = self.syncing.lock().await;
        let mut is_renewed = false;
        loop {
            let account = self.account.pinned()?;
            let synced = self
                .skins
                .sync(&account, change.clone(), is_current.clone())
                .await;
            match synced {
                // Its token ran out. Doing it all again is fine, since what is
                // done already is skipped.
                Err(SkinSyncError::Failed(error))
                    if is_signed_out(&error) && !is_renewed && is_current() =>
                {
                    self.account.refresh().await?;
                    is_renewed = true;
                }
                synced => return synced,
            }
        }
    }
}
