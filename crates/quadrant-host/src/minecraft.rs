//! The Minecraft account connected to the signed-in Quadrant ID: connecting it
//! through the browser, its optional password, and Minecraft sessions.
//!
//! Core's [`account::minecraft`](quadrant_core::account::minecraft) says what
//! the API keeps. This module keeps three things on this computer:
//!
//! - the Minecraft session, only in memory
//! - who the player of the last session was, in the keyring, so that they can
//!   play without a network ([`Minecraft::player`])
//! - the key of a connection with a password, in the keyring, so that the
//!   password is asked for once per computer. With
//!   [`Minecraft::ask_every_time`] it is not kept, and every new session needs
//!   [`Minecraft::unlock`].
//!
//! All are gone after signing out of Quadrant ID or signing in again. The
//! password itself is never kept.
//!
//! A frontend shows [`Minecraft::status`] and reads it again after each change
//! it asked for, whether that worked or not.

mod kept;

use std::{future::Future, sync::Arc};

use quadrant_core::{
    account::minecraft::{
        Connection, ConnectionStatus, MinecraftError, Protection, SealedSignIn,
        envelope::{DataKey, Envelope, EnvelopeError},
        secret::{Password, Secret},
        xbox::{self, MinecraftSession, Profile},
    },
    error::{ErrorCode, is_unreachable},
};
use serde::Serialize;
use url::Url;
use uuid::Uuid;

use crate::{
    config_store::ConfigStore,
    keyring::{Account, KeyringSecretStore},
    loopback::{AnswerPages, Loopback, Name, NoAnswer},
};

use kept::{AccountKey, Kept};

/// How often a change of the password starts over because another computer
/// stored a renewed sign-in meanwhile.
const CHANGE_ATTEMPTS: usize = 3;

type Result<T, E = MinecraftError> = std::result::Result<T, E>;

/// How to lock a new connection's sign-in.
pub struct Lock {
    pub password: Password,
    /// What [`Minecraft::asks_every_time`] says from this connection on.
    pub ask_every_time: bool,
}

/// Why connecting didn't work. Each program has its own words for these.
#[derive(Debug)]
pub enum ConnectError {
    /// The browser brought no code, so nothing changed.
    NoAnswer(NoAnswer),
    /// The connection may have been stored nonetheless, for example when Xbox
    /// Live wants something from the user first. [`Minecraft::status`] tells.
    Minecraft(MinecraftError),
}

impl From<NoAnswer> for ConnectError {
    fn from(reason: NoAnswer) -> Self {
        Self::NoAnswer(reason)
    }
}

impl From<MinecraftError> for ConnectError {
    fn from(error: MinecraftError) -> Self {
        Self::Minecraft(error)
    }
}

/// Who the game can be started for.
#[derive(Debug, Clone)]
pub enum Player {
    Online(MinecraftSession),
    /// The player of the last session here, because a server that is needed for
    /// a new one can't be reached.
    Offline(Profile),
}

/// What a frontend shows of the Minecraft account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MinecraftStatus {
    /// Whether the API offers Minecraft accounts at the moment. Without it a
    /// connection can still be shown and disconnected.
    pub enabled: bool,
    pub connection: Option<Connection>,
    /// Whether the next session needs [`Minecraft::unlock`].
    pub password_needed: bool,
}

/// The connected Minecraft account and what this computer keeps of it.
pub struct Minecraft {
    account: Arc<Account>,
    user_agent: String,
    kept: Kept,
    /// Held by whatever renews or changes the connection. So callers that need
    /// a session at once wait for the same one.
    work: tokio::sync::Mutex<()>,
}

impl Minecraft {
    pub(crate) fn new(
        account: Arc<Account>,
        secrets: KeyringSecretStore,
        config: ConfigStore,
        user_agent: String,
    ) -> Self {
        Self {
            account,
            user_agent,
            kept: Kept::new(secrets, config),
            work: tokio::sync::Mutex::default(),
        }
    }

    /// What is connected, and whether this computer needs the password. An API
    /// from before Minecraft accounts counts as one that has them turned off.
    pub async fn status(&self) -> Result<MinecraftStatus> {
        let changes = self.kept.changes();
        let off = ConnectionStatus {
            enabled: false,
            connection: None,
        };
        let status = match self.account.minecraft_connection().await {
            Err(MinecraftError::Unavailable) => off,
            Err(MinecraftError::SignInAgain) if self.is_turned_off().await => off,
            Ok(status) => {
                self.kept.follow(changes, status.connection.as_ref());
                status
            }
            Err(error) => return Err(error),
        };
        let password_needed = match &status.connection {
            Some(connection)
                if connection.protection == Protection::Password
                    && self.kept.session().is_none() =>
            {
                if status.enabled {
                    self.try_stored_key(connection.revision).await?;
                }
                self.kept.stored_key()?.is_none()
            }
            _ => false,
        };
        Ok(MinecraftStatus {
            enabled: status.enabled,
            password_needed,
            connection: status.connection,
        })
    }

    /// Whether the API offers no Minecraft accounts, asked with a token that
    /// may not use them. Its status refuses such a token before saying so, and
    /// signing in again would get the user nothing.
    async fn is_turned_off(&self) -> bool {
        let sealed = self.account.sealed_minecraft_sign_in().await;
        matches!(sealed, Err(MinecraftError::Unavailable))
    }

