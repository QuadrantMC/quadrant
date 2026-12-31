//! What this computer keeps of the connected Minecraft accounts: the sessions
//! in memory, and the data keys and the verified players in the keyring. Each
//! connection has entries of its own there, since Windows takes only short
//! ones, and [`KNOWN`] has the connections there can be entries of.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

use chrono::{DateTime, Duration, Utc};
use quadrant_core::{
    account::minecraft::{
        Connection, ConnectionId,
        envelope::{DataKey, Owner},
        offline_name::OfflineName,
        secret::Secret,
        xbox::{MinecraftSession, Profile},
    },
    error::ErrorCode,
    ports::{SecretStore as _, SettingsStore as _},
    settings::{ASK_MINECRAFT_PASSWORD, Setting},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{MinecraftError, Result};
use crate::{
    config_store::ConfigStore,
    keyring::{KeyringSecretStore, LAST_LOGIN},
};

/// The connections as they were last heard of, the default one first, and any
/// other that has something in the keyring. It names nobody.
const KNOWN: Setting<Known> = Setting::new("minecraftAccounts", Known::default);

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
struct Known(Vec<ConnectionId>);

impl From<Known> for Value {
    fn from(Known(ids): Known) -> Self {
        // Without any there is no setting.
        if ids.is_empty() {
            Self::Null
        } else {
            ids.into()
        }
    }
}

/// How long a player who can reach the network plays offline without a new
/// proof that the game is theirs.
const PROOF_LASTS: Duration = Duration::days(30);

/// The keyring entry of a connection's data key: whose envelope it opens, a
/// colon and the key.
fn data_key(id: ConnectionId) -> String {
    format!("minecraftDataKey-{id}")
}

/// The keyring entry of a connection's [`Verified`] player, as JSON.
fn player_key(id: ConnectionId) -> String {
    format!("minecraftPlayer-{id}")
}

/// The keyring entry of the [`OfflineNames`], as JSON.
const OFFLINE_NAMES: &str = "minecraftOfflineNames";

/// The names that the user made up to play offline with, in the order they were
/// added. They are in the keyring since `config.json` names nobody.
#[derive(Default, Serialize, Deserialize)]
struct OfflineNames {
    /// As in [`Verified`].
    login: Option<String>,
    names: Vec<OfflineName>,
}

/// A player who had a Minecraft session on this computer, which proves that the
/// game is theirs. It is in the keyring rather than in a file, so that nobody
/// takes it for something to edit.
#[derive(Serialize, Deserialize)]
struct Verified {
    /// [`LAST_LOGIN`] of the sign-in to Quadrant ID it belongs to. A build
    /// without Minecraft accounts signs out and in without deleting this.
    login: Option<String>,
    /// The connection it belongs to, as in [`Held`].
    connected_at: DateTime<Utc>,
    uuid: Uuid,
    name: String,
    /// When that session was got.
    at: DateTime<Utc>,
}

/// A player who may play offline.
pub(super) struct Proven {
    pub(super) id: ConnectionId,
    /// As in [`Held`].
    connected_at: DateTime<Utc>,
    pub(super) profile: Profile,
    /// Whether the proof counts only while no new one can be got.
    pub(super) is_old: bool,
}

impl Proven {
    /// Whether the proof is from this sign-in, not only from this id.
    pub(super) fn is_of(&self, connection: &Connection) -> bool {
        self.id == connection.id && self.connected_at == connection.connected_at
    }
}

/// Whose envelope a data key opens, and the key.
pub(super) struct AccountKey {
    pub(super) owner: Owner,
    pub(super) key: DataKey,
}

pub(super) struct Kept {
    secrets: KeyringSecretStore,
    config: ConfigStore,
    state: Mutex<State>,
}

/// The session of a connection.
struct Held {
    session: MinecraftSession,
    /// When the connection was made, which tells it from a later sign-in under
    /// the same id.
    connected_at: DateTime<Utc>,
}

#[derive(Default)]
struct State {
    /// [`LAST_LOGIN`] when this was last read. Another one is another
    /// process's sign-in.
    login: Option<String>,
    /// Counts the sign-ins and sign-outs, so nothing that began before one is
    /// kept after it.
    sign_in: u64,
    /// Counts what was kept, so an older answer about the connections doesn't
    /// throw away something newer.
    changes: u64,
    sessions: HashMap<ConnectionId, Held>,
    /// Every player that was heard of since the sign-in, also of a connection
    /// that is gone or refused by now.
    heard_of: HashMap<Uuid, String>,
    /// The revision of the envelope that a stored key was last seen to open.
    key_fits: HashMap<ConnectionId, i64>,
    /// Whose the API last said that each connection is. Those that are gone
    /// stay, for [`Kept::named`].
    named: HashMap<ConnectionId, Uuid>,
}

impl State {
    /// Forgets the account that was signed in.
    fn start_over(&mut self) {
        self.sign_in += 1;
        self.changes += 1;
        self.sessions.clear();
        self.heard_of.clear();
        self.key_fits.clear();
        self.named.clear();
    }
}

impl Kept {
    pub(super) fn new(secrets: KeyringSecretStore, config: ConfigStore) -> Self {
        Self {
            secrets,
            config,
            state: Mutex::default(),
        }
    }

    /// Names whoever is signed in now, for the methods that take a `sign_in`.
    /// They do nothing once that is over.
    pub(super) fn sign_in(&self) -> u64 {
        self.state().sign_in
    }

    /// For [`Self::follow`].
    pub(super) fn changes(&self) -> u64 {
        self.state().changes
    }

    /// The session, while it is good.
    pub(super) fn session(&self, id: ConnectionId) -> Option<MinecraftSession> {
        let state = self.state();
        let held = state.sessions.get(&id)?;
        held.session.is_fresh().then(|| held.session.clone())
    }

    /// Fails when the account of `sign_in` is no longer signed in.
    pub(super) fn require(&self, sign_in: u64) -> Result<()> {
        self.state_of(sign_in).map(drop)
    }

    /// Drops what belongs to connections that are gone, over or made anew, as
    /// `connections` are all there are.
    pub(super) fn follow(&self, changes: u64, connections: &[Connection]) {
        let mut state = self.state();
        state.heard_of.extend(
            connections
                .iter()
                .filter_map(|connection| Some((connection.uuid?, connection.name.clone()?))),
        );
        if state.changes != changes {
            return;
        }
        let ids: Vec<_> = connections.iter().map(|connection| connection.id).collect();
        for id in self.known() {
            if !ids.contains(&id) {
                self.forget(&mut state, id);
            }
        }
        for connection in connections {
            let id = connection.id;
            match connection.uuid {
                Some(uuid) => state.named.insert(id, uuid),
                None => state.named.remove(&id),
            };
            let is_other = state.sessions.get(&id).is_some_and(|held| {
                let player = held.session.profile.uuid;
                held.connected_at != connection.connected_at
                    || connection.uuid.is_some_and(|uuid| uuid != player)
            });
            if is_other {
                state.sessions.remove(&id);
            }
            // Another computer may have been told that the sign-in is over.
            if self.stored_player(id).is_some_and(|player| {
                connection.needs_reconnect || player.connected_at != connection.connected_at
            }) {
                self.delete_player(id);
            }
        }
        self.keep_known(|known| known.clone_from(&ids));
    }

    /// Forgets everything of the account, for a sign-out or another sign-in.
    /// What is under way for it keeps nothing afterwards.
    pub(super) fn forget_account(&self) -> quadrant_core::Result<()> {
        let mut state = self.state();
        state.start_over();
        let mut forgotten = self.secrets.delete_secret(OFFLINE_NAMES);
        for id in self.known() {
            let deleted =
                [player_key(id), data_key(id)].map(|key| self.secrets.delete_secret(&key));
            forgotten = forgotten.and(deleted.into_iter().collect());
        }
        if forgotten.is_ok() {
            self.config
                .edit(|values| KNOWN.write(values, Known::default()))?;
        }
        forgotten
    }

    pub(super) fn keep_session(
        &self,
        sign_in: u64,
        session: MinecraftSession,
        connection: &Connection,
    ) -> Result<()> {
        let mut state = self.state_of(sign_in)?;
        let verified = Verified {
            login: state.login.clone(),
            connected_at: connection.connected_at,
            uuid: session.profile.uuid,
            name: session.profile.name.clone(),
            at: Utc::now(),
        };
        self.keep_player(connection.id, &verified);
        state.heard_of.insert(verified.uuid, verified.name);
        let held = Held {
            session,
            connected_at: connection.connected_at,
        };
        state.sessions.insert(connection.id, held);
        state.changes += 1;
        Ok(())
    }

    /// Forgets everything of a connection that is gone.
    pub(super) fn forget_connection(&self, sign_in: u64, id: ConnectionId) {
        if let Ok(mut state) = self.state_of(sign_in) {
            state.changes += 1;
            self.forget(&mut state, id);
        }
    }

    fn forget(&self, state: &mut State, id: ConnectionId) {
        state.sessions.remove(&id);
        state.key_fits.remove(&id);
        self.delete_key(id);
        self.delete_player(id);
    }

    /// Forgets what a password locked meanwhile. Who the player is stays true.
    pub(super) fn lock(&self, sign_in: u64, id: ConnectionId) {
        if let Ok(mut state) = self.state_of(sign_in) {
            state.sessions.remove(&id);
            state.changes += 1;
            self.delete_key(id);
        }
    }

    /// Forgets who the player is once Microsoft or Minecraft refused them.
    pub(super) fn forget_player(&self, sign_in: u64, id: ConnectionId) {
        if let Ok(_state) = self.state_of(sign_in) {
            self.delete_player(id);
        }
    }

    /// The players who last had a session for the account that is signed in
    /// now, the one of the default connection first.
    pub(super) fn players(&self) -> Vec<Proven> {
        let state = self.state();
        let ids = self.known().into_iter();
        let proven = ids.filter_map(|id| {
            let player = self.stored_player(id)?;
            let age = Utc::now() - player.at;
            (player.login == state.login).then_some(Proven {
                id,
                connected_at: player.connected_at,
                profile: Profile {
                    uuid: player.uuid,
                    name: player.name,
                },
                // One from the future is as good as none.
                is_old: !(Duration::zero()..PROOF_LASTS).contains(&age),
            })
        });
        proven.collect()
    }

    /// Everybody that is known here, whether or not they may play.
    pub(super) fn everybody(&self) -> Vec<Profile> {
        let state = self.state();
        let stored = self.known().into_iter();
        let stored = stored.filter_map(|id| self.stored_player(id));
        let stored = stored.map(|player| (player.uuid, player.name));
        let heard_of = state.heard_of.clone().into_iter();
        let players = stored.chain(heard_of);
        let players = players.map(|(uuid, name)| Profile { uuid, name });
        let made_up = self.stored_names(&state).unwrap_or_default().into_iter();
        players.chain(made_up.map(|name| name.profile())).collect()
    }

    /// The names that were added since the account signed in.
    pub(super) fn offline_names(&self) -> Result<Vec<OfflineName>> {
        self.stored_names(&self.state())
    }

    /// Fails with [`MinecraftError::NameTaken`] when a connected account or
    /// another name here is called the same.
    pub(super) fn add_offline_name(&self, sign_in: u64, name: OfflineName) -> Result<()> {
        let state = self.state_of(sign_in)?;
        let mut names = self.stored_names(&state)?;
        let is_taken = self.known().into_iter().any(|id| {
            let played = self.stored_player(id).map(|player| player.name);
            let said = state
                .named
                .get(&id)
                .and_then(|uuid| state.heard_of.get(uuid));
            played.iter().chain(said).any(|other| name.is_like(other))
        }) || names
            .iter()
            .any(|other| name.is_like(&other.profile().name));
        if is_taken {
            return Err(MinecraftError::NameTaken);
        }
        names.push(name);
        self.keep_names(&state, names)
    }

    pub(super) fn remove_offline_name(&self, sign_in: u64, player: Uuid) -> Result<()> {
        let mut state = self.state_of(sign_in)?;
        let (gone, left): (Vec<_>, Vec<_>) = self
            .stored_names(&state)?
            .into_iter()
            .partition(|name| name.uuid() == player);
        if gone.is_empty() {
            return Ok(());
        }
        self.keep_names(&state, left)?;
        // It is still in the logs of what they played.
        let gone = gone.iter().map(OfflineName::profile);
        state
            .heard_of
            .extend(gone.map(|player| (player.uuid, player.name)));
        Ok(())
    }

    fn stored_names(&self, state: &State) -> Result<Vec<OfflineName>> {
        let text = self.secrets.get_secret(OFFLINE_NAMES)?;
        let stored: OfflineNames = text
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Ok(match stored.login == state.login {
            true => stored.names,
            false => Vec::new(),
        })
    }

    fn keep_names(&self, state: &State, names: Vec<OfflineName>) -> Result<()> {
        let names = OfflineNames {
            login: state.login.clone(),
            names,
        };
        let text = serde_json::to_string(&names).map_err(anyhow::Error::from)?;
        Ok(self.secrets.set_secret(OFFLINE_NAMES, &text)?)
    }

    /// Whose the last session of a connection was.
    pub(super) fn player(&self, id: ConnectionId) -> Option<Uuid> {
        let _state = self.state();
        Some(self.stored_player(id)?.uuid)
    }

    /// Whose the API said that a connection is, or was while it was there.
    pub(super) fn named(&self, id: ConnectionId) -> Option<Uuid> {
        self.state().named.get(&id).copied()
    }

    /// Takes in that the API knows whose a connection is now.
    pub(super) fn name(&self, id: ConnectionId, player: Uuid) {
        self.state().named.insert(id, player);
    }

    /// The default connection, as far as this computer heard.
    pub(super) fn default_id(&self) -> Option<ConnectionId> {
        let _state = self.state();
        self.known().first().copied()
    }

    fn known(&self) -> Vec<ConnectionId> {
        self.config
            .get(&KNOWN)
            .unwrap_or_else(|error| {
                log::warn!("Couldn't read which Minecraft accounts are known: {error:#}");
                Known::default()
            })
            .0
    }

    fn keep_known(&self, change: impl Fn(&mut Vec<ConnectionId>)) {
        let mut known = self.known();
        change(&mut known);
        if known == self.known() {
            return;
        }
        let kept = self.config.edit(|values| {
            let Known(mut known) = KNOWN.read(values);
            change(&mut known);
            KNOWN.write(values, Known(known));
        });
        if let Err(error) = kept {
            log::warn!("Couldn't keep which Minecraft accounts there are: {error:#}");
        }
    }

    /// Before anything of it goes into the keyring, so that it is found again.
    fn know(&self, id: ConnectionId) {
        self.keep_known(|known| {
            if !known.contains(&id) {
                known.push(id);
            }
        });
    }

    /// Without it there is no playing offline, which is no reason to fail.
    fn keep_player(&self, id: ConnectionId, verified: &Verified) {
        self.know(id);
        let kept = serde_json::to_string(verified)
            .map_err(anyhow::Error::from)
            .and_then(|text| self.secrets.set_secret(&player_key(id), &text));
        if let Err(error) = kept {
            log::warn!("Couldn't keep who plays Minecraft: {error:#}");
        }
    }

    fn stored_player(&self, id: ConnectionId) -> Option<Verified> {
        let text = self.secrets.get_secret(&player_key(id)).ok()??;
        serde_json::from_str(&text).ok()
    }

    fn delete_player(&self, id: ConnectionId) {
        if let Err(error) = self.secrets.delete_secret(&player_key(id)) {
            log::warn!("Couldn't delete who plays Minecraft: {error:#}");
        }
    }

    /// Without it the password is asked for again, which is no reason to fail.
    pub(super) fn keep_key(&self, sign_in: u64, id: ConnectionId, key: &AccountKey) {
        // The guard is held until the end, so that signing out waits and then
        // deletes the key.
        let Ok(mut state) = self.state_of(sign_in) else {
            return;
        };
        state.changes += 1;
        state.key_fits.remove(&id);
        if self.asks_every_time().unwrap_or(true) {
            return self.delete_key(id);
        }
        self.know(id);
        let (owner, key) = (key.owner.as_text(), key.key.to_text());
        let text = Secret::new(format!("{owner}:{}", key.expose()));
        if let Err(error) = self.secrets.set_secret(&data_key(id), text.expose()) {
            log::warn!("Couldn't keep the Minecraft key: {error:#}");
        }
    }

    pub(super) fn forget_key(&self, sign_in: u64, id: ConnectionId) {
        if let Ok(mut state) = self.state_of(sign_in) {
            state.changes += 1;
            self.delete_key(id);
        }
    }

    /// Whether the stored key is known to open the envelope at `revision`.
    pub(super) fn key_fits(&self, id: ConnectionId, revision: i64) -> bool {
        self.state().key_fits.get(&id) == Some(&revision)
    }

    /// Takes in whether the stored key opens the envelope at `revision`, and
    /// forgets one that doesn't. Nothing of that counts once something was kept
    /// since `changes`, which can have been another key.
    pub(super) fn tried_key(&self, changes: u64, id: ConnectionId, revision: i64, fits: bool) {
        let mut state = self.state();
        if state.changes != changes {
            return;
        }
        if fits {
            state.key_fits.insert(id, revision);
        } else {
            state.key_fits.remove(&id);
            self.delete_key(id);
        }
    }

    /// Deletes a key that is of no more use, so failing to does no harm.
    fn delete_key(&self, id: ConnectionId) {
        if let Err(error) = self.secrets.delete_secret(&data_key(id)) {
            log::warn!("Couldn't delete the Minecraft key: {error:#}");
        }
    }

    pub(super) fn stored_key(&self, id: ConnectionId) -> Result<Option<AccountKey>> {
        if self.asks_every_time()? {
            // The setting can have been changed without `ask_every_time`.
            self.delete_key(id);
            return Ok(None);
        }
        let Some(text) = self.secrets.get_secret(&data_key(id))?.map(Secret::new) else {
            return Ok(None);
        };
        Ok(text.expose().rsplit_once(':').and_then(|(owner, key)| {
            Some(AccountKey {
                owner: Owner::from_text(owner),
                key: DataKey::from_text(&Secret::new(key.to_string()))?,
            })
        }))
    }

    pub(super) fn asks_every_time(&self) -> Result<bool> {
        Ok(self.config.get(&ASK_MINECRAFT_PASSWORD)?)
    }

    pub(super) fn ask_every_time(&self, ask: bool) -> Result<()> {
        self.config
            .change(|values| ASK_MINECRAFT_PASSWORD.write(values, ask))?;
        if ask {
            for id in self.known() {
                self.secrets.delete_secret(&data_key(id))?;
            }
        }
        Ok(())
    }

    fn state(&self) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Ok(login) = self.config.get(&LAST_LOGIN)
            && login != state.login
        {
            state.login = login;
            state.start_over();
        }
        state
    }

    fn state_of(&self, sign_in: u64) -> Result<MutexGuard<'_, State>> {
        let state = self.state();
        if state.sign_in != sign_in {
            return Err(anyhow::Error::from(ErrorCode::SignedOut).into());
        }
        Ok(state)
    }

    /// Has the proof of everybody here be as old as this.
    #[cfg(test)]
    pub(super) fn age_players(&self, age: Duration) {
        for id in self.known() {
            if let Some(mut verified) = self.stored_player(id) {
                verified.at -= age;
                self.keep_player(id, &verified);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, Utc};
    use quadrant_core::account::minecraft::{
        Protection, envelope::Envelope, secret::Password, xbox::Profile,
    };

    use super::*;
    use crate::testing::Folders;

    #[test]
    fn nothing_is_kept_of_a_sign_in_that_is_over() {
        let folders = Folders::new();
        let kept = Kept::new(folders.secrets(), folders.config.clone());
        let token = Secret::new("token".into());
        let password = Password::new("p".into()).unwrap();
        let id = ConnectionId(Uuid::from_u128(7));
        let owner = Owner::new("user-1", id);
        let (_, key) = Envelope::seal(&token, &password, &owner).unwrap();
        let key = AccountKey { owner, key };
        let session = MinecraftSession {
            access_token: token,
            profile: Profile {
                uuid: Uuid::nil(),
                name: "Notch".to_string(),
            },
            expires_at: Utc::now() + Duration::days(1),
        };
        let connection = Connection {
            id,
            is_default: true,
            protection: Protection::Password,
            revision: 1,
            needs_reconnect: false,
            uuid: None,
            name: None,
            connected_at: Utc::now(),
        };
        let keep = |sign_in| {
            kept.keep_key(sign_in, id, &key);
            kept.keep_session(sign_in, session.clone(), &connection)
                .is_ok()
        };

        let over = kept.sign_in();
        kept.forget_account().unwrap();
        assert!(!keep(over));
        assert!(kept.session(id).is_none() && kept.stored_key(id).unwrap().is_none());

        let over = kept.sign_in();
        assert!(keep(over));
        // As another process does when it signs in.
        folders.set(&LAST_LOGIN, Some("another".to_string()));
        assert!(kept.session(id).is_none());
        assert!(!keep(over));
        assert!(keep(kept.sign_in()));
    }
}
