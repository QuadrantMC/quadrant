//! Who a game is started for: which of the connected accounts, and whether
//! with a session or offline.

use quadrant_core::{
    account::minecraft::{
        Connection, ConnectionId, MinecraftError,
        offline_name::{OfflineName, is_of_name},
        xbox::{MinecraftSession, Profile},
    },
    error::is_unreachable,
};
use uuid::Uuid;

use super::{Minecraft, kept::Proven};

/// Who should play. The default account plays unless one is chosen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlayAs {
    /// The id of a Minecraft account, not of its connection, or of a name that
    /// was made up to play offline with.
    pub account: Option<Uuid>,
    /// Starts the game without a session: nothing is asked for one, and no
    /// server lets the player in that checks who they are.
    pub offline: bool,
}

/// Who the game can be started for.
#[derive(Debug, Clone)]
pub enum Player {
    Online(MinecraftSession),
    /// The player of the last session here, by choice or because a server that
    /// is needed for a new one can't be reached. Or a made-up name, which only
    /// ever plays offline.
    Offline(Profile),
}

/// Why there is nobody to play as.
#[derive(Debug)]
pub struct NoPlayer {
    pub error: MinecraftError,
    /// The connection it is about, where one was found.
    /// [`Minecraft::unlock`] takes it for `PasswordRequired`.
    pub connection: Option<ConnectionId>,
    /// Whose that is, if known.
    pub name: Option<String>,
}

impl From<MinecraftError> for NoPlayer {
    fn from(error: MinecraftError) -> Self {
        Self {
            error,
            connection: None,
            name: None,
        }
    }
}

/// The connection that is to play.
struct Chosen {
    id: ConnectionId,
    name: Option<String>,
}

impl From<Connection> for Chosen {
    fn from(connection: Connection) -> Self {
        Self {
            id: connection.id,
            name: connection.name,
        }
    }
}

impl From<Proven> for Chosen {
    fn from(proven: Proven) -> Self {
        Self {
            id: proven.id,
            name: Some(proven.profile.name),
        }
    }
}

impl Minecraft {
    /// Whoever can play offline on this computer, the default account first.
    /// The others have to play online here once.
    pub fn offline_players(&self) -> Vec<Profile> {
        let players = self.kept.players().into_iter();
        players.map(|proven| proven.profile).collect()
    }

    /// The names that were made up to play offline with. They can play while a
    /// connected account owns the game.
    pub fn offline_names(&self) -> Result<Vec<Profile>, MinecraftError> {
        let names = self.kept.offline_names()?;
        Ok(names.iter().map(OfflineName::profile).collect())
    }

    /// Lets the user play offline as `name` on this computer, once one of the
    /// connected accounts has proven that they own the game.
    pub async fn add_offline_name(&self, name: OfflineName) -> Result<(), MinecraftError> {
        self.account.access_token()?;
        let sign_in = self.kept.sign_in();
        self.prove_ownership()
            .await
            .map_err(|nobody| nobody.error)?;
        // Says how the accounts are called that never played here.
        if let Err(error) = self.connections().await {
            log::warn!("Only the accounts known here keep their names: {error}");
        }
        self.kept.add_offline_name(sign_in, name)
    }

    /// `player` is the id of a made-up name. The worlds keep what they have of
    /// that player, who is the same one once the name is added again.
    pub fn remove_offline_name(&self, player: Uuid) -> Result<(), MinecraftError> {
        self.kept.remove_offline_name(self.kept.sign_in(), player)
    }

    /// Makes sure that one of the connected accounts owns the game, by the same
    /// proof that it would play offline with itself. An old proof counts only
    /// while no new one can be got.
    pub(super) async fn prove_ownership(&self) -> Result<(), NoPlayer> {
        let is_away = |error: &MinecraftError| matches!(error, MinecraftError::Failed(reason) if is_unreachable(reason));
        let proven = self.kept.players();
        if proven.iter().any(|proven| !proven.is_old) {
            return Ok(());
        }
        let connections = match self.connections().await {
            Err(error) if is_away(&error) && !proven.is_empty() => return Ok(()),
            status => status?.connections,
        };
        let mut refusal = None;
        for connection in connections {
            let error = match self.session(connection.id).await {
                Ok(_) => return Ok(()),
                Err(error) => error,
            };
            let mut proven = self.kept.players().into_iter();
            if is_away(&error) && proven.any(|proven| proven.id == connection.id) {
                return Ok(());
            }
            let is_better = matches!(error, MinecraftError::PasswordRequired)
                && !refusal.as_ref().is_some_and(|NoPlayer { error, .. }| {
                    matches!(error, MinecraftError::PasswordRequired)
                });
            // The user has the way out of that one at hand.
            if refusal.is_none() || is_better {
                refusal = Some(NoPlayer {
                    error,
                    connection: Some(connection.id),
                    name: connection.name,
                });
            }
        }
        Err(refusal.unwrap_or_else(|| MinecraftError::NotConnected.into()))
    }

