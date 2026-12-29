//! Text that must not outlive its use or end up in a log.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use unicode_normalization::UnicodeNormalization as _;
use zeroize::Zeroizing;

/// A token. It is wiped when dropped, and `Debug` doesn't show it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
    }
}

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.expose())
    }
}

/// The optional Minecraft password. It never leaves this computer and is never
/// stored. It is kept in Unicode's NFC form, so the same password typed on
/// another system's keyboard gives the same key.
#[derive(Clone)]
pub struct Password(Zeroizing<String>);

/// Why a text can't be a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordRefusal {
    Empty,
    /// It has more than [`Password::MAX_CHARS`] characters.
    TooLong,
}

impl Password {
    pub const MAX_CHARS: usize = 1024;
    /// A shorter one deserves a note that it is easier to guess, nothing more.
    pub const SHORT_CHARS: usize = 8;

    pub fn new(text: String) -> Result<Self, PasswordRefusal> {
        let text = Zeroizing::new(text);
        if text.is_empty() {
            return Err(PasswordRefusal::Empty);
        }
        if text.chars().count() > Self::MAX_CHARS {
            return Err(PasswordRefusal::TooLong);
        }
        // NFC takes at most three times the bytes. A buffer that had to grow
        // would leave copies behind that nothing wipes.
        let mut normalized = Zeroizing::new(String::with_capacity(text.len() * 3));
        normalized.extend(text.nfc());
        Ok(Self(normalized))
    }

    pub fn is_short(&self) -> bool {
        self.0.chars().count() < Self::SHORT_CHARS
    }

    pub(super) fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_shows_neither_tokens_nor_passwords() {
        let secret = Secret::new("hunter2".into());
        let password = Password::new("hunter2".into()).unwrap();
        assert!(!format!("{secret:?} {password:?}").contains("hunter2"));
    }

    #[test]
    fn a_password_has_1_to_1024_characters() {
        let password = |text: &str| Password::new(text.to_string());
        assert_eq!(password("").unwrap_err(), PasswordRefusal::Empty);
        assert!(password(" ").unwrap().is_short());
        assert!(password("ї".repeat(7).as_str()).unwrap().is_short());
        assert!(!password("ї".repeat(8).as_str()).unwrap().is_short());
        assert!(password("ї".repeat(1024).as_str()).is_ok());
        assert_eq!(
            password("a".repeat(1025).as_str()).unwrap_err(),
            PasswordRefusal::TooLong
        );
    }
}
