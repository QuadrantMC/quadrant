//! The Minecraft accounts connected to the signed-in Quadrant ID: connecting
//! them through the browser, their optional passwords, Minecraft sessions, and
//! the players' skins and capes. The skins that the user wants on every computer
//! are synced through the Quadrant ID.
//!
//! Core's [`account::minecraft`](quadrant_core::account::minecraft) says what
//! the API keeps. This module keeps three things of each on this computer:
//!
//! - the Minecraft session, only in memory
//! - who the player of the last session was, in the keyring, so that they can
//!   play without a network ([`Minecraft::player`])
//! - the key of a connection with a password, in the keyring, so that the
//!   password is asked for once per computer. With
//!   [`Minecraft::ask_every_time`] it is not kept, and every new session needs
//!   [`Minecraft::unlock`].
//!
//! It keeps the names in the keyring too that the user made up to play offline
//! with ([`Minecraft::add_offline_name`]). They are no accounts, and work only
//! while one that is connected has proven that the user owns the game.
//!
//! All are gone after signing out of Quadrant ID or signing in again. The
//! password itself is never kept.
//!
//! A frontend shows [`Minecraft::status`] and reads it again after each change
//! it asked for, whether that worked or not. Connecting an account again gives
//! it another connection. Whatever takes the id of one finds that one by the
//! old id too, so a page or a dialog can keep the id it was opened with.

mod connect;
mod kept;
mod player;
mod synced;
#[cfg(test)]
mod tests;
mod wardrobe;

use std::sync::Arc;

use quadrant_core::{
    account::minecraft::{
        Connection, ConnectionId, ConnectionStatus, MinecraftError, Protection, SealedSignIn,
        envelope::{DataKey, Envelope, EnvelopeError, Owner},
        secret::{Password, Secret},
        skins::Skins,
        xbox::{self, MinecraftSession, Profile},
    },
    error::ErrorCode,
};
use serde::Serialize;
use uuid::Uuid;

use crate::{
    config_store::ConfigStore,
    keyring::{Account, KeyringSecretStore},
};

pub use connect::{ConnectError, Lock};
use kept::{AccountKey, Kept};
pub use player::{NoPlayer, PlayAs, Player};
pub use wardrobe::{Outfit, Wardrobe};

/// How often a change of the password starts over because another computer
/// stored a renewed sign-in meanwhile.
const CHANGE_ATTEMPTS: usize = 3;

type Result<T, E = MinecraftError> = std::result::Result<T, E>;

/// What a frontend shows of the Minecraft accounts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MinecraftStatus {
    /// Whether the API offers Minecraft accounts at the moment. Without it
    /// connections can still be shown and disconnected.
    pub enabled: bool,
    /// The default one first.
    pub accounts: Vec<ConnectedAccount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectedAccount {
    #[serde(flatten)]
    pub connection: Connection,
    /// Whether the next session needs [`Minecraft::unlock`].
    pub password_needed: bool,
}

/// The connected Minecraft accounts and what this computer keeps of them.
pub struct Minecraft {
    account: Arc<Account>,
    user_agent: String,
    kept: Kept,
    skins: Skins,
    config: ConfigStore,
    /// Held by a sync of the skins.
    syncing: tokio::sync::Mutex<()>,
    /// Held by whatever renews or changes a connection. So callers that need
    /// a session at once wait for the same one.
    work: tokio::sync::Mutex<()>,
}

impl Minecraft {
    pub(crate) fn new(
        account: Arc<Account>,
        secrets: KeyringSecretStore,
        config: ConfigStore,
        skins: Skins,
        user_agent: String,
    ) -> Self {
        if let Err(error) = skins.tidy() {
            log::warn!("Couldn't tidy what is known of the skins: {error:#}");
        }
        Self {
            account,
            user_agent,
            kept: Kept::new(secrets, config.clone()),
            skins,
            config,
            syncing: tokio::sync::Mutex::default(),
            work: tokio::sync::Mutex::default(),
        }
    }

    /// What is connected, and which of it this computer needs the password of.
    /// An API from before Minecraft accounts counts as one that has them turned
    /// off.
    pub async fn status(&self) -> Result<MinecraftStatus> {
        let off = ConnectionStatus {
            enabled: false,
            connections: Vec::new(),
        };
        let status = match self.connections().await {
            Err(MinecraftError::Unavailable) => off,
            Err(MinecraftError::SignInAgain) if self.is_turned_off().await => off,
            status => status?,
        };
        self.describe(status).await
    }

