//! How the app locks the saved Microsoft sign-in with the Minecraft password.
//! Only Quadrant's app and `quadrantmc` make and read this envelope. The API
//! stores it as text it can't read.
//!
//! Version 1 is this JSON, with standard padded base64 for bytes:
//!
//! ```json
//! {"v":1,"kdf":{"alg":"argon2id","m":65536,"t":3,"p":1,"salt":""},
//!  "key_nonce":"","wrapped_key":"","nonce":"","ciphertext":""}
//! ```
//!
//! - A random data key of 32 bytes encrypts the refresh token.
//! - Argon2id (version 0x13, 32 bytes out) of the password in NFC and the
//!   16 byte salt gives the key that encrypts the data key.
//! - Both use XChaCha20-Poly1305 with a random 24 byte nonce. Their associated
//!   data is `quadrant-minecraft/v1/wrapped-key/<account id>/<connection id>`
//!   and `quadrant-minecraft/v1/refresh-token/<account id>/<connection id>`, so
//!   no envelope opens as another account's or another connection's.
//!
//! Renewing the token needs only the data key. A new password makes a new data
//! key and salt.
//!
//! [`Envelope::seal`] and [`Envelope::unlock`] take a good part of a second and
//! 64 MiB, so an async caller runs them on the blocking pool.

use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chacha20poly1305::{
    KeyInit as _, XChaCha20Poly1305, XNonce,
    aead::{Aead as _, Payload},
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{
    ConnectionId,
    secret::{Password, Secret},
};

const VERSION: u32 = 1;
const ALGORITHM: &str = "argon2id";
const SALT_BYTES: usize = 16;
const NONCE_BYTES: usize = 24;
const KEY_BYTES: usize = 32;
/// What an envelope may ask of this computer. It comes from a server, which
/// could name a cost that never ends.
const MAX_MEMORY_KIB: u32 = 262_144;
const MAX_PASSES: u32 = 10;
const MAX_LANES: u32 = 4;

/// Why an envelope couldn't be made or read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvelopeError {
    /// It has a version, an algorithm or a cost this Quadrant doesn't take.
    Unsupported,
    /// It isn't an envelope, or something in it is broken.
    Damaged,
    /// The password or the data key doesn't fit it.
    WrongKey,
    /// This computer couldn't derive the key, for example for want of memory.
    Failed,
}

/// Whose sign-in an envelope holds: the Quadrant ID's and which of its
/// connections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner(String);

impl Owner {
    pub fn new(account_id: &str, connection: ConnectionId) -> Self {
        Self(format!("{account_id}/{connection}"))
    }

    /// As text for a keyring.
    pub fn as_text(&self) -> &str {
        &self.0
    }

    /// What [`Self::as_text`] gave.
    pub fn from_text(text: &str) -> Self {
        Self(text.to_string())
    }
}

/// Opens one envelope and the ones resealed from it, without the password.
#[derive(Clone)]
pub struct DataKey(Zeroizing<[u8; KEY_BYTES]>);

impl DataKey {
    fn generate() -> Result<Self, EnvelopeError> {
        let mut key = Zeroizing::new([0; KEY_BYTES]);
        getrandom::fill(key.as_mut_slice()).map_err(|_| EnvelopeError::Failed)?;
        Ok(Self(key))
    }

    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut key = Zeroizing::new([0; KEY_BYTES]);
        if bytes.len() != KEY_BYTES {
            return None;
        }
        key.copy_from_slice(bytes);
        Some(Self(key))
    }

    /// As text for a keyring.
    pub fn to_text(&self) -> Secret {
        Secret::new(STANDARD.encode(self.0.as_slice()))
    }

    pub fn from_text(text: &Secret) -> Option<Self> {
        let bytes = Zeroizing::new(STANDARD.decode(text.expose()).ok()?);
        Self::from_bytes(&bytes)
    }
}

impl std::fmt::Debug for DataKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DataKey(..)")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Kdf {
    alg: String,
    /// Memory in KiB.
    m: u32,
    /// Passes over it.
    t: u32,
    /// Lanes.
    p: u32,
    salt: String,
}

impl Kdf {
    fn new(m: u32, t: u32, p: u32) -> Result<Self, EnvelopeError> {
        Ok(Self {
            alg: ALGORITHM.to_string(),
            m,
            t,
            p,
            salt: STANDARD.encode(random::<SALT_BYTES>()?),
        })
    }