    /// A session of the account that is to play, or the player it was last for
    /// on this computer while there is no network. Any refusal stays one, and
    /// after one that says the game isn't this account's, there is no offline
    /// play either.
    ///
    /// A chosen account that isn't connected fails with
    /// [`MinecraftError::AccountGone`], and an offline name that was removed with
    /// [`MinecraftError::NameGone`]: no other ever plays in its place.
    pub async fn player(&self, who: PlayAs) -> Result<Player, NoPlayer> {
        // The keyring has nobody's players once nobody is signed in, but
        // another process may have seen to that a moment ago.
        self.account.access_token().map_err(MinecraftError::from)?;
        if let Some(account) = who.account {
            let mut made_up = self.offline_names()?.into_iter();
            if let Some(profile) = made_up.find(|profile| profile.uuid == account) {
                self.prove_ownership().await?;
                return Ok(Player::Offline(profile));
            }
            if is_of_name(account) {
                return Err(MinecraftError::NameGone.into());
            }
        }
        if who.offline {
            return self.offline_player(who.account).await;
        }
        let chosen = self.choose(who.account).await?;
        let error = match self.session_of(chosen.id, who.account).await {
            Ok(session) => return Ok(Player::Online(session)),
            Err(error) => error,
        };
        if matches!(&error, MinecraftError::Failed(reason) if is_unreachable(reason)) {
            let mut players = self.kept.players().into_iter();
            if let Some(proven) = players.find(|proven| proven.id == chosen.id) {
                log::warn!("Playing offline: {error}");
                return Ok(Player::Offline(proven.profile));
            }
        }
        Err(NoPlayer {
            error,
            connection: Some(chosen.id),
            name: chosen.name,
        })
    }

    /// A session of the connection, unless it turns out to be another player's
    /// than `account`: somebody else can have been connected in their place.
    async fn session_of(
        &self,
        id: ConnectionId,
        account: Option<Uuid>,
    ) -> Result<MinecraftSession, MinecraftError> {
        let session = self.session(id).await?;
        if account.is_some_and(|account| account != session.profile.uuid) {
            return Err(MinecraftError::AccountGone);
        }
        Ok(session)
    }

    /// The connection of `account`, or the default one. Without a network it is
    /// the one that this computer last knew as such.
    async fn choose(&self, account: Option<Uuid>) -> Result<Chosen, NoPlayer> {
        let error = match self.connections().await {
            Ok(status) => {
                let mut connections = status.connections.into_iter();
                let (chosen, missing) = match account {
                    None => (connections.next(), MinecraftError::NotConnected),
                    Some(uuid) => (
                        // The API can have been told no name yet.
                        connections.find(|connection| match connection.uuid {
                            Some(known) => known == uuid,
                            None => self.kept.player(connection.id) == Some(uuid),
                        }),
                        MinecraftError::AccountGone,
                    ),
                };
                return Ok(chosen.ok_or(missing)?.into());
            }
            Err(error) => error,
        };
        let is_away = matches!(&error, MinecraftError::Failed(reason) if is_unreachable(reason));
        let known = is_away.then(|| self.known(account)).flatten();
        Ok(known.ok_or(error)?.into())
    }

    fn known(&self, account: Option<Uuid>) -> Option<Proven> {
        let default = self.kept.default_id();
        let mut players = self.kept.players().into_iter();
        players.find(|proven| match account {
            Some(uuid) => proven.profile.uuid == uuid,
            None => Some(proven.id) == default,
        })
    }

    async fn offline_player(&self, account: Option<Uuid>) -> Result<Player, NoPlayer> {
        let proven = self.known(account).ok_or(MinecraftError::NeverOnline)?;
        if !proven.is_old {
            return Ok(Player::Offline(proven.profile));
        }
        let (id, name) = (proven.id, proven.profile.name.clone());
        match self.session_of(id, account).await {
            // The name can be another by now.
            Ok(session) => Ok(Player::Offline(session.profile)),
            Err(MinecraftError::Failed(reason)) if is_unreachable(&reason) => {
                Ok(Player::Offline(proven.profile))
            }
            Err(error) => Err(NoPlayer {
                error,
                connection: Some(id),
                name: Some(name),
            }),
        }
    }
}