    /// What the API has, after which nothing is kept here of what it hasn't.
    async fn connections(&self) -> Result<ConnectionStatus> {
        let changes = self.kept.changes();
        let status = self.account.minecraft_connections().await?;
        self.kept.follow(changes, &status.connections);
        Ok(status)
    }

    async fn describe(&self, status: ConnectionStatus) -> Result<MinecraftStatus> {
        let mut accounts = Vec::new();
        for connection in status.connections {
            let id = connection.id;
            let has_password = connection.protection == Protection::Password;
            let password_needed = has_password && self.kept.session(id).is_none() && {
                if status.enabled {
                    self.try_stored_key(id, connection.revision).await?;
                }
                self.kept.stored_key(id)?.is_none()
            };
            accounts.push(ConnectedAccount {
                connection,
                password_needed,
            });
        }
        Ok(MinecraftStatus {
            enabled: status.enabled,
            accounts,
        })
    }

    /// The connection `id` as the API has it now.
    async fn connection(&self, id: ConnectionId) -> Result<Connection> {
        let mut connections = self.connections().await?.connections.into_iter();
        connections
            .find(|connection| connection.id == id)
            .ok_or(MinecraftError::NotConnected)
    }

    /// Does `work` to the connection `id`. If that is gone, but another one took
    /// its player over, then to that one.
    ///
    /// The API deletes the older of two connections of a player, and only one
    /// that it knew the player of. So one that it never named is just gone,
    /// whoever else is connected.
    async fn at<T, F: Future<Output = Result<T>>>(
        &self,
        id: ConnectionId,
        work: impl Fn(ConnectionId) -> F,
    ) -> Result<T> {
        let gone = match work(id).await {
            Err(gone @ MinecraftError::NotConnected) => gone,
            done => return done,
        };
        let Some(player) = self.kept.named(id) else {
            return Err(gone);
        };
        let mut connections = self.connections().await?.connections.into_iter();
        match connections.find(|connection| connection.uuid == Some(player)) {
            Some(newer) => work(newer.id).await,
            None => Err(gone),
        }
    }

    /// Whether the API offers no Minecraft accounts, asked with a token that
    /// may not use them. Its status refuses such a token before saying so, and
    /// signing in again would get the user nothing.
    async fn is_turned_off(&self) -> bool {
        // No connection has this id, which such an API doesn't get to.
        let nobodys = ConnectionId(uuid::Uuid::nil());
        let sealed = self.account.sealed_minecraft_sign_in(nobodys).await;
        matches!(sealed, Err(MinecraftError::Unavailable))
    }

    /// Forgets the key here if another computer changed the password.
    async fn try_stored_key(&self, id: ConnectionId, revision: i64) -> Result<()> {
        let changes = self.kept.changes();
        if self.kept.key_fits(id, revision) {
            return Ok(());
        }
        let Some(key) = self.kept.stored_key(id)? else {
            return Ok(());
        };
        // The next session finds out what else can be wrong.
        if let Ok(sealed) = self.account.sealed_minecraft_sign_in(id).await {
            let opened = sealed.envelope.open(&key.key, &key.owner);
            let fits = !matches!(opened, Err(EnvelopeError::WrongKey));
            self.kept.tried_key(changes, id, sealed.revision, fits);
        }
        Ok(())
    }

    /// [`Self::store_profile`], where not being able to costs only the name on
    /// every computer until the next new session.
    async fn introduce(&self, profile: &Profile, connection: Connection) -> Connection {
        match self.store_profile(profile, &connection).await {
            Ok(Some(named)) => {
                // An older connection of the same Minecraft account is gone now.
                if let Err(error) = self.connections().await {
                    log::warn!("Couldn't see which Minecraft accounts are left: {error}");
                }
                return named;
            }
            // It can be another account's by now, or another computer was
            // faster.
            Ok(None) | Err(MinecraftError::Changed) => {}
            Err(error) => log::warn!("Couldn't store the Minecraft account's name: {error}"),
        }
        connection
    }

    /// Tells the API whose the connection is, if that is news to it.
    async fn store_profile(
        &self,
        profile: &Profile,
        connection: &Connection,
    ) -> Result<Option<Connection>> {
        if connection.is_of(profile) {
            return Ok(None);
        }
        let named = self
            .account
            .store_minecraft_profile(connection.id, profile, connection.revision)
            .await?;
        self.kept.name(connection.id, profile.uuid);
        Ok(Some(named))
    }

    /// A Minecraft session of the connection that is good for a while: the last
    /// one, or else a new one, which callers at the same time share.
    ///
    /// Fails with [`MinecraftError::PasswordRequired`] when only
    /// [`Self::unlock`] can get one.
    pub async fn session(&self, id: ConnectionId) -> Result<MinecraftSession> {
        Ok(self.session_at(id).await?.1)
    }

