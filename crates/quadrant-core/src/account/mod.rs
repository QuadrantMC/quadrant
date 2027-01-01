//! Quadrant ID and everything the Quadrant API does for an account.

mod answers;
pub mod client;
pub mod id;
pub mod library;
#[cfg(feature = "launcher")]
pub mod minecraft;
pub mod mod_uploads;
pub mod notice;
pub mod pkce;
#[cfg(feature = "launcher")]
pub mod play;
pub mod quadrant_settings_sync;
pub mod quadrant_share;
pub mod quadrant_sync;
pub mod social;

/// Stable keyring service name used by the current app.
pub const KEYRING_SERVICE: &str = "dev.mrquantumoff.mcmodpackmanager";
