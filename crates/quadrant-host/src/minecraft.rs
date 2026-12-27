//! The Minecraft account connected to the signed-in Quadrant ID: connecting it
//! through the browser, its optional password, and Minecraft sessions.
//!
//! Core's [`account::minecraft`](quadrant_core::account::minecraft) says what
//! the API keeps. This module keeps two things on this computer:
//!
//! - the Minecraft session, only in memory
//! - the key of a connection with a password, in the keyring, so that the
//!   password is asked for once per computer. With
//!   [`Minecraft::ask_every_time`] it is not kept, and every new session needs
//!   [`Minecraft::unlock`].
//!
//! Both are gone after signing out of Quadrant ID or signing in again. The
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
    error::ErrorCode,
};
use serde::Serialize;
use url::Url;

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
        let status = match self.account.minecraft_connection().await {
            Err(MinecraftError::Unavailable) => ConnectionStatus {
                enabled: false,
                connection: None,
            },
            Ok(status) => {
                self.kept.follow(changes, status.connection.as_ref());
                status
            }
            Err(error) => return Err(error),
        };
        let locked = matches!(&status.connection, Some(connection)
            if connection.protection == Protection::Password);
        Ok(MinecraftStatus {
            enabled: status.enabled,
            password_needed: locked
                && self.kept.session().is_none()
                && self.kept.stored_key()?.is_none(),
            connection: status.connection,
        })
    }

    /// Connects a Minecraft account in place of any other: gives `open` the
    /// address of Microsoft's sign-in, waits for the browser's answer and has
    /// the API store the result. With a `password` the sign-in is locked with
    /// it first, which is also how a password is turned on, or replaced when
    /// forgotten. Without one the new connection has none, whatever the last one
    /// had. `cancelled` ends the wait, but no longer the rest.
    ///
    /// An account without Minecraft is disconnected again.
    pub async fn connect(
        &self,
        password: Option<Password>,
        open: impl FnOnce(&Url),
        cancelled: impl Future<Output = ()>,
        pages: AnswerPages,
    ) -> Result<Connection, ConnectError> {
        let listener = Loopback::start(Name::Localhost).await?;
        self.connect_on(listener, password, open, cancelled, pages)
            .await
    }

    async fn connect_on(
        &self,
        listener: Loopback,
        password: Option<Password>,
        open: impl FnOnce(&Url),
        cancelled: impl Future<Output = ()>,
        pages: AnswerPages,
    ) -> Result<Connection, ConnectError> {
        let sign_in = self.kept.sign_in();
        // Before the browser opens, so a failure here costs no sign-in there.
        let lock = match password {
            Some(password) => Some((password, self.account_id().await?)),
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
            Some((password, account_id)) => {
                self.store_locked(sign_in, &code, &start.state, password, account_id)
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
            session => self.introduce(sign_in, session?, connection).await,
        }
    }

    async fn store_locked(
        &self,
        sign_in: u64,
        code: &Secret,
        state: &str,
        password: Password,
        account_id: String,
    ) -> Result<Connection> {
        let tokens = self.account.redeem_minecraft_code(code, state).await?;
        let refresh_token = tokens.refresh_token.ok_or_else(bad_response)?;
        let session = self.log_in(&tokens.access_token).await;
        // Nothing is stored yet, so an older connection stays.
        if let Err(MinecraftError::NoMinecraft) = session {
            return Err(MinecraftError::NoMinecraft);
        }
        let (envelope, key) = seal(refresh_token, password, &account_id).await?;
        self.kept.require(sign_in)?;
        let connection = self
            .account
            .store_sealed_minecraft_sign_in(&envelope, None)
            .await?;
        self.kept.forget_connection(sign_in);
        self.kept.keep_key(sign_in, &AccountKey { account_id, key });
        self.introduce(sign_in, session?, connection).await
    }

    /// Keeps a new `session` and tells the API whose it is, if that is news to
    /// it. Not being able to costs only the name on other computers.
    async fn introduce(
        &self,
        sign_in: u64,
        session: MinecraftSession,
        connection: Connection,
    ) -> Result<Connection> {
        let profile = session.profile.clone();
        self.kept.keep_session(sign_in, session)?;
        Ok(self.store_profile(&profile, connection).await)
    }

    async fn store_profile(&self, profile: &Profile, connection: Connection) -> Connection {
        if connection.is_of(profile) {
            return connection;
        }
        match self.account.store_minecraft_profile(profile).await {
            Ok(connection) => connection,
            Err(error) => {
                log::warn!("Couldn't store the Minecraft account's name: {error}");
                connection
            }
        }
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
            None => self.renew().await,
        }
    }

    /// [`Self::session`] with the password, which this computer then doesn't
    /// ask for again unless [`Self::asks_every_time`].
    pub async fn unlock(&self, password: Password) -> Result<MinecraftSession> {
        let _working = self.work.lock().await;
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
    async fn renew(&self) -> Result<MinecraftSession> {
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

    async fn start_session(&self, sign_in: u64, access_token: &Secret) -> Result<MinecraftSession> {
        let session = self.log_in(access_token).await?;
        self.kept.keep_session(sign_in, session.clone())?;
        if let Ok(ConnectionStatus {
            connection: Some(connection),
            ..
        }) = self.account.minecraft_connection().await
        {
            self.store_profile(&session.profile, connection).await;
        }
        Ok(session)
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
        testing::{FakeMinecraft, Fixture, Folders},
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
            password,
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
        setup.fake.cloud().owns_minecraft = false;
        let refused = |outcome: &Result<Connection, ConnectError>| {
            matches!(
                outcome,
                Err(ConnectError::Minecraft(MinecraftError::NoMinecraft))
            )
        };
        assert!(refused(&connect(minecraft, None).await));
        assert!(setup.fake.cloud().row.is_none());

        // With a password nothing was stored yet, so the last one stays.
        setup.fake.cloud().owns_minecraft = true;
        connect(minecraft, None).await.unwrap();
        setup.fake.cloud().owns_minecraft = false;
        assert!(refused(&connect(minecraft, Some(password("p"))).await));
        assert_eq!(setup.fake.row().protection, Protection::Server);
    }

    #[tokio::test]
    async fn an_account_without_minecraft_never_costs_the_next_sign_in_its_connection() {
        let setup = Setup::new();
        setup.fake.cloud().owns_minecraft = false;
        let config = setup.fixture.folders.config.clone();
        setup.fake.cloud().before_profile = Some(Box::new(move || {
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

        // Each renewal was stored for the next computer, after the connection
        // and its name.
        assert_eq!(setup.fake.cloud().renewals, 3);
        assert_eq!(setup.fake.row().revision, 5);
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
