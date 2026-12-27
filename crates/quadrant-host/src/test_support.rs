//! For the tests of a program that embeds the host: a keyring in memory, and
//! someone signed in there.

use quadrant_core::{Result, ports::SecretStore as _};

use crate::{
    QuadrantHost,
    keyring::{self, KeyringSecretStore},
};

/// Keeps every host's secrets in memory from here on, so that no test reads
/// or changes the user's keyring.
pub fn use_memory_keyring() {
    keyring::use_memory();
}

/// Signs `access_token` in without asking the API. Needs
/// [`use_memory_keyring`] first.
pub fn sign_in(host: &QuadrantHost, access_token: &str) -> Result<()> {
    let secrets = KeyringSecretStore::new(host.options().keyring_service_name.clone());
    secrets.set_secret("accountToken", access_token)?;
    secrets.set_secret("refreshToken", "refresh")?;
    // Not due for a refresh.
    secrets.set_secret("accountTokenRefreshAt", &i64::MAX.to_string())
}