    /// Forgets the key here if another computer changed the password.
    async fn try_stored_key(&self, revision: i64) -> Result<()> {
        let changes = self.kept.changes();
        if self.kept.key_fits(revision) {
            return Ok(());
        }
        let Some(key) = self.kept.stored_key()? else {
            return Ok(());
        };
        // The next session finds out what else can be wrong.
        if let Ok(sealed) = self.account.sealed_minecraft_sign_in().await {
            let opened = sealed.envelope.open(&key.key, &key.account_id);
            let fits = !matches!(opened, Err(EnvelopeError::WrongKey));
            self.kept.tried_key(changes, sealed.revision, fits);
        }
        Ok(())
    }

    /// Connects a Minecraft account in place of any other: gives `open` the
    /// address of Microsoft's sign-in, waits for the browser's answer and has
    /// the API store the result. With a `lock` the sign-in is locked with its
    /// password first, which is also how a password is turned on, or replaced when
    /// forgotten. Without one the new connection has none, whatever the last one
    /// had. `cancelled` ends the wait, but no longer the rest.
    ///
    /// An account without Minecraft is disconnected again.
    pub async fn connect(
        &self,
        lock: Option<Lock>,
        open: impl FnOnce(&Url),
        cancelled: impl Future<Output = ()>,
        pages: AnswerPages,
    ) -> Result<Connection, ConnectError> {
        let listener = Loopback::start(Name::Localhost).await?;
        self.connect_on(listener, lock, open, cancelled, pages)
            .await
    }

    async fn connect_on(
        &self,
        listener: Loopback,
        lock: Option<Lock>,
        open: impl FnOnce(&Url),
        cancelled: impl Future<Output = ()>,
        pages: AnswerPages,
    ) -> Result<Connection, ConnectError> {
        let sign_in = self.kept.sign_in();
        // Before the browser opens, so a failure here costs no sign-in there.
        let lock = match lock {
            Some(lock) => Some((lock, self.account_id().await?)),
            None => None,
        };
        let start = self
            .account
            .start_minecraft_connection(listener.port())
            .await?;
        open(&start.authorize_url);
        let code = Secret::new(listener.code(&start.state, &pages, cancelled).await?);
        let _working = self.work.lock().await;
        let connected = match lock {
            None => self.store_open(sign_in, &code, &start.state).await,
            Some((lock, account_id)) => {
                self.store_locked(sign_in, &code, &start.state, lock, account_id)
                    .await
            }
        };
        Ok(connected?)
    }

    async fn store_open(&self, sign_in: u64, code: &Secret, state: &str) -> Result<Connection> {
        let (tokens, connection) = self
            .account
            .finish_minecraft_connection(code, state)
            .await?;
        self.kept.forget_connection(sign_in);
        match self.log_in(&tokens.access_token).await {
            Err(MinecraftError::NoMinecraft) => {
                // Another account's connection isn't this one's to delete.
                self.kept.require(sign_in)?;
                if let Err(error) = self.account.disconnect_minecraft().await {
                    log::warn!("Couldn't disconnect an account without Minecraft: {error}");
                }
                Err(MinecraftError::NoMinecraft)
            }
            session => self.start(sign_in, session?, connection).await,
        }
    }

    async fn store_locked(
        &self,
        sign_in: u64,
        code: &Secret,
        state: &str,
        lock: Lock,
        account_id: String,
    ) -> Result<Connection> {
        let tokens = self.account.redeem_minecraft_code(code, state).await?;
        let refresh_token = tokens.refresh_token.ok_or_else(bad_response)?;
        let session = self.log_in(&tokens.access_token).await;
        // Nothing is stored yet, so an older connection stays.
        if let Err(MinecraftError::NoMinecraft) = session {
            return Err(MinecraftError::NoMinecraft);
        }
        let (envelope, key) = seal(refresh_token, lock.password, &account_id).await?;
        self.kept.require(sign_in)?;
        let connection = self
            .account
            .store_sealed_minecraft_sign_in(&envelope, None)
            .await?;
        self.kept.forget_connection(sign_in);
        self.kept.ask_every_time(lock.ask_every_time)?;
        self.kept.keep_key(sign_in, &AccountKey { account_id, key });
        self.start(sign_in, session?, connection).await
    }

    /// Keeps the session of a new connection.
    async fn start(
        &self,
        sign_in: u64,
        session: MinecraftSession,
        connection: Connection,
    ) -> Result<Connection> {
        let profile = session.profile.clone();
        self.kept.keep_session(sign_in, session, &connection)?;
        Ok(self.introduce(&profile, connection).await)
    }