    fn derive(&self, password: &Password) -> Result<DataKey, EnvelopeError> {
        let salt = decode::<SALT_BYTES>(&self.salt)?;
        let params = Params::new(self.m, self.t, self.p, Some(KEY_BYTES))
            .map_err(|_| EnvelopeError::Damaged)?;
        let mut key = Zeroizing::new([0; KEY_BYTES]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(password.as_bytes(), &salt, key.as_mut_slice())
            .map_err(|_| EnvelopeError::Failed)?;
        Ok(DataKey(key))
    }
}

/// The saved sign-in, locked with a password.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    v: u32,
    kdf: Kdf,
    key_nonce: String,
    wrapped_key: String,
    nonce: String,
    ciphertext: String,
}

#[derive(Clone, Copy)]
enum Part {
    WrappedKey,
    RefreshToken,
}

impl Part {
    fn associated_data(self, owner: &Owner) -> String {
        let label = match self {
            Self::WrappedKey => "wrapped-key",
            Self::RefreshToken => "refresh-token",
        };
        format!("quadrant-minecraft/v{VERSION}/{label}/{}", owner.0)
    }
}

impl Envelope {
    /// Locks `refresh_token` with `password` and a new data key.
    pub fn seal(
        refresh_token: &Secret,
        password: &Password,
        owner: &Owner,
    ) -> Result<(Self, DataKey), EnvelopeError> {
        Self::seal_with(Kdf::new(65_536, 3, 1)?, refresh_token, password, owner)
    }

    fn seal_with(
        kdf: Kdf,
        refresh_token: &Secret,
        password: &Password,
        owner: &Owner,
    ) -> Result<(Self, DataKey), EnvelopeError> {
        let key = DataKey::generate()?;
        let (key_nonce, wrapped_key) = encrypt(
            &kdf.derive(password)?,
            key.0.as_slice(),
            Part::WrappedKey,
            owner,
        )?;
        let (nonce, ciphertext) = encrypt(
            &key,
            refresh_token.expose().as_bytes(),
            Part::RefreshToken,
            owner,
        )?;
        let envelope = Self {
            v: VERSION,
            kdf,
            key_nonce,
            wrapped_key,
            nonce,
            ciphertext,
        };
        Ok((envelope, key))
    }

    /// Reads an envelope, and refuses one this Quadrant must not work on
    /// before anything is derived for it.
    pub fn parse(json: &str) -> Result<Self, EnvelopeError> {
        // The rest may look different in another version.
        #[derive(Deserialize)]
        struct Versioned {
            v: u32,
        }
        let Versioned { v } = serde_json::from_str(json).map_err(|_| EnvelopeError::Damaged)?;
        if v != VERSION {
            return Err(EnvelopeError::Unsupported);
        }
        let envelope: Self = serde_json::from_str(json).map_err(|_| EnvelopeError::Damaged)?;
        let Kdf { alg, m, t, p, .. } = &envelope.kdf;
        if alg != ALGORITHM || *m > MAX_MEMORY_KIB || *t > MAX_PASSES || *p > MAX_LANES {
            return Err(EnvelopeError::Unsupported);
        }
        Ok(envelope)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("an envelope is plain text and numbers")
    }

    /// The data key, which [`EnvelopeError::WrongKey`] says `password` doesn't
    /// give.
    pub fn unlock(&self, password: &Password, owner: &Owner) -> Result<DataKey, EnvelopeError> {
        let key = decrypt(
            &self.kdf.derive(password)?,
            &self.key_nonce,
            &self.wrapped_key,
            Part::WrappedKey,
            owner,
        )?;
        DataKey::from_bytes(&key).ok_or(EnvelopeError::Damaged)
    }

    /// The refresh token inside.
    pub fn open(&self, key: &DataKey, owner: &Owner) -> Result<Secret, EnvelopeError> {
        let token = decrypt(
            key,
            &self.nonce,
            &self.ciphertext,
            Part::RefreshToken,
            owner,
        )?;
        let token = std::str::from_utf8(&token).map_err(|_| EnvelopeError::Damaged)?;
        Ok(Secret::new(token.to_string()))
    }

    /// The same envelope with another refresh token. `key` is the one that
    /// opened it.
    pub fn reseal(
        &self,
        key: &DataKey,
        refresh_token: &Secret,
        owner: &Owner,
    ) -> Result<Self, EnvelopeError> {
        let (nonce, ciphertext) = encrypt(
            key,
            refresh_token.expose().as_bytes(),
            Part::RefreshToken,
            owner,
        )?;
        Ok(Self {
            nonce,
            ciphertext,
            ..self.clone()
        })
    }
}