    /// The session, and the id of the connection that it is of now.
    async fn session_at(&self, id: ConnectionId) -> Result<(ConnectionId, MinecraftSession)> {
        self.at(id, |id| self.session_now(id)).await
    }

    async fn session_now(&self, id: ConnectionId) -> Result<(ConnectionId, MinecraftSession)> {
        if let Some(session) = self.current_session(id)? {
            return Ok((id, session));
        }
        let _working = self.work.lock().await;
        match self.current_session(id)? {
            Some(session) => Ok((id, session)),
            None => {
                let sign_in = self.kept.sign_in();
                let renewed = self.renew(id).await;
                let (session, connection) = self.heed(sign_in, id, renewed)?;
                self.introduce(&session.profile, connection).await;
                Ok((id, session))
            }
        }
    }

    /// Everybody this computer knows to have played, for taking them out of a
    /// text that others get to see.
    pub(crate) fn known_players(&self) -> Vec<(String, Uuid)> {
        let players = self.kept.everybody().into_iter();
        players.map(|player| (player.name, player.uuid)).collect()
    }

    /// Finds out whether Microsoft and Minecraft still accept the account, with
    /// a new session even while the last one is good. The API has the player's
    /// name afterwards.
    ///
    /// Fails with [`MinecraftError::PasswordRequired`] when only
    /// [`Self::unlock`] can find out, which [`Self::status`] then says too.
    pub async fn check(&self, id: ConnectionId) -> Result<()> {
        self.at(id, |id| self.check_now(id)).await
    }

    async fn check_now(&self, id: ConnectionId) -> Result<()> {
        let working = self.work.lock().await;
        let sign_in = self.kept.sign_in();
        let (session, connection) = match self.renew(id).await {
            Err(MinecraftError::PasswordRequired) => {
                self.kept.lock(sign_in, id);
                return Err(MinecraftError::PasswordRequired);
            }
            renewed => self.heed(sign_in, id, renewed)?,
        };
        if self
            .store_profile(&session.profile, &connection)
            .await?
            .is_some()
        {
            self.connections().await?;
        }
        drop(working);
        self.keep_skin(&session).await;
        Ok(())
    }

    /// Gets a new session with the password, which this computer then doesn't
    /// ask for again unless [`Self::asks_every_time`].
    pub async fn unlock(&self, id: ConnectionId, password: Password) -> Result<MinecraftSession> {
        self.at(id, |id| self.unlock_now(id, password.clone()))
            .await
    }

    async fn unlock_now(&self, id: ConnectionId, password: Password) -> Result<MinecraftSession> {
        let _working = self.work.lock().await;
        let sign_in = self.kept.sign_in();
        let renewed = self.renew_with(id, password).await;
        let (session, connection) = self.heed(sign_in, id, renewed)?;
        self.introduce(&session.profile, connection).await;
        Ok(session)
    }

    /// Hands on what a server said of the account. Once that is that the game
    /// isn't theirs, or no longer, there is no offline play either.
    fn heed<T>(&self, sign_in: u64, id: ConnectionId, answer: Result<T>) -> Result<T> {
        if let Err(
            MinecraftError::NotConnected
            | MinecraftError::ReconnectNeeded
            | MinecraftError::NoMinecraft,
        ) = answer
        {
            self.kept.forget_player(sign_in, id);
        }
        answer
    }

    async fn renew_with(
        &self,
        id: ConnectionId,
        password: Password,
    ) -> Result<(MinecraftSession, Connection)> {
        let sign_in = self.kept.sign_in();
        let sealed = match self.account.sealed_minecraft_sign_in(id).await {
            // Another computer turned the password off, or disconnected.
            Err(MinecraftError::NotConnected) => return self.renew(id).await,
            sealed => sealed?,
        };
        let owner = self.owner(id).await?;
        let key = unlock(&sealed.envelope, password, &owner).await?;
        let refresh_token = sealed.envelope.open(&key, &owner)?;
        let key = AccountKey { owner, key };
        self.kept.keep_key(sign_in, id, &key);
        let access_token = match self
            .renew_locked(sign_in, id, &sealed, &key, &refresh_token)
            .await
        {
            // The password was turned off since the envelope was read.
            Err(MinecraftError::Changed) => return self.renew(id).await,
            renewed => renewed?,
        };
        self.start_session(sign_in, id, &access_token).await
    }

    /// Replaces the password, after which every other computer asks for the
    /// new one. The rest of the connection stays.
    pub async fn change_password(
        &self,
        id: ConnectionId,
        current: Password,
        new: Password,
    ) -> Result<Connection> {
        self.protect(id, current, Some(new)).await
    }

