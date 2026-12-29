//! The system's keyring, where the account's tokens are.

use std::sync::{Mutex, PoisonError};

use anyhow::anyhow;
use keyring_core::{Entry, Error as KeyringError, set_default_store};
use quadrant_core::{
    Result, account::client::AccountClient, ports::SecretStore, settings::Setting,
};

/// Core's client for whoever is signed in on this computer.
pub(crate) type Account = AccountClient<KeyringSecretStore>;

/// A new value for each sign-in, for the other Quadrant processes that share
/// this folder. The tokens can't tell them, since a refresh replaces those too.
pub(crate) const LAST_LOGIN: Setting<Option<String>> = Setting::new("lastLogin", || None);

/// Only success is remembered: the Secret Service can come up after an app
/// that starts with the session, and a later call should find it.
static STORE_READY: Mutex<bool> = Mutex::new(false);

/// Keeps an account's tokens in the system's keyring.
pub struct KeyringSecretStore {
    service_name: String,
}

impl KeyringSecretStore {
    pub(crate) fn new(service_name: String) -> Self {
        Self { service_name }
    }
}

impl SecretStore for KeyringSecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<String>> {
        ensure_store()?;
        let entry = Entry::new(&self.service_name, key)?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn set_secret(&self, key: &str, value: &str) -> Result<()> {
        ensure_store()?;
        let entry = Entry::new(&self.service_name, key)?;
        entry.set_password(value)?;
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<()> {
        ensure_store()?;
        let entry = Entry::new(&self.service_name, key)?;
        match entry.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

fn ensure_store() -> Result<()> {
    ensure_initialized(&STORE_READY, init_store)
}

fn ensure_initialized<E: std::fmt::Display>(
    ready: &Mutex<bool>,
    init: impl FnOnce() -> std::result::Result<(), E>,
) -> Result<()> {
    let mut ready = ready.lock().unwrap_or_else(PoisonError::into_inner);
    if !*ready {
        init().map_err(|error| anyhow!("failed to initialize keyring store: {error}"))?;
        *ready = true;
    }
    Ok(())
}

fn init_store() -> std::result::Result<(), KeyringError> {
    #[cfg(target_os = "windows")]
    {
        set_default_store(windows_native_keyring_store::Store::new()?);
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        set_default_store(apple_native_keyring_store::keychain::Store::new()?);
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        set_default_store(dbus_secret_service_keyring_store::Store::new()?);
        return Ok(());
    }

    #[allow(unreachable_code)]
    Err(KeyringError::NotSupportedByStore(
        "no production keyring store is configured for this platform".to_string(),
    ))
}

/// Keeps every entry in memory from here on, so no test reaches a real keyring.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn use_memory() {
    static MEMORY: std::sync::Once = std::sync::Once::new();
    MEMORY.call_once(|| {
        set_default_store(keyring_core::mock::Store::new().unwrap());
        *STORE_READY.lock().unwrap() = true;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyring_initialization_is_retried_until_it_succeeds() {
        let ready = Mutex::new(false);
        let mut calls = 0;
        let mut init = |succeed: bool| {
            calls += 1;
            if succeed {
                Ok(())
            } else {
                Err("no secret service")
            }
        };

        assert!(ensure_initialized(&ready, || init(false)).is_err());
        assert!(ensure_initialized(&ready, || init(true)).is_ok());
        assert!(ensure_initialized(&ready, || init(false)).is_ok());
        assert_eq!(calls, 2);
    }
}