    /// [`Self::store_profile`], where not being able to costs only the name on
    /// every computer until the next new session.
    async fn introduce(&self, profile: &Profile, connection: Connection) -> Connection {
        match self.store_profile(profile, &connection).await {
            Ok(Some(named)) => return named,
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
        self.account
            .store_minecraft_profile(profile, connection.revision)
            .await
            .map(Some)
    }

    /// A Minecraft session that is good for a while: the last one, or else a
    /// new one, which callers at the same time share.
    ///
    /// Fails with [`MinecraftError::PasswordRequired`] when only
    /// [`Self::unlock`] can get one.
    pub async fn session(&self) -> Result<MinecraftSession> {
        if let Some(session) = self.current_session()? {
            return Ok(session);
        }
        let _working = self.work.lock().await;
        match self.current_session()? {
            Some(session) => Ok(session),
            None => {
                let (session, connection) = self.renew().await?;
                self.introduce(&session.profile, connection).await;
                Ok(session)
            }
        }
    }

    /// [`Self::session`], or the player it was last for on this computer while
    /// there is no network. Any refusal stays one, and after one that says the
    /// game isn't this account's, there is no offline play either.
    pub async fn player(&self) -> Result<Player> {
        let sign_in = self.kept.sign_in();
        let error = match self.session().await {
            Ok(session) => return Ok(Player::Online(session)),
            Err(error) => error,
        };
        match &error {
            MinecraftError::Failed(reason) if is_unreachable(reason) => {
                if let Some(player) = self.kept.player() {
                    log::warn!("Playing offline: {error}");
                    return Ok(Player::Offline(player));
                }
            }
            MinecraftError::NotConnected
            | MinecraftError::ReconnectNeeded
            | MinecraftError::NoMinecraft => self.kept.forget_player(sign_in),
            _ => {}
        }
        Err(error)
    }

    /// Everybody this computer knows to have played, for taking them out of a
    /// text that others get to see.
    pub(crate) fn known_players(&self) -> Vec<(String, Uuid)> {
        let session = self.kept.session().map(|session| session.profile);
        let players = session.into_iter().chain(self.kept.player());
        players.map(|player| (player.name, player.uuid)).collect()
    }

    /// Finds out whether Microsoft and Minecraft still accept the account, with
    /// a new session even while the last one is good. The API has the player's
    /// name afterwards.
    ///
    /// Fails with [`MinecraftError::PasswordRequired`] when only
    /// [`Self::unlock`] can find out, which [`Self::status`] then says too.
    pub async fn check(&self) -> Result<()> {
        let _working = self.work.lock().await;
        let sign_in = self.kept.sign_in();
        match self.renew().await {
            Ok((session, connection)) => {
                self.store_profile(&session.profile, &connection).await?;
                Ok(())
            }
            Err(MinecraftError::PasswordRequired) => {
                self.kept.lock(sign_in);
                Err(MinecraftError::PasswordRequired)
            }
            Err(error) => Err(error),
        }
    }

    /// Gets a new session with the password, which this computer then doesn't
    /// ask for again unless [`Self::asks_every_time`].
    pub async fn unlock(&self, password: Password) -> Result<MinecraftSession> {
        let _working = self.work.lock().await;
        let (session, connection) = self.renew_with(password).await?;
        self.introduce(&session.profile, connection).await;
        Ok(session)
    }

    async fn renew_with(&self, password: Password) -> Result<(MinecraftSession, Connection)> {
        let sign_in = self.kept.sign_in();
        let sealed = match self.account.sealed_minecraft_sign_in().await {
            // Another computer turned the password off, or disconnected.
            Err(MinecraftError::NotConnected) => return self.renew().await,
            sealed => sealed?,
        };
        let account_id = self.account_id().await?;
        let key = unlock(&sealed.envelope, password, &account_id).await?;
        let refresh_token = sealed.envelope.open(&key, &account_id)?;
        let key = AccountKey { account_id, key };
        self.kept.keep_key(sign_in, &key);
        let access_token = match self
            .renew_locked(sign_in, &sealed, &key, &refresh_token)
            .await
        {
            // The password was turned off since the envelope was read.
            Err(MinecraftError::Changed) => return self.renew().await,
            renewed => renewed?,
        };
        self.start_session(sign_in, &access_token).await
    }

    /// Replaces the password, after which every other computer asks for the
    /// new one. The rest of the connection stays.
    pub async fn change_password(&self, current: Password, new: Password) -> Result<Connection> {
        self.protect(current, Some(new)).await
    }

    /// Turns the password off, so the API can read the saved sign-in again.
    pub async fn remove_password(&self, current: Password) -> Result<Connection> {
        self.protect(current, None).await
    }

    async fn protect(&self, current: Password, new: Option<Password>) -> Result<Connection> {
        let _working = self.work.lock().await;
        let sign_in = self.kept.sign_in();
        let account_id = self.account_id().await?;
        for _ in 0..CHANGE_ATTEMPTS {
            let sealed = match self.account.sealed_minecraft_sign_in().await {
                // There is no password anymore, or no connection.
                Err(MinecraftError::NotConnected) => return Err(MinecraftError::Changed),
                sealed => sealed?,
            };
            let key = unlock(&sealed.envelope, current.clone(), &account_id).await?;
            let refresh_token = sealed.envelope.open(&key, &account_id)?;
            let (stored, key) = match &new {
                Some(new) => {
                    let (envelope, key) = seal(refresh_token, new.clone(), &account_id).await?;
                    self.kept.require(sign_in)?;
                    let stored = self
                        .account
                        .store_sealed_minecraft_sign_in(&envelope, Some(sealed.revision))
                        .await;
                    (stored, Some(key))
                }
                None => {
                    self.kept.require(sign_in)?;
                    let stored = self
                        .account
                        .unseal_minecraft_sign_in(&refresh_token, sealed.revision)
                        .await;
                    (stored, None)
                }
            };
            let connection = match stored {
                Err(MinecraftError::Changed) => continue,
                stored => stored?,
            };
            match key {
                Some(key) => self.kept.keep_key(sign_in, &AccountKey { account_id, key }),
                None => self.kept.forget_key(sign_in),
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

    /// Deletes the saved sign-in from the API, for every computer.
    pub async fn disconnect(&self) -> Result<()> {
        let _working = self.work.lock().await;
        let sign_in = self.kept.sign_in();
        let disconnected = self.account.disconnect_minecraft().await;
        if let Ok(()) | Err(MinecraftError::NotConnected) = disconnected {
            self.kept.forget_connection(sign_in);
        }
        disconnected
    }

    /// Forgets everything of the account, for a sign-out or another sign-in.
    /// What is under way for it keeps nothing afterwards.
    pub(crate) fn forget(&self) -> quadrant_core::Result<()> {
        self.kept.forget_account()
    }

    /// Gets a new session with the key this computer has, if any.
    async fn renew(&self) -> Result<(MinecraftSession, Connection)> {
        let sign_in = self.kept.sign_in();
        let access_token = match self.renew_with_stored_key(sign_in).await? {
            Some(access_token) => access_token,
            None => {
                self.account
                    .renew_minecraft_sign_in(None)
                    .await?
                    .access_token
            }
        };
        self.start_session(sign_in, &access_token).await
    }

    /// `None` when there is no key here, or no longer anything it could open.
    async fn renew_with_stored_key(&self, sign_in: u64) -> Result<Option<Secret>> {
        let Some(key) = self.kept.stored_key()? else {
            return Ok(None);
        };
        let sealed = match self.account.sealed_minecraft_sign_in().await {
            Err(MinecraftError::NotConnected) => {
                self.kept.forget_key(sign_in);
                return Ok(None);
            }
            sealed => sealed?,
        };
        let refresh_token = match sealed.envelope.open(&key.key, &key.account_id) {
            // Another computer changed the password.
            Err(EnvelopeError::WrongKey) => {
                self.kept.forget_key(sign_in);
                return Err(MinecraftError::PasswordRequired);
            }
            opened => opened?,
        };
        match self
            .renew_locked(sign_in, &sealed, &key, &refresh_token)
            .await
        {
            // The password was turned off since the envelope was read.
            Err(MinecraftError::Changed) => {
                self.kept.forget_key(sign_in);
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
        sealed: &SealedSignIn,
        key: &AccountKey,
        refresh_token: &Secret,
    ) -> Result<Secret> {
        let tokens = self
            .account
            .renew_minecraft_sign_in(Some(refresh_token))
            .await?;
        if let Some(renewed) = &tokens.refresh_token {
            let resealed = sealed.envelope.reseal(&key.key, renewed, &key.account_id)?;
            self.kept.require(sign_in)?;
            match self
                .account
                .store_sealed_minecraft_sign_in(&resealed, Some(sealed.revision))
                .await
            {
                Ok(_) => {}
                Err(MinecraftError::Changed) => self.follow_envelope(sign_in, key).await,
                // The stored one still works, since Microsoft doesn't end it
                // when it is used.
                Err(error) => log::warn!("Couldn't store the renewed sign-in: {error}"),
            }
        }
        Ok(tokens.access_token)
    }

    /// Another computer stored something newer, which stays. The key here goes
    /// if it doesn't fit that.
    async fn follow_envelope(&self, sign_in: u64, key: &AccountKey) {
        let fits = match self.account.sealed_minecraft_sign_in().await {
            Ok(sealed) => sealed.envelope.open(&key.key, &key.account_id).is_ok(),
            Err(MinecraftError::NotConnected) => false,
            // The next renewal finds out.
            Err(_) => true,
        };
        if !fits {
            self.kept.forget_key(sign_in);
        }
    }

    async fn start_session(
        &self,
        sign_in: u64,
        access_token: &Secret,
    ) -> Result<(MinecraftSession, Connection)> {
        // Read before the Xbox steps, which take a while. Another account that
        // is connected meanwhile then has another revision.
        let connection = self.account.minecraft_connection().await?.connection;
        let connection = connection.ok_or(MinecraftError::NotConnected)?;
        let session = self.log_in(access_token).await?;
        self.kept
            .keep_session(sign_in, session.clone(), &connection)?;
        Ok((session, connection))
    }

    async fn log_in(&self, access_token: &Secret) -> Result<MinecraftSession> {
        xbox::log_in(access_token, &self.user_agent).await
    }

    async fn account_id(&self) -> Result<String> {
        Ok(self.account.get_account_info().await?.id)
    }

    /// The session in memory while it is good, and an error once nobody is
    /// signed in, which another process can see to.
    fn current_session(&self) -> Result<Option<MinecraftSession>> {
        self.account.access_token()?;
        Ok(self.kept.session())
    }
}

async fn seal(
    refresh_token: Secret,
    password: Password,
    account_id: &str,
) -> Result<(Envelope, DataKey)> {
    let account_id = account_id.to_string();
    let sealed = derive(move || Envelope::seal(&refresh_token, &password, &account_id)).await?;
    Ok(sealed?)
}

async fn unlock(envelope: &Envelope, password: Password, account_id: &str) -> Result<DataKey> {
    let (envelope, account_id) = (envelope.clone(), account_id.to_string());
    match derive(move || envelope.unlock(&password, &account_id)).await? {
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

#[cfg(test)]
mod tests {
    use quadrant_core::error::is_signed_out;
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::TcpStream,
    };

    use super::*;
    use crate::{
        QuadrantHost,
        testing::{FakeMinecraft, Fixture, Folders, JEB, NOTCH},
    };

    /// A signed-in computer and the services around it.
    struct Setup {
        // Goes first, while the fixture still keeps other tests waiting.
        fake: FakeMinecraft,
        fixture: Fixture,
    }

    impl Setup {
        fn new() -> Self {
            let fixture = Fixture::new();
            let fake = FakeMinecraft::on(&fixture.server);
            Self { fake, fixture }
        }

        fn minecraft(&self) -> &Minecraft {
            self.fixture.host.minecraft()
        }

        /// Makes Minecraft give out sessions that are over at once, so each
        /// caller needs a new one.
        fn end_sessions_at_once(&self) {
            self.fake.cloud().session_secs = 0;
        }
    }

    /// Another computer with the same Quadrant ID.
    fn other_computer() -> (Folders, QuadrantHost) {
        let folders = Folders::new();
        folders.sign_in();
        let host = folders.host();
        (folders, host)
    }

    fn password(text: &str) -> Password {
        Password::new(text.to_string()).unwrap()
    }

    /// Connects with a browser that comes back with `answer`.
    async fn connect_with(
        minecraft: &Minecraft,
        password: Option<Password>,
        answer: &str,
    ) -> Result<Connection, ConnectError> {
        let listener = Loopback::on(0, Name::Localhost).await.unwrap();
        let port = listener.port();
        let (opened, open) = tokio::sync::oneshot::channel();
        let browser = async {
            if open.await.is_err() {
                return;
            }
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let request = format!("GET /?{answer}&state=connect-state HTTP/1.1\r\n\r\n");
            stream.write_all(request.as_bytes()).await.unwrap();
            stream.read_to_string(&mut String::new()).await.unwrap();
        };
        let pages = AnswerPages {
            signed_in: String::new(),
            denied: String::new(),
            foreign: String::new(),
        };
        let connecting = minecraft.connect_on(
            listener,
            password.map(|password| Lock {
                password,
                ask_every_time: false,
            }),
            |url| {
                assert_eq!(url.host_str(), Some("login.microsoftonline.com"));
                opened.send(()).unwrap();
            },
            std::future::pending(),
            pages,
        );
        tokio::join!(connecting, browser).0
    }

    async fn connect(
        minecraft: &Minecraft,
        password: Option<Password>,
    ) -> Result<Connection, ConnectError> {
        connect_with(minecraft, password, "code=code").await
    }

    #[tokio::test]
    async fn connecting_gives_a_session_that_is_used_until_it_ends() {
        let setup = Setup::new();
        let minecraft = setup.minecraft();
        assert_eq!(minecraft.status().await.unwrap().connection, None);

        let connection = connect(minecraft, None).await.unwrap();

        assert_eq!(connection.protection, Protection::Server);
        assert_eq!(connection.name.as_deref(), Some("Notch"));
        let session = minecraft.session().await.unwrap();
        assert_eq!(session.profile.name, "Notch");
        assert_eq!(setup.fake.cloud().renewals, 0);

        // A computer that didn't connect it needs nothing but the Quadrant ID.
        let (_folders, other) = other_computer();
        assert!(!other.minecraft().status().await.unwrap().password_needed);
        other.minecraft().session().await.unwrap();
        other.minecraft().session().await.unwrap();
        assert_eq!(setup.fake.cloud().renewals, 1);
    }

    #[tokio::test]
    async fn callers_at_once_share_one_renewal() {
        let setup = Setup::new();
        connect(setup.minecraft(), None).await.unwrap();
        let (_folders, other) = other_computer();
        let minecraft = other.minecraft();
        let (first, second, third) = tokio::join!(
            minecraft.session(),
            minecraft.session(),
            minecraft.session()
        );
        let token = first.unwrap().access_token;
        assert_eq!(second.unwrap().access_token, token);
        assert_eq!(third.unwrap().access_token, token);
        assert_eq!(setup.fake.cloud().renewals, 1);
    }

    #[tokio::test]
    async fn a_refusal_in_the_browser_changes_nothing() {
        let setup = Setup::new();
        let refused = connect_with(setup.minecraft(), None, "error=access_denied").await;
        assert!(
            matches!(&refused, Err(ConnectError::NoAnswer(NoAnswer::Denied(reason)))
                if reason == "access_denied"),
            "{refused:?}"
        );
        assert!(setup.fake.cloud().row.is_none());
    }

    #[tokio::test]
    async fn an_account_without_minecraft_doesnt_stay_connected() {
        let setup = Setup::new();
        let minecraft = setup.minecraft();
        setup.fake.cloud().player = None;
        let refused = |outcome: &Result<Connection, ConnectError>| {
            matches!(
                outcome,
                Err(ConnectError::Minecraft(MinecraftError::NoMinecraft))
            )
        };
        assert!(refused(&connect(minecraft, None).await));
        assert!(setup.fake.cloud().row.is_none());

        // With a password nothing was stored yet, so the last one stays.
        setup.fake.cloud().player = Some(NOTCH);
        connect(minecraft, None).await.unwrap();
        setup.fake.cloud().player = None;
        assert!(refused(&connect(minecraft, Some(password("p"))).await));
        assert_eq!(setup.fake.row().protection, Protection::Server);
    }

    #[tokio::test]
    async fn an_account_without_minecraft_never_costs_the_next_sign_in_its_connection() {
        let setup = Setup::new();
        setup.fake.cloud().player = None;
        let config = setup.fixture.folders.config.clone();
        setup.fake.cloud().before_profile = Some(Box::new(move |_| {
            use quadrant_core::ports::SettingsStore as _;
            config
                .set(&crate::keyring::LAST_LOGIN, Some("another".to_string()))
                .unwrap();
        }));
        let Err(ConnectError::Minecraft(error)) = connect(setup.minecraft(), None).await else {
            panic!("the sign-in it began with is over");
        };
        assert!(is_signed_out(&error.into()));
        assert!(setup.fake.cloud().row.is_some());
    }

    #[tokio::test]
    async fn an_account_xbox_wants_something_of_stays_connected() {
        let setup = Setup::new();
        for lock in [None, Some(password("p"))] {
            setup.fake.cloud().xbox_error = Some(2_148_916_233);
            let outcome = connect(setup.minecraft(), lock).await;
            assert!(
                matches!(
                    outcome,
                    Err(ConnectError::Minecraft(MinecraftError::NoXboxAccount))
                ),
                "{outcome:?}"
            );
            setup.fake.cloud().xbox_error = None;
            setup.minecraft().session().await.unwrap();
        }
        assert_eq!(setup.fake.row().protection, Protection::Password);
    }

    #[tokio::test]
    async fn a_password_is_asked_for_once_per_computer() {
        let setup = Setup::new();
        connect(setup.minecraft(), Some(password("correct horse")))
            .await
            .unwrap();
        setup.end_sessions_at_once();
        let connected = setup.fake.row().revision;

        // Started again, this computer still has the key.
        let restarted = setup.fixture.folders.host();
        assert!(
            !restarted
                .minecraft()
                .status()
                .await
                .unwrap()
                .password_needed
        );
        restarted.minecraft().session().await.unwrap();

        let (folders, other) = other_computer();
        let minecraft = other.minecraft();
        assert!(minecraft.status().await.unwrap().password_needed);
        let locked = minecraft.session().await;
        assert!(matches!(locked, Err(MinecraftError::PasswordRequired)));
        let wrong = minecraft.unlock(password("wrong horse")).await;
        assert!(matches!(wrong, Err(MinecraftError::WrongPassword)));
        assert!(minecraft.status().await.unwrap().password_needed);
        minecraft.unlock(password("correct horse")).await.unwrap();
        let restarted = folders.host();
        restarted.minecraft().session().await.unwrap();

        // Each renewal was stored for the next computer.
        assert_eq!(setup.fake.cloud().renewals, 3);
        assert_eq!(setup.fake.row().revision, connected + 3);
        setup.minecraft().session().await.unwrap();
        let received = setup.fake.cloud().received.clone();
        assert!(!received.contains("horse"), "the API saw a password");
    }

    #[tokio::test]
    async fn a_renewal_never_overwrites_what_another_computer_stored() {
        let setup = Setup::new();
        connect(setup.minecraft(), Some(password("p")))
            .await
            .unwrap();
        setup.end_sessions_at_once();
        let restarted = setup.fixture.folders.host();

        let connected = setup.fake.row().revision;
        setup.fake.cloud().meddle = Some(Box::new(|row| row.revision += 1));
        restarted.minecraft().session().await.unwrap();
        assert_eq!(setup.fake.row().revision, connected + 1);
        // It has the same password, so the key here still fits.
        restarted.minecraft().session().await.unwrap();

        let (theirs, _) = Envelope::seal(
            &Secret::new("refresh-x".into()),
            &password("theirs"),
            "user-1",
        )
        .unwrap();
        let theirs = theirs.to_json();
        let stored = theirs.clone();
        setup.fake.cloud().meddle = Some(Box::new(|row| {
            row.revision += 1;
            row.stored = stored;
        }));
        restarted.minecraft().session().await.unwrap();
        assert_eq!(setup.fake.row().stored, theirs);
        assert!(
            restarted
                .minecraft()
                .status()
                .await
                .unwrap()
                .password_needed
        );
        restarted
            .minecraft()
            .unlock(password("theirs"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_changed_password_is_asked_for_on_every_other_computer() {
        let setup = Setup::new();
        connect(setup.minecraft(), Some(password("old")))
            .await
            .unwrap();
        setup.end_sessions_at_once();
        let (_folders, other) = other_computer();
        other.minecraft().unlock(password("old")).await.unwrap();

        let minecraft = setup.minecraft();
        let wrong = minecraft
            .change_password(password("other"), password("new"))
            .await;
        assert!(matches!(wrong, Err(MinecraftError::WrongPassword)));
        // Another computer renews the sign-in right before it is stored.
        setup.fake.cloud().meddle = Some(Box::new(|row| row.revision += 1));
        minecraft
            .change_password(password("old"), password("new"))
            .await
            .unwrap();

        minecraft.session().await.unwrap();
        let theirs = other.minecraft();
        let locked = theirs.session().await;
        assert!(matches!(locked, Err(MinecraftError::PasswordRequired)));
        assert!(theirs.status().await.unwrap().password_needed);
        let old = theirs.unlock(password("old")).await;
        assert!(matches!(old, Err(MinecraftError::WrongPassword)));
        theirs.unlock(password("new")).await.unwrap();
    }

    #[tokio::test]
    async fn without_its_password_a_connection_needs_none_anywhere() {
        let setup = Setup::new();
        connect(setup.minecraft(), Some(password("p")))
            .await
            .unwrap();
        setup.end_sessions_at_once();
        let (_folders, other) = other_computer();
        other.minecraft().unlock(password("p")).await.unwrap();

        let minecraft = setup.minecraft();
        let wrong = minecraft.remove_password(password("q")).await;
        assert!(matches!(wrong, Err(MinecraftError::WrongPassword)));
        let connection = minecraft.remove_password(password("p")).await.unwrap();
        assert_eq!(connection.protection, Protection::Server);

        minecraft.session().await.unwrap();
        // This one still has a key, for an envelope that is gone.
        other.minecraft().session().await.unwrap();
        let again = minecraft.remove_password(password("p")).await;
        assert!(matches!(again, Err(MinecraftError::Changed)));
    }

    #[tokio::test]
    async fn a_password_turned_off_during_a_renewal_doesnt_fail_it() {
        for has_key in [true, false] {
            let setup = Setup::new();
            connect(setup.minecraft(), Some(password("p")))
                .await
                .unwrap();
            setup.end_sessions_at_once();
            let (_folders, other) = other_computer();
            let minecraft = other.minecraft();
            if has_key {
                minecraft.unlock(password("p")).await.unwrap();
            }
            setup.fake.cloud().before_renewal = Some(Box::new(|row| {
                row.protection = Protection::Server;
                row.revision += 1;
                row.stored = "refresh-x".to_string();
            }));
            if has_key {
                minecraft.session().await.unwrap();
            } else {
                minecraft.unlock(password("p")).await.unwrap();
            }
            assert_eq!(setup.fake.row().protection, Protection::Server);
            assert!(!minecraft.status().await.unwrap().password_needed);
        }
    }

    #[tokio::test]
    async fn ask_every_time_keeps_no_key() {
        let setup = Setup::new();
        connect(setup.minecraft(), Some(password("p")))
            .await
            .unwrap();
        let secrets = setup.fixture.folders.secrets();
        let has_key = || {
            use quadrant_core::ports::SecretStore as _;
            secrets.get_secret("minecraftDataKey").unwrap().is_some()
        };
        assert!(has_key());
        setup.minecraft().ask_every_time(true).unwrap();
        assert!(!has_key());

        let restarted = setup.fixture.folders.host();
        let minecraft = restarted.minecraft();
        assert!(minecraft.asks_every_time().unwrap());
        assert!(minecraft.status().await.unwrap().password_needed);
        minecraft.unlock(password("p")).await.unwrap();
        assert!(!has_key());
        // The session it gave lasts, though.
        minecraft.session().await.unwrap();
        assert!(!minecraft.status().await.unwrap().password_needed);

        minecraft.ask_every_time(false).unwrap();
        minecraft.unlock(password("p")).await.unwrap();
        assert!(has_key());
    }

    #[tokio::test]
    async fn the_next_sign_in_finds_neither_the_session_nor_the_key() {
        for signs_out_first in [true, false] {
            let setup = Setup::new();
            let host = &setup.fixture.host;
            setup.fixture.accept_sign_in("second-access");
            connect(setup.minecraft(), Some(password("p")))
                .await
                .unwrap();
            if signs_out_first {
                host.clear_account_token().await.unwrap();
                let error = host.minecraft().session().await.unwrap_err();
                assert!(is_signed_out(&error.into()));
            }
            host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
                .await
                .unwrap();
            assert!(host.minecraft().status().await.unwrap().password_needed);
            let locked = host.minecraft().session().await;
            assert!(matches!(locked, Err(MinecraftError::PasswordRequired)));
        }
    }

    #[tokio::test]
    async fn another_process_that_signs_in_ends_the_session_here() {
        let setup = Setup::new();
        connect(setup.minecraft(), None).await.unwrap();
        setup.fixture.accept_sign_in("second-access");
        let other_process = setup.fixture.folders.host();
        other_process
            .oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
            .await
            .unwrap();
        setup.minecraft().session().await.unwrap();
        assert_eq!(setup.fake.cloud().renewals, 1);
    }

    #[tokio::test]
    async fn a_name_is_never_given_to_what_was_connected_meanwhile() {
        let setup = Setup::new();
        let minecraft = setup.minecraft();
        setup.end_sessions_at_once();
        connect(minecraft, None).await.unwrap();
        setup.fake.cloud().player = Some(JEB);
        setup.fake.cloud().before_profile = Some(Box::new(|cloud| {
            cloud.connect(Protection::Server, "refresh-x".to_string());
        }));
        minecraft.session().await.unwrap();
        assert_eq!(setup.fake.row().profile, None);
        // The next session reports whose it is.
        minecraft.session().await.unwrap();
        assert_eq!(setup.fake.row().profile.unwrap().1, "jeb_");
    }

    #[tokio::test]
    async fn a_check_asks_microsoft_even_while_a_session_is_good() {
        let setup = Setup::new();
        let minecraft = setup.minecraft();
        setup.fake.cloud().profile_down = true;
        let connection = connect(minecraft, None).await.unwrap();
        assert_eq!(connection.name, None);
        assert!(minecraft.check().await.is_err(), "the name isn't stored");
        setup.fake.cloud().profile_down = false;
        minecraft.check().await.unwrap();
        assert_eq!(setup.fake.row().profile.unwrap().1, "Notch");

        setup.fake.cloud().revoked = true;
        minecraft.session().await.unwrap();
        let ended = minecraft.check().await;
        assert!(matches!(ended, Err(MinecraftError::ReconnectNeeded)));
        assert!(setup.fake.row().needs_reconnect);
    }

    #[tokio::test]
    async fn a_check_that_takes_the_password_says_so() {
        let setup = Setup::new();
        let minecraft = setup.minecraft();
        connect(minecraft, Some(password("p"))).await.unwrap();
        minecraft.ask_every_time(true).unwrap();
        assert!(!minecraft.status().await.unwrap().password_needed);
        let locked = minecraft.check().await;
        assert!(matches!(locked, Err(MinecraftError::PasswordRequired)));
        assert!(minecraft.status().await.unwrap().password_needed);
        minecraft.unlock(password("p")).await.unwrap();
    }

    #[tokio::test]
    async fn a_replaced_account_isnt_used_before_its_name_is_known() {
        let setup = Setup::new();
        let minecraft = setup.minecraft();
        connect(minecraft, None).await.unwrap();
        setup.fake.cloud().player = Some(JEB);
        setup
            .fake
            .cloud()
            .connect(Protection::Server, "refresh-x".to_string());
        assert_eq!(
            minecraft.status().await.unwrap().connection.unwrap().name,
            None
        );
        assert_eq!(minecraft.session().await.unwrap().profile.name, "jeb_");
    }

    #[tokio::test]
    async fn the_status_tells_that_another_computer_changed_the_password() {
        let setup = Setup::new();
        let minecraft = setup.minecraft();
        connect(minecraft, Some(password("old"))).await.unwrap();
        let (folders, other) = other_computer();
        other.minecraft().unlock(password("old")).await.unwrap();
        minecraft
            .change_password(password("old"), password("new"))
            .await
            .unwrap();
        // What it has lasts, but the next one takes the new password.
        assert!(!other.minecraft().status().await.unwrap().password_needed);
        let restarted = folders.host();
        let theirs = restarted.minecraft();
        assert!(theirs.status().await.unwrap().password_needed);
        theirs.unlock(password("new")).await.unwrap();
        assert!(!theirs.status().await.unwrap().password_needed);
        let restarted = folders.host();
        assert!(
            !restarted
                .minecraft()
                .status()
                .await
                .unwrap()
                .password_needed
        );
    }

    #[tokio::test]
    async fn a_sign_in_microsoft_ended_is_told_until_it_is_connected_again() {
        for lock in [None, Some("p")] {
            let lock = || lock.map(password);
            let setup = Setup::new();
            let minecraft = setup.minecraft();
            setup.end_sessions_at_once();
            connect(minecraft, lock()).await.unwrap();

            setup.fake.cloud().microsoft_down = true;
            let failed = minecraft.session().await;
            assert!(matches!(failed, Err(MinecraftError::Failed(_))));
            setup.fake.cloud().microsoft_down = false;
            setup.fake.cloud().revoked = true;
            let ended = minecraft.session().await;
            assert!(matches!(ended, Err(MinecraftError::ReconnectNeeded)));
            // The server can't know it of a sign-in with a password.
            let connection = minecraft.status().await.unwrap().connection.unwrap();
            assert_eq!(connection.needs_reconnect, lock().is_none());

            setup.fake.cloud().revoked = false;
            let connection = connect(minecraft, lock()).await.unwrap();
            assert!(!connection.needs_reconnect);
            minecraft.session().await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_server_with_the_feature_off_shows_and_removes_what_is_connected() {
        let setup = Setup::new();
        let minecraft = setup.minecraft();
        connect(minecraft, Some(password("p"))).await.unwrap();
        setup.fake.cloud().enabled = false;
        let restarted = setup.fixture.folders.host();
        let status = restarted.minecraft().status().await.unwrap();
        assert!(!status.enabled && status.connection.is_some());
        restarted.minecraft().disconnect().await.unwrap();
        assert!(setup.fake.cloud().row.is_none());
    }

    #[tokio::test]
    async fn an_old_sign_in_is_renewed_only_where_that_helps() {
        let setup = Setup::new();
        setup.fake.cloud().lacks_scope = true;
        let old = setup.minecraft().status().await;
        assert!(matches!(old, Err(MinecraftError::SignInAgain)));
        setup.fake.cloud().enabled = false;
        let status = setup.minecraft().status().await.unwrap();
        assert!(!status.enabled && status.connection.is_none());
    }

    /// The name to play offline with.
    async fn offline(host: &QuadrantHost) -> Option<String> {
        match host.minecraft().player().await {
            Ok(Player::Offline(player)) => Some(player.name),
            Ok(Player::Online(_)) => panic!("there was a session"),
            Err(_) => None,
        }
    }

    #[tokio::test]
    async fn only_a_verified_player_plays_offline() {
        let setup = Setup::new();
        connect(setup.minecraft(), None).await.unwrap();
        let (folders, other) = other_computer();
        setup.fake.cloud().microsoft_down = true;
        assert_eq!(offline(&other).await, None, "never seen here");

        setup.fake.cloud().microsoft_down = false;
        let player = other.minecraft().player().await.unwrap();
        assert!(matches!(player, Player::Online(session) if session.profile.name == "Notch"));

        // As after a restart, without the session in memory.
        setup.fake.cloud().microsoft_down = true;
        assert_eq!(offline(&folders.host()).await.as_deref(), Some("Notch"));

        // Another sign-in, by a build that knows nothing of the player here.
        folders.set(&crate::keyring::LAST_LOGIN, Some("next".to_string()));
        assert_eq!(offline(&folders.host()).await, None);
    }

    #[tokio::test]
    async fn a_refusal_or_the_end_of_the_connection_ends_offline_play() {
        let setup = Setup::new();
        connect(setup.minecraft(), None).await.unwrap();
        let known = async || {
            let (folders, host) = other_computer();
            host.minecraft().session().await.unwrap();
            (folders, host)
        };
        let (signed_out, host) = known().await;
        host.clear_account_token().await.unwrap();
        signed_out.sign_in();
        let (refused, _) = known().await;
        let (told, _) = known().await;

        setup.fake.cloud().revoked = true;
        let refusal = refused.host().minecraft().player().await;
        assert!(matches!(refusal, Err(MinecraftError::ReconnectNeeded)));
        setup.fake.cloud().revoked = false;
        setup.minecraft().disconnect().await.unwrap();
        told.host().minecraft().status().await.unwrap();

        // Something else is connected by now, and nothing answers.
        setup
            .fake
            .cloud()
            .connect(Protection::Server, "refresh".to_string());
        setup.fake.cloud().microsoft_down = true;
        for folders in [&signed_out, &refused, &told] {
            assert_eq!(offline(&folders.host()).await, None);
        }
        assert_eq!(
            offline(&setup.fixture.host).await,
            None,
            "disconnected here"
        );
    }

    #[tokio::test]
    async fn disconnecting_ends_it_on_every_computer() {
        let setup = Setup::new();
        let minecraft = setup.minecraft();
        connect(minecraft, Some(password("p"))).await.unwrap();
        let (_folders, other) = other_computer();
        other.minecraft().unlock(password("p")).await.unwrap();

        other.minecraft().disconnect().await.unwrap();

        assert_eq!(minecraft.status().await.unwrap().connection, None);
        for minecraft in [minecraft, other.minecraft()] {
            let gone = minecraft.session().await;
            assert!(matches!(gone, Err(MinecraftError::NotConnected)));
        }
        let again = minecraft.disconnect().await;
        assert!(matches!(again, Err(MinecraftError::NotConnected)));
    }
}
