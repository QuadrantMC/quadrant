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

/// Why connecting didn't work. Each program has its own words for these.
#[derive(Debug)]
pub enum ConnectError {
    /// The browser brought no code, so nothing changed.
    NoAnswer(NoAnswer),
    /// The account that was signed in to can't be connected, or isn't seen to
    /// be the one to connect again. That one is as it was.
    Unfit(MinecraftError),
    /// The connection may have been stored nonetheless, for example when Xbox
    /// Live wants something from the user first. [`Minecraft::status`] tells.
    ///
    /// The one that was to be connected again is still there, unless nobody knew
    /// whose it was: its sign-in is then replaced at once, and after
    /// [`MinecraftError::NoMinecraft`] it is gone.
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
    /// The connection that is to be made anew.
    again: Option<ConnectionId>,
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
    /// account is connected already, this replaces that connection.
    ///
    /// The connection `again` stays as it is until the new sign-in is seen to
    /// be the same player's, and anybody else's is refused. Without a `lock`
    /// the API stores a sign-in before that, so it becomes another connection,
    /// which then takes the place of `again`: the id is a new one afterwards.
    /// Only where nobody knows whose `again` is, its sign-in is replaced at
    /// once.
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
        // All before the browser opens, so a failure costs no sign-in there.
        let mut known = None;
        let mut replaces = None;
        let again = match again {
            Some(id) => Some(self.at(id, |id| self.connection(id)).await?),
            None => None,
        };
        if let Some(connection) = &again {
            replaces = Some(connection.id);
            if let Some(player) = self.player_of(connection) {
                known = Some(player.uuid);
                if lock.is_none() {
                    replaces = None;
                    // The API has to know whose this one is to replace it. If
                    // it has another one of that player, telling it deletes
                    // that, which waits until the new sign-in is there.
                    if !self.has_a_double(connection, player.uuid).await? {
                        self.store_profile(&player, connection).await?;
                    }
                }
            }
        }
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
            .start_minecraft_connection(listener.port(), replaces)
            .await?;
        open(&start.authorize_url);
        let code = Secret::new(listener.code(&start.state, &pages, cancelled).await?);
        let sign_in = SignIn {
            sign_in,
            id: start.id,
            again: again.map(|connection| connection.id),
            code,
            state: start.state,
        };
        // To the end: what waits for it can disconnect the account, and has to
        // be done after this then.
        let _working = self.work.lock().await;
        let (session, connection) = match sealing {
            None => self.store_open(sign_in, known).await,
            Some(sealing) => self.store_locked(sign_in, sealing, known).await,
        }?;
        self.keep_skin(&session).await;
        Ok(connection)
    }

    /// Whether the API knows another connection of `player`, whom only this
    /// computer knows to be this one's too.
    async fn has_a_double(&self, connection: &Connection, player: Uuid) -> Result<bool> {
        if connection.uuid.is_some() {
            return Ok(false);
        }
        let mut others = self.connections().await?.connections.into_iter();
        Ok(others.any(|other| other.uuid == Some(player)))
    }

    /// Whose a connection is, as far as the API or this computer knows.
    fn player_of(&self, connection: &Connection) -> Option<Profile> {
        match (connection.uuid, &connection.name) {
            (Some(uuid), Some(name)) => Some(Profile {
                uuid,
                name: name.clone(),
            }),
            _ => {
                let mut players = self.kept.players().into_iter();
                let proven = players.find(|proven| proven.is_of(connection))?;
                Some(proven.profile)
            }
        }
    }

    /// Stores the sign-in, beside the connection of the player `known` if there
    /// is one, which goes once this is seen to be theirs too.
    async fn store_open(
        &self,
        new: SignIn,
        known: Option<Uuid>,
    ) -> Result<(MinecraftSession, Connection), ConnectError> {
        let (tokens, connection) = self
            .account
            .finish_minecraft_connection(&new.code, &new.state)
            .await?;
        if connection.id != new.id {
            return Err(bad_response().into());
        }
        self.kept.forget_connection(new.sign_in, new.id);
        match fitting(self.log_in(&tokens.access_token).await, known) {
            Err(refusal) => {
                // Another account's connection isn't this one's to delete.
                self.kept.require(new.sign_in)?;
                if let Err(error) = self.account.disconnect_minecraft(new.id).await {
                    log::warn!("Couldn't disconnect a refused Minecraft account: {error}");
                }
                Err(if new.again == Some(new.id) {
                    ConnectError::Minecraft(refusal)
                } else {
                    ConnectError::Unfit(refusal)
                })
            }
            Ok(session) if known.is_some() => {
                let session = session?;
                if let Some(older) = new.again {
                    self.name_older(&session.profile, older).await?;
                }
                let connection = self.replace_older(&session.profile, connection).await?;
                self.kept
                    .keep_session(new.sign_in, session.clone(), &connection)?;
                Ok((session, connection))
            }
            Ok(session) => Ok(self.start(new.sign_in, session?, connection).await?),
        }
    }

    /// Tells the API whose the connection to be made anew is, if that waited
    /// for the new sign-in.
    async fn name_older(&self, profile: &Profile, id: ConnectionId) -> Result<()> {
        let older = match self.connection(id).await {
            Err(MinecraftError::NotConnected) => return Ok(()),
            older => older?,
        };
        let is_theirs = |player: Profile| player.uuid == profile.uuid;
        if older.uuid.is_none() && self.player_of(&older).is_some_and(is_theirs) {
            self.store_profile(profile, &older).await?;
        }
        Ok(())
    }

    /// Tells the API whose the new connection is, for which it deletes the
    /// player's older one and hands over its place and its default.
    ///
    /// Fails when the API has both afterwards. Neither is deleted from here
    /// then, because without a clear answer the new one can be all that is
    /// left. It has no name yet, and [`Minecraft::check`] of it does the rest.
    async fn replace_older(&self, profile: &Profile, new: Connection) -> Result<Connection> {
        let stored = self.store_profile(profile, &new).await;
        // This drops what is kept of the older one. It is also how a change is
        // seen whose answer got lost.
        match (stored, self.connection(new.id).await) {
            (_, Ok(now)) if now.is_of(profile) => Ok(now),
            (Ok(named), _) => Ok(named.unwrap_or(new)),
            (Err(error), _) => Err(error),
        }
    }

    async fn store_locked(
        &self,
        new: SignIn,
        sealing: Sealing,
        known: Option<Uuid>,
    ) -> Result<(MinecraftSession, Connection), ConnectError> {
        let tokens = self
            .account
            .redeem_minecraft_code(&new.code, &new.state)
            .await?;
        let refresh_token = tokens.refresh_token.ok_or_else(bad_response)?;
        // Nothing is stored yet, so after a refusal an older connection stays.
        let session =
            fitting(self.log_in(&tokens.access_token).await, known).map_err(ConnectError::Unfit)?;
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
        Ok(self.start(new.sign_in, session?, connection).await?)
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

/// The outcome of a new sign-in's first session, or why the sign-in must not be
/// kept: it is to an account without Minecraft, or not seen to be to the one of
/// the player `known`.
fn fitting(
    session: Result<MinecraftSession>,
    known: Option<Uuid>,
) -> Result<Result<MinecraftSession>> {
    match (session, known) {
        (Ok(session), Some(known)) if session.profile.uuid != known => {
            Err(MinecraftError::OtherAccount)
        }
        (Err(error @ MinecraftError::NoMinecraft), _) | (Err(error), Some(_)) => Err(error),
        (session, _) => Ok(session),
    }
}