    /// Turns the password off, so the API can read the saved sign-in again.
    pub async fn remove_password(&self, id: ConnectionId, current: Password) -> Result<Connection> {
        self.protect(id, current, None).await
    }

    async fn protect(
        &self,
        id: ConnectionId,
        current: Password,
        new: Option<Password>,
    ) -> Result<Connection> {
        let _working = self.work.lock().await;
        let sign_in = self.kept.sign_in();
        let owner = self.owner(id).await?;
        for _ in 0..CHANGE_ATTEMPTS {
            let sealed = match self.account.sealed_minecraft_sign_in(id).await {
                // There is no password anymore, or no connection.
                Err(MinecraftError::NotConnected) => return Err(MinecraftError::Changed),
                sealed => sealed?,
            };
            let key = unlock(&sealed.envelope, current.clone(), &owner).await?;
            let refresh_token = sealed.envelope.open(&key, &owner)?;
            let (stored, key) = match &new {
                Some(new) => {
                    let (envelope, key) = seal(refresh_token, new.clone(), &owner).await?;
                    self.kept.require(sign_in)?;
                    let stored = self
                        .account
                        .store_sealed_minecraft_sign_in(id, &envelope, Some(sealed.revision))
                        .await;
                    (stored, Some(key))
                }
                None => {
                    self.kept.require(sign_in)?;
                    let stored = self
                        .account
                        .unseal_minecraft_sign_in(id, &refresh_token, sealed.revision)
                        .await;
                    (stored, None)
                }
            };
            let connection = match stored {
                Err(MinecraftError::Changed) => continue,
                stored => stored?,
            };
            match key {
                Some(key) => {
                    self.kept.keep_key(sign_in, id, &AccountKey { owner, key });
                }
                None => self.kept.forget_key(sign_in, id),
            }
            return Ok(connection);
        }
        Err(MinecraftError::Changed)
    }

    /// Whether every new session needs the password on this computer.
    pub fn asks_every_time(&self) -> Result<bool> {
        self.kept.asks_every_time()
    }

    /// Turning it on forgets the key this computer has. After turning it off,
    /// the next [`Self::unlock`] is the last.
    pub fn ask_every_time(&self, ask: bool) -> Result<()> {
        self.kept.ask_every_time(ask)
    }

    /// Deletes the saved sign-in from the API, for every computer. Another
    /// connection becomes the default one if this was it.
    pub async fn disconnect(&self, id: ConnectionId) -> Result<()> {
        self.at(id, |id| self.disconnect_now(id)).await
    }

    async fn disconnect_now(&self, id: ConnectionId) -> Result<()> {
        let _working = self.work.lock().await;
        let sign_in = self.kept.sign_in();
        let disconnected = self.account.disconnect_minecraft(id).await;
        if let Ok(_) | Err(MinecraftError::NotConnected) = disconnected {
            self.kept.forget_connection(sign_in, id);
        }
        let left = disconnected?;
        let changes = self.kept.changes();
        self.kept.follow(changes, &left.connections);
        Ok(())
    }

    /// Has the connection play where no other one is chosen, on every computer.
    pub async fn make_default(&self, id: ConnectionId) -> Result<()> {
        let changes = self.kept.changes();
        let make = |id| self.account.make_minecraft_default(id);
        let status = self.at(id, make).await?;
        self.kept.follow(changes, &status.connections);
        Ok(())
    }

    /// Forgets everything of the account, for a sign-out or another sign-in.
    /// What is under way for it keeps nothing afterwards.
    pub(crate) fn forget(&self) -> quadrant_core::Result<()> {
        let forgotten = self.kept.forget_account();
        forgotten.and(self.skins.forget_players())
    }

    /// Gets a new session with the key this computer has, if any.
    async fn renew(&self, id: ConnectionId) -> Result<(MinecraftSession, Connection)> {
        let sign_in = self.kept.sign_in();
        let access_token = match self.renew_with_stored_key(sign_in, id).await? {
            Some(access_token) => access_token,
            None => {
                self.account
                    .renew_minecraft_sign_in(id, None)
                    .await?
                    .access_token
            }
        };
        self.start_session(sign_in, id, &access_token).await
    }

