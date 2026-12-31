//! The user's proxy: the choice is in the settings, its password in the keyring.

use quadrant_core::{
    Result,
    error::ErrorCode,
    ports::{SecretStore as _, SettingsStore as _},
    proxy::{self, OwnProxy, ProxyChoice},
    settings::PROXY,
};
use serde::{Deserialize, Serialize};

use crate::{config_store::ConfigStore, keyring::KeyringSecretStore};

const PASSWORD: &str = "proxyPassword";

/// A password with whose it is, so that no other proxy ever gets to see it.
#[derive(Serialize, Deserialize)]
struct Kept {
    proxy: String,
    password: String,
}

/// Has every connection of this process take the proxy that is set.
pub(crate) fn apply(config: &ConfigStore, keyring_service: &str) {
    let choice = config.get(&PROXY).unwrap_or_default();
    let password = kept_password(
        &choice,
        &KeyringSecretStore::new(keyring_service.to_string()),
    );
    // It is what a process starts with.
    if choice != ProxyChoice::System
        && let Err(error) = proxy::set(&choice, password.as_deref())
    {
        log::warn!("Couldn't use the proxy: {error:#}");
    }
}

pub(crate) fn set_proxy(
    config: &ConfigStore,
    keyring_service: &str,
    choice: ProxyChoice,
    password: Option<&str>,
) -> Result<()> {
    let secrets = KeyringSecretStore::new(keyring_service.to_string());
    let password = match &choice {
        ProxyChoice::Own(own) if !own.is_usable() => return Err(ErrorCode::InvalidProxy.into()),
        ProxyChoice::Own(own @ OwnProxy { user: Some(_), .. }) => match password {
            Some(password) => {
                let kept = Kept {
                    proxy: own.to_string(),
                    password: password.to_string(),
                };
                secrets.set_secret(PASSWORD, &serde_json::to_string(&kept)?)?;
                Some(kept.password)
            }
            None => kept_password(&choice, &secrets),
        },
        _ => None,
    };
    if password.is_none() {
        // Without a keyring there is none to delete either.
        let _ = secrets.delete_secret(PASSWORD);
    }
    config.set(&PROXY, choice.clone())?;
    proxy::set(&choice, password.as_deref())
}

/// The password for `choice`, for which the keyring is only opened if there can
/// be one.
fn kept_password(choice: &ProxyChoice, secrets: &KeyringSecretStore) -> Option<String> {
    let ProxyChoice::Own(own @ OwnProxy { user: Some(_), .. }) = choice else {
        return None;
    };
    let secret = secrets.get_secret(PASSWORD).unwrap_or_else(|error| {
        log::warn!("Couldn't read the proxy's password: {error:#}");
        None
    });
    let kept: Kept = serde_json::from_str(&secret?).ok()?;
    (kept.proxy == own.to_string()).then_some(kept.password)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, Folders};

    #[test]
    fn the_password_stays_in_the_keyring_and_with_its_proxy() {
        let _proxy = testing::PROXY.blocking_lock();
        let folders = Folders::new();
        let host = folders.host();
        let own = |address: &str| ProxyChoice::Own(OwnProxy::parse(address).unwrap());
        let kept = || {
            let choice = host.setting(&PROXY).unwrap();
            kept_password(&choice, &folders.secrets())
        };
        let first = own("socks5://alex@127.0.0.1:1");

        host.set_proxy(first.clone(), Some("secret")).unwrap();
        assert_eq!(kept().as_deref(), Some("secret"));
        assert_eq!(host.setting(&PROXY).unwrap(), first);
        let config = std::fs::read_to_string(folders.path().join("data/config.json")).unwrap();
        assert!(config.contains("alex") && !config.contains("secret"));

        host.set_proxy(first, None).unwrap();
        assert_eq!(kept().as_deref(), Some("secret"));
        // As with `quadrantmc settings set`, which knows of no password.
        folders.set(&PROXY, own("socks5://alex@127.0.0.3:1"));
        assert_eq!(kept(), None);
        for other in ["socks5://alex@127.0.0.2:1", "socks5://127.0.0.1:1"] {
            host.set_proxy(own("socks5://alex@127.0.0.1:1"), Some("secret"))
                .unwrap();
            host.set_proxy(own(other), None).unwrap();
            let secret = folders.secrets().get_secret(PASSWORD).unwrap();
            assert_eq!(secret, None, "{other}");
        }
        host.set_proxy(ProxyChoice::System, None).unwrap();
    }
}