/// The nonce and the ciphertext, as they go into the envelope.
fn encrypt(
    key: &DataKey,
    plaintext: &[u8],
    part: Part,
    owner: &Owner,
) -> Result<(String, String), EnvelopeError> {
    let nonce = random::<NONCE_BYTES>()?;
    let ciphertext = cipher(key)
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext,
                aad: part.associated_data(owner).as_bytes(),
            },
        )
        .map_err(|_| EnvelopeError::Failed)?;
    Ok((STANDARD.encode(nonce), STANDARD.encode(ciphertext)))
}

fn decrypt(
    key: &DataKey,
    nonce: &str,
    ciphertext: &str,
    part: Part,
    owner: &Owner,
) -> Result<Zeroizing<Vec<u8>>, EnvelopeError> {
    let nonce = decode::<NONCE_BYTES>(nonce)?;
    let ciphertext = STANDARD
        .decode(ciphertext)
        .map_err(|_| EnvelopeError::Damaged)?;
    cipher(key)
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &ciphertext,
                aad: part.associated_data(owner).as_bytes(),
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| EnvelopeError::WrongKey)
}

fn cipher(key: &DataKey) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new_from_slice(key.0.as_slice()).expect("the key has the cipher's length")
}

fn random<const N: usize>() -> Result<[u8; N], EnvelopeError> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| EnvelopeError::Failed)?;
    Ok(bytes)
}