    /// `None` when there is no key here, or no longer anything it could open.
    async fn renew_with_stored_key(
        &self,
        sign_in: u64,
        id: ConnectionId,
    ) -> Result<Option<Secret>> {
        let Some(key) = self.kept.stored_key(id)? else {
            return Ok(None);
        };
        let sealed = match self.account.sealed_minecraft_sign_in(id).await {
            Err(MinecraftError::NotConnected) => {
                self.kept.forget_key(sign_in, id);
                return Ok(None);
            }
            sealed => sealed?,
        };
        let refresh_token = match sealed.envelope.open(&key.key, &key.owner) {
            // Another computer changed the password.
            Err(EnvelopeError::WrongKey) => {
                self.kept.forget_key(sign_in, id);
                return Err(MinecraftError::PasswordRequired);
            }
            opened => opened?,
        };
        match self
            .renew_locked(sign_in, id, &sealed, &key, &refresh_token)
            .await
        {
            // The password was turned off since the envelope was read.
            Err(MinecraftError::Changed) => {
                self.kept.forget_key(sign_in, id);
                Ok(None)
            }
            renewed => renewed.map(Some),
        }
    }

    /// Renews an unlocked sign-in, stores the new refresh token locked again
    /// and returns the access token. Fails with [`MinecraftError::Changed`] when
    /// the connection no longer has a password.
    async fn renew_locked(
        &self,
        sign_in: u64,
        id: ConnectionId,
        sealed: &SealedSignIn,
        key: &AccountKey,
        refresh_token: &Secret,
    ) -> Result<Secret> {
        let tokens = self
            .account
            .renew_minecraft_sign_in(id, Some(refresh_token))
            .await?;
        if let Some(renewed) = &tokens.refresh_token {
            let resealed = sealed.envelope.reseal(&key.key, renewed, &key.owner)?;
            self.kept.require(sign_in)?;
            match self
                .account
                .store_sealed_minecraft_sign_in(id, &resealed, Some(sealed.revision))
                .await
            {
                Ok(_) => {}
                Err(MinecraftError::Changed) => self.follow_envelope(sign_in, id, key).await,
                // The stored one still works, since Microsoft doesn't end it
                // when it is used.
                Err(error) => log::warn!("Couldn't store the renewed sign-in: {error}"),
            }
        }
        Ok(tokens.access_token)
    }

    /// Another computer stored something newer, which stays. The key here goes
    /// if it doesn't fit that.
    async fn follow_envelope(&self, sign_in: u64, id: ConnectionId, key: &AccountKey) {
        let fits = match self.account.sealed_minecraft_sign_in(id).await {
            Ok(sealed) => sealed.envelope.open(&key.key, &key.owner).is_ok(),
            Err(MinecraftError::NotConnected) => false,
            // The next renewal finds out.
            Err(_) => true,
        };
        if !fits {
            self.kept.forget_key(sign_in, id);
        }
    }

    async fn start_session(
        &self,
        sign_in: u64,
        id: ConnectionId,
        access_token: &Secret,
    ) -> Result<(MinecraftSession, Connection)> {
        // Read before the Xbox steps, which take a while. Another account that
        // is connected under this id meanwhile then has another revision.
        let connection = self.connection(id).await?;
        let session = self.log_in(access_token).await?;
        self.kept
            .keep_session(sign_in, session.clone(), &connection)?;
        Ok((session, connection))
    }

    async fn log_in(&self, access_token: &Secret) -> Result<MinecraftSession> {
        xbox::log_in(access_token, &self.user_agent).await
    }

    async fn owner(&self, id: ConnectionId) -> Result<Owner> {
        Ok(Owner::new(&self.account.get_account_info().await?.id, id))
    }

    /// The session in memory while it is good, and an error once nobody is
    /// signed in, which another process can see to.
    fn current_session(&self, id: ConnectionId) -> Result<Option<MinecraftSession>> {
        self.account.access_token()?;
        Ok(self.kept.session(id))
    }
}

async fn seal(
    refresh_token: Secret,
    password: Password,
    owner: &Owner,
) -> Result<(Envelope, DataKey)> {
    let owner = owner.clone();
    let sealed = derive(move || Envelope::seal(&refresh_token, &password, &owner)).await?;
    Ok(sealed?)
}

async fn unlock(envelope: &Envelope, password: Password, owner: &Owner) -> Result<DataKey> {
    let (envelope, owner) = (envelope.clone(), owner.clone());
    match derive(move || envelope.unlock(&password, &owner)).await? {
        Err(EnvelopeError::WrongKey) => Err(MinecraftError::WrongPassword),
        key => Ok(key?),
    }
}

/// Runs what derives a key from a password away from the async workers.
async fn derive<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    let derived = tokio::task::spawn_blocking(work).await;
    derived.map_err(|error| MinecraftError::Failed(error.into()))
}

fn bad_response() -> MinecraftError {
    anyhow::Error::from(ErrorCode::BadResponse).into()
}
