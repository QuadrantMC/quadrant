//! What this computer keeps of a connected Minecraft account: the session in
//! memory, and the data key and the verified player in the keyring.

use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Utc};
use quadrant_core::{
    account::minecraft::{
        Connection,
        envelope::DataKey,
        secret::Secret,
        xbox::{MinecraftSession, Profile},
    },
    error::ErrorCode,
    ports::{SecretStore as _, SettingsStore as _},
    settings::ASK_MINECRAFT_PASSWORD,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::Result;
use crate::{
    config_store::ConfigStore,
    keyring::{KeyringSecretStore, LAST_LOGIN},
};

/// The keyring entry of the data key: the id of the Quadrant account, a colon
/// and the key.
const DATA_KEY: &str = "minecraftDataKey";

/// The keyring entry of the [`Verified`] player, as JSON.
const PLAYER: &str = "minecraftPlayer";

/// A player who had a Minecraft session on this computer, which proves that the
/// game is theirs. It is in the keyring rather than in a file, so that nobody
/// takes it for something to edit.
#[derive(Serialize, Deserialize)]
struct Verified {
    /// [`LAST_LOGIN`] of the sign-in to Quadrant ID it belongs to. A build
    /// without Minecraft accounts signs out and in without deleting this.
    login: Option<String>,
    /// The connection it belongs to, as in [`State::session_of`].
    connected_at: DateTime<Utc>,
    uuid: String,
    name: String,
}

/// The account a data key is for, which is part of what it encrypts, and the
/// key.
pub(super) struct AccountKey {
    pub(super) account_id: String,
    pub(super) key: DataKey,
}

pub(super) struct Kept {
    secrets: KeyringSecretStore,
    config: ConfigStore,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// [`LAST_LOGIN`] when this was last read. Another one is another
    /// process's sign-in.
    login: Option<String>,
    /// Counts the sign-ins and sign-outs, so nothing that began before one is
    /// kept after it.
    sign_in: u64,
    /// Counts what was kept, so an older answer about the connection doesn't
    /// throw away something newer.
    changes: u64,
    session: Option<MinecraftSession>,
    /// When the connection the session came from was made, which tells it from
    /// one that replaced it.
    session_of: Option<DateTime<Utc>>,
    /// The revision of the envelope that the stored key was last seen to open.
    key_fits: Option<i64>,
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
    pub(super) fn session(&self) -> Option<MinecraftSession> {
        let state = self.state();
        state
            .session
            .as_ref()
            .filter(|session| session.is_fresh())
            .cloned()
    }

    /// Fails when the account of `sign_in` is no longer signed in.
    pub(super) fn require(&self, sign_in: u64) -> Result<()> {
        self.state_of(sign_in).map(drop)
    }

    /// Drops what belongs to a connection that another computer removed or
    /// replaced.
    pub(super) fn follow(&self, changes: u64, connection: Option<&Connection>) {
        let mut state = self.state();
        if state.changes != changes {
            return;
        }
        match connection {
            None => {
                state.session = None;
                self.delete_key();
                self.delete_player();
            }
            Some(connection) => {
                let replaced = state.session_of != Some(connection.connected_at);
                let is_another = |session: &mut MinecraftSession| {
                    connection.uuid.as_deref().is_some_and(|uuid| {
                        Uuid::parse_str(uuid).ok() != Some(session.profile.uuid)
                    })
                };
                state
                    .session
                    .take_if(|session| replaced || is_another(session));
                if self
                    .stored_player()
                    .is_some_and(|player| player.connected_at != connection.connected_at)
                {
                    self.delete_player();
                }
            }
        }
    }

    /// Forgets everything of the account, for a sign-out or another sign-in.
    /// What is under way for it keeps nothing afterwards.
    pub(super) fn forget_account(&self) -> quadrant_core::Result<()> {
        let mut state = self.state();
        state.sign_in += 1;
        state.changes += 1;
        state.session = None;
        self.secrets
            .delete_secret(PLAYER)
            .and(self.secrets.delete_secret(DATA_KEY))
    }

    pub(super) fn keep_session(
        &self,
        sign_in: u64,
        session: MinecraftSession,
        connection: &Connection,
    ) -> Result<()> {
        let mut state = self.state_of(sign_in)?;
        self.keep_player(&Verified {
            login: state.login.clone(),
            connected_at: connection.connected_at,
            uuid: session.profile.uuid.to_string(),
            name: session.profile.name.clone(),
        });
        state.session = Some(session);
        state.session_of = Some(connection.connected_at);
        state.changes += 1;
        Ok(())
    }

    /// Forgets everything of a connection that is gone.
    pub(super) fn forget_connection(&self, sign_in: u64) {
        if let Ok(mut state) = self.state_of(sign_in) {
            state.session = None;
            state.changes += 1;
            self.delete_key();
            self.delete_player();
        }
    }

    /// Forgets what a password locked meanwhile. Who the player is stays true.
    pub(super) fn lock(&self, sign_in: u64) {
        if let Ok(mut state) = self.state_of(sign_in) {
            state.session = None;
            state.changes += 1;
            self.delete_key();
        }
    }

    /// Forgets who the player is once Microsoft or Minecraft refused them.
    pub(super) fn forget_player(&self, sign_in: u64) {
        if let Ok(_state) = self.state_of(sign_in) {
            self.delete_player();
        }
    }

    /// Whoever last had a session for the account that is signed in now.
    pub(super) fn player(&self) -> Option<Profile> {
        let state = self.state();
        let player = self.stored_player()?;
        if player.login != state.login {
            return None;
        }
        Some(Profile {
            uuid: Uuid::parse_str(&player.uuid).ok()?,
            name: player.name,
        })
    }

    /// Without it there is no playing offline, which is no reason to fail.
    fn keep_player(&self, player: &Verified) {
        let kept = serde_json::to_string(player)
            .map_err(anyhow::Error::from)
            .and_then(|text| self.secrets.set_secret(PLAYER, &text));
        if let Err(error) = kept {
            log::warn!("Couldn't keep who plays Minecraft: {error:#}");
        }
    }

    fn stored_player(&self) -> Option<Verified> {
        let text = self.secrets.get_secret(PLAYER).ok()??;
        serde_json::from_str(&text).ok()
    }

    fn delete_player(&self) {
        if let Err(error) = self.secrets.delete_secret(PLAYER) {
            log::warn!("Couldn't delete who plays Minecraft: {error:#}");
        }
    }

    /// Without it the password is asked for again, which is no reason to fail.
    pub(super) fn keep_key(&self, sign_in: u64, key: &AccountKey) {
        // The guard is held until the end, so that signing out waits and then
        // deletes the key.
        let Ok(mut state) = self.state_of(sign_in) else {
            return;
        };
        state.changes += 1;
        state.key_fits = None;
        if self.asks_every_time().unwrap_or(true) {
            return self.delete_key();
        }
        let text = Secret::new(format!("{}:{}", key.account_id, key.key.to_text().expose()));
        if let Err(error) = self.secrets.set_secret(DATA_KEY, text.expose()) {
            log::warn!("Couldn't keep the Minecraft key: {error:#}");
        }
    }

    pub(super) fn forget_key(&self, sign_in: u64) {
        if let Ok(mut state) = self.state_of(sign_in) {
            state.changes += 1;
            self.delete_key();
        }
    }

    /// Whether the stored key is known to open the envelope at `revision`.
    pub(super) fn key_fits(&self, revision: i64) -> bool {
        self.state().key_fits == Some(revision)
    }

    /// Takes in whether the stored key opens the envelope at `revision`, and
    /// forgets one that doesn't. Nothing of that counts once something was kept
    /// since `changes`, which can have been another key.
    pub(super) fn tried_key(&self, changes: u64, revision: i64, fits: bool) {
        let mut state = self.state();
        if state.changes != changes {
            return;
        }
        state.key_fits = fits.then_some(revision);
        if !fits {
            self.delete_key();
        }
    }

    /// Deletes a key that is of no more use, so failing to does no harm.
    fn delete_key(&self) {
        if let Err(error) = self.secrets.delete_secret(DATA_KEY) {
            log::warn!("Couldn't delete the Minecraft key: {error:#}");
        }
    }

    pub(super) fn stored_key(&self) -> Result<Option<AccountKey>> {
        if self.asks_every_time()? {
            // The setting can have been changed without `ask_every_time`.
            self.delete_key();
            return Ok(None);
        }
        let Some(text) = self.secrets.get_secret(DATA_KEY)?.map(Secret::new) else {
            return Ok(None);
        };
        Ok(text.expose().rsplit_once(':').and_then(|(id, key)| {
            Some(AccountKey {
                account_id: id.to_string(),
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
            self.secrets.delete_secret(DATA_KEY)?;
        }
        Ok(())
    }

    fn state(&self) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Ok(login) = self.config.get(&LAST_LOGIN)
            && login != state.login
        {
            state.login = login;
            state.sign_in += 1;
            state.changes += 1;
            state.session = None;
            state.key_fits = None;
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
        let (_, key) = Envelope::seal(&token, &password, "user-1").unwrap();
        let key = AccountKey {
            account_id: "user-1".to_string(),
            key,
        };
        let session = MinecraftSession {
            access_token: token,
            profile: Profile {
                uuid: Uuid::nil(),
                name: "Notch".to_string(),
            },
            expires_at: Utc::now() + Duration::days(1),
        };
        let connection = Connection {
            protection: Protection::Password,
            revision: 1,
            needs_reconnect: false,
            uuid: None,
            name: None,
            connected_at: Utc::now(),
        };
        let keep = |sign_in| {
            kept.keep_key(sign_in, &key);
            kept.keep_session(sign_in, session.clone(), &connection)
                .is_ok()
        };

        let over = kept.sign_in();
        kept.forget_account().unwrap();
        assert!(!keep(over));
        assert!(kept.session().is_none() && kept.stored_key().unwrap().is_none());

        let over = kept.sign_in();
        assert!(keep(over));
        // As another process does when it signs in.
        folders.set(&LAST_LOGIN, Some("another".to_string()));
        assert!(kept.session().is_none());
        assert!(!keep(over));
        assert!(keep(kept.sign_in()));
    }
}