fn decode<const N: usize>(text: &str) -> Result<[u8; N], EnvelopeError> {
    STANDARD
        .decode(text)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(EnvelopeError::Damaged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn owner() -> Owner {
        of("user-1", "8b0f2c5e-6f0e-4a53-9d0a-0c5b9a1d7e42")
    }

    fn of(account: &str, connection: &str) -> Owner {
        Owner::new(account, ConnectionId(connection.parse().unwrap()))
    }

    fn token(text: &str) -> Secret {
        Secret::new(text.to_string())
    }

    fn password(text: &str) -> Password {
        Password::new(text.to_string()).unwrap()
    }

    /// Sealed with the least Argon2 takes.
    fn sealed(text: &str) -> (Envelope, DataKey) {
        let kdf = Kdf::new(8, 1, 1).unwrap();
        Envelope::seal_with(kdf, &token("refresh"), &password(text), &owner()).unwrap()
    }

    fn with(envelope: &Envelope, pointer: &str, value: Value) -> String {
        let mut json = serde_json::to_value(envelope).unwrap();
        *json.pointer_mut(pointer).unwrap() = value;
        json.to_string()
    }

    #[test]
    fn a_new_envelope_has_the_agreed_cost_and_opens_with_its_password() {
        let (envelope, _) =
            Envelope::seal(&token("refresh"), &password("password"), &owner()).unwrap();
        let json: Value = serde_json::from_str(&envelope.to_json()).unwrap();
        assert_eq!(json["v"], 1);
        assert_eq!(json["kdf"]["alg"], "argon2id");
        assert_eq!(json["kdf"]["m"], 65_536);
        assert_eq!(json["kdf"]["t"], 3);
        assert_eq!(json["kdf"]["p"], 1);
        assert!(!json.to_string().contains("refresh"));

        let read = Envelope::parse(&envelope.to_json()).unwrap();
        let key = read.unlock(&password("password"), &owner()).unwrap();
        assert_eq!(read.open(&key, &owner()).unwrap().expose(), "refresh");
    }

    /// Made without this module, by libsodium. If it stops
    /// opening, so do the envelopes of everyone who has a password.
    #[test]
    fn an_envelope_made_by_other_libraries_opens() {
        let envelope = r#"{"v":1,"kdf":{"alg":"argon2id","m":64,"t":2,"p":1,"salt":"AAECAwQFBgcICQoLDA0ODw=="},"key_nonce":"QEFCQ0RFRkdISUpLTE1OT1BRUlNUVVZX","wrapped_key":"hJwwnz2DlHNxue0FaWhfStpSecf6GDDy9fTLVHt6J3O5k0wTwtYqUrfnhMDLhp43","nonce":"WFlaW1xdXl9gYWJjZGVmZ2hpamtsbW5v","ciphertext":"23m+8D6kthTgajow8Y4eLRq1gAVldsAO/pCTHYI="}"#;
        let envelope = Envelope::parse(envelope).unwrap();
        let key = envelope.unlock(&password("cafe\u{301} ключ"), &owner());
        let token = envelope.open(&key.unwrap(), &owner()).unwrap();
        assert_eq!(token.expose(), "refresh-token");
    }

    #[test]
    fn only_the_password_and_the_connection_it_was_sealed_with_open_it() {
        let (envelope, key) = sealed("password");
        let unlocked = |text, owner: &Owner| envelope.unlock(&password(text), owner).map(drop);
        assert_eq!(unlocked("password", &owner()), Ok(()));
        assert_eq!(unlocked("Password", &owner()), Err(EnvelopeError::WrongKey));
        for other in [
            of("user-2", "8b0f2c5e-6f0e-4a53-9d0a-0c5b9a1d7e42"),
            of("user-1", "8b0f2c5e-6f0e-4a53-9d0a-0c5b9a1d7e43"),
        ] {
            assert_eq!(unlocked("password", &other), Err(EnvelopeError::WrongKey));
            assert_eq!(envelope.open(&key, &other), Err(EnvelopeError::WrongKey));
        }
        let (_, other) = sealed("password");
        assert_eq!(
            envelope.open(&other, &owner()),
            Err(EnvelopeError::WrongKey)
        );
    }

    #[test]
    fn a_password_opens_it_however_its_letters_are_composed() {
        let (envelope, _) = sealed("caf\u{e9}");
        assert!(envelope.unlock(&password("cafe\u{301}"), &owner()).is_ok());
    }

    #[test]
    fn a_resealed_envelope_holds_the_new_token_under_the_same_password() {
        let (envelope, key) = sealed("password");
        let kept = DataKey::from_text(&key.to_text()).unwrap();
        let resealed = envelope.reseal(&kept, &token("renewed"), &owner()).unwrap();

        let read = Envelope::parse(&resealed.to_json()).unwrap();
        let key = read.unlock(&password("password"), &owner()).unwrap();
        assert_eq!(read.open(&key, &owner()).unwrap().expose(), "renewed");
        assert_ne!(read.nonce, envelope.nonce);
    }

    #[test]
    fn the_token_and_the_wrapped_key_cant_take_each_others_place() {
        let (envelope, key) = sealed("password");
        let swapped = Envelope {
            nonce: envelope.key_nonce.clone(),
            ciphertext: envelope.wrapped_key.clone(),
            ..envelope.clone()
        };
        let wrapping_key = envelope.kdf.derive(&password("password")).unwrap();
        assert_eq!(
            swapped.open(&wrapping_key, &owner()),
            Err(EnvelopeError::WrongKey)
        );
        assert!(envelope.open(&key, &owner()).is_ok());
    }

    #[test]
    fn an_envelope_of_another_kind_or_cost_is_refused_when_read() {
        let (envelope, _) = sealed("password");
        for (pointer, value) in [
            ("/v", json!(2)),
            ("/kdf/alg", json!("argon2i")),
            ("/kdf/m", json!(262_145)),
            ("/kdf/t", json!(11)),
            ("/kdf/p", json!(5)),
        ] {
            let read = Envelope::parse(&with(&envelope, pointer, value));
            assert_eq!(read.unwrap_err(), EnvelopeError::Unsupported, "{pointer}");
        }
        let another_shape = Envelope::parse(r#"{"v":2,"box":"x"}"#);
        assert_eq!(another_shape.unwrap_err(), EnvelopeError::Unsupported);
        for limit in [("/kdf/m", 262_144), ("/kdf/t", 10), ("/kdf/p", 4)] {
            assert!(Envelope::parse(&with(&envelope, limit.0, json!(limit.1))).is_ok());
        }
    }

    #[test]
    fn a_broken_envelope_is_damaged_and_never_a_panic() {
        let (envelope, _) = sealed("password");
        for json in ["", "[]", "{}", r#"{"v":1}"#] {
            assert_eq!(Envelope::parse(json).unwrap_err(), EnvelopeError::Damaged);
        }
        for (pointer, value) in [
            ("/kdf/salt", json!("AAAA")),
            ("/kdf/m", json!(0)),
            ("/kdf/t", json!(0)),
            ("/kdf/p", json!(0)),
            ("/key_nonce", json!("AAAA")),
            ("/wrapped_key", json!("not base64")),
        ] {
            let read = Envelope::parse(&with(&envelope, pointer, value)).unwrap();
            let unlocked = read.unlock(&password("password"), &owner());
            assert_eq!(unlocked.unwrap_err(), EnvelopeError::Damaged, "{pointer}");
        }
    }
}
