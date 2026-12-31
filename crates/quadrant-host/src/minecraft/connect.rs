//! Connecting a Minecraft account through the browser.

use std::future::Future;

use quadrant_core::account::minecraft::{
    Connection, ConnectionId, MinecraftError,
    secret::{Password, Secret},
    xbox::MinecraftSession,
};
use url::Url;

use super::{AccountKey, Minecraft, Owner, Result, bad_response, seal};
use crate::loopback::{AnswerPages, Loopback, Name, NoAnswer};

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

/// A sign-in at Microsoft on its way to the API.
struct SignIn {
    /// Of the Quadrant ID it is for.
    sign_in: u64,
    id: ConnectionId,
    code: Secret,
    state: String,
}

/// How [`Minecraft::connect`] is to lock what it stores.
struct Sealing {
    lock: Lock,
    account_id: String,
    /// The connection to put it on.
    again: Option<Connection>,
}

impl Minecraft {
    /// Connects another Minecraft account, or the one of the connection
    /// `again` anew: gives `open` the address of Microsoft's sign-in, waits for
    /// the browser's answer and has the API store the result. With a `lock` the
    /// sign-in is locked with its password first, which is also how a password
    /// is turned on, or replaced when forgotten. Without one the connection has
    /// none, whatever it had before. `cancelled` ends the wait, but no longer
    /// the rest.
    ///
    /// An account without Minecraft is disconnected again. If the Minecraft
    /// account is connected already, this replaces that connection.
    pub async fn connect(
        &self,
        again: Option<ConnectionId>,
        lock: Option<Lock>,
        open: impl FnOnce(&Url),
        cancelled: impl Future<Output = ()>,
        pages: AnswerPages,
    ) -> Result<Connection, ConnectError> {
        let listener = Loopback::start(Name::Localhost).await?;
        self.connect_on(listener, again, lock, open, cancelled, pages)
            .await
    }

    pub(super) async fn connect_on(
        &self,
        listener: Loopback,
        again: Option<ConnectionId>,
        lock: Option<Lock>,
        open: impl FnOnce(&Url),
        cancelled: impl Future<Output = ()>,
        pages: AnswerPages,
    ) -> Result<Connection, ConnectError> {
        let sign_in = self.kept.sign_in();
        // Before the browser opens, so a failure here costs no sign-in there.
        let sealing = match lock {
            Some(lock) => Some(Sealing {
                lock,
                account_id: self
                    .account
                    .get_account_info()
                    .await
                    .map_err(MinecraftError::from)?
                    .id,
                again: match again {
                    Some(id) => Some(self.connection(id).await?),
                    None => None,
                },
            }),
            None => None,
        };
        let start = self
            .account
            .start_minecraft_connection(listener.port(), again)
            .await?;
        open(&start.authorize_url);
        let code = Secret::new(listener.code(&start.state, &pages, cancelled).await?);
        let sign_in = SignIn {
            sign_in,
            id: start.id,
            code,
            state: start.state,
        };
        let working = self.work.lock().await;
        let (session, connection) = match sealing {
            None => self.store_open(sign_in).await,
            Some(sealing) => self.store_locked(sign_in, sealing).await,
        }?;
        drop(working);
        self.keep_skin(&session).await;
        Ok(connection)
    }

    async fn store_open(&self, new: SignIn) -> Result<(MinecraftSession, Connection)> {
        let (tokens, connection) = self
            .account
            .finish_minecraft_connection(&new.code, &new.state)
            .await?;
        if connection.id != new.id {
            return Err(bad_response());
        }
        self.kept.forget_connection(new.sign_in, new.id);
        match self.log_in(&tokens.access_token).await {
            Err(MinecraftError::NoMinecraft) => {
                // Another account's connection isn't this one's to delete.
                self.kept.require(new.sign_in)?;
                if let Err(error) = self.account.disconnect_minecraft(new.id).await {
                    log::warn!("Couldn't disconnect an account without Minecraft: {error}");
                }
                Err(MinecraftError::NoMinecraft)
            }
            session => self.start(new.sign_in, session?, connection).await,
        }
    }

    async fn store_locked(
        &self,
        new: SignIn,
        sealing: Sealing,
    ) -> Result<(MinecraftSession, Connection)> {
        let tokens = self
            .account
            .redeem_minecraft_code(&new.code, &new.state)
            .await?;
        let refresh_token = tokens.refresh_token.ok_or_else(bad_response)?;
        let session = self.log_in(&tokens.access_token).await;
        // Nothing is stored yet, so an older connection stays.
        if let Err(MinecraftError::NoMinecraft) = session {
            return Err(MinecraftError::NoMinecraft);
        }
        let known = sealing.again.and_then(|connection| connection.uuid);
        if let (Ok(session), Some(known)) = (&session, known)
            && session.profile.uuid != known
        {
            return Err(MinecraftError::OtherAccount);
        }
        let owner = Owner::new(&sealing.account_id, new.id);
        let (envelope, key) = seal(refresh_token, sealing.lock.password, &owner).await?;
        self.kept.require(new.sign_in)?;
        let connection = self
            .account
            .store_sealed_minecraft_sign_in(new.id, &envelope, None)
            .await?;
        self.kept.forget_connection(new.sign_in, new.id);
        self.kept.ask_every_time(sealing.lock.ask_every_time)?;
        self.kept
            .keep_key(new.sign_in, new.id, &AccountKey { owner, key });
        self.start(new.sign_in, session?, connection).await
    }

    /// Keeps the session of a new connection.
    async fn start(
        &self,
        sign_in: u64,
        session: MinecraftSession,
        connection: Connection,
    ) -> Result<(MinecraftSession, Connection)> {
        self.kept
            .keep_session(sign_in, session.clone(), &connection)?;
        let connection = self.introduce(&session.profile, connection).await;
        Ok((session, connection))
    }
}
