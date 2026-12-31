//! Connecting a Minecraft account through the browser.

use std::future::Future;

use quadrant_core::account::minecraft::{
    Connection, ConnectionId, MinecraftError,
    secret::{Password, Secret},
    xbox::{MinecraftSession, Profile},
};
use url::Url;
use uuid::Uuid;

use super::{AccountKey, Minecraft, Owner, Result, bad_response, seal};
use crate::loopback::{AnswerPages, Loopback, Name, NoAnswer};

/// How to lock a new connection's sign-in.
pub struct Lock {
    pub password: Password,
    /// What [`Minecraft::asks_every_time`] says from this connection on.
    pub ask_every_time: bool,
}

/// What came of connecting.
#[derive(Debug)]
pub struct Connected {
    pub connection: Connection,
    pub player: Profile,
    /// Whose the connection was until now, if the sign-in was to another
    /// Minecraft account than theirs.
    pub instead_of: Option<String>,
}

/// Why connecting didn't work. Each program has its own words for these.
#[derive(Debug)]
pub enum ConnectError {
    /// The browser brought no code, so nothing changed.
    NoAnswer(NoAnswer),
    /// The sign-in was to an account without Minecraft, and took the place of
    /// this player's. Neither is connected now.
    Lost(String),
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
    /// account is connected already, this replaces that connection. A sign-in
    /// to another account than the one of `again` is refused with a `lock`.
    /// Without one the API has stored it before anybody knows whose it is, so
    /// it takes that one's place, and [`Connected::instead_of`] says so.
    pub async fn connect(
        &self,
        again: Option<ConnectionId>,
        lock: Option<Lock>,
        open: impl FnOnce(&Url),
        cancelled: impl Future<Output = ()>,
        pages: AnswerPages,
    ) -> Result<Connected, ConnectError> {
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
    ) -> Result<Connected, ConnectError> {
        let sign_in = self.kept.sign_in();
        // Both before the browser opens, so a failure costs no sign-in there.
        let before = match again {
            Some(id) => self.player_of(self.connection(id).await?),
            None => None,
        };
        let sealing = match lock {
            Some(lock) => Some(Sealing {
                lock,
                account_id: self
                    .account
                    .get_account_info()
                    .await
                    .map_err(MinecraftError::from)?
                    .id,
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
        let is_locked = sealing.is_some();
        let stored = match sealing {
            None => self.store_open(sign_in).await,
            Some(sealing) => {
                let known = before.as_ref().map(|player| player.uuid);
                self.store_locked(sign_in, sealing, known).await
            }
        };
        drop(working);
        let (session, connection) = match (stored, &before) {
            (Err(MinecraftError::NoMinecraft), Some(before)) if !is_locked => {
                return Err(ConnectError::Lost(before.name.clone()));
            }
            (stored, _) => stored?,
        };
        self.keep_skin(&session).await;
        let other = before.filter(|before| before.uuid != session.profile.uuid);
        Ok(Connected {
            connection,
            player: session.profile,
            instead_of: other.map(|before| before.name),
        })
    }

    /// Whose a connection is, as far as the API or this computer knows.
    fn player_of(&self, connection: Connection) -> Option<Profile> {
        match (connection.uuid, connection.name) {
            (Some(uuid), Some(name)) => Some(Profile { uuid, name }),
            _ => {
                let mut players = self.kept.players().into_iter();
                let proven = players.find(|proven| proven.id == connection.id)?;
                Some(proven.profile)
            }
        }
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
        known: Option<Uuid>,
    ) -> Result<(MinecraftSession, Connection)> {
        let tokens = self
            .account
            .redeem_minecraft_code(&new.code, &new.state)
            .await?;
        let refresh_token = tokens.refresh_token.ok_or_else(bad_response)?;
        let session = self.log_in(&tokens.access_token).await;
        // Nothing is stored yet, so an older connection stays. One whose player
        // is known is only replaced by a sign-in that is seen to be theirs.
        match (&session, known) {
            (Ok(session), Some(known)) if session.profile.uuid != known => {
                return Err(MinecraftError::OtherAccount);
            }
            (Err(MinecraftError::NoMinecraft), _) | (Err(_), Some(_)) => {
                return Err(session.unwrap_err());
            }
            _ => {}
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
