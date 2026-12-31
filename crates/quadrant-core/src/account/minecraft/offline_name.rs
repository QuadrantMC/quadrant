//! A name to play offline with that isn't the one of a Minecraft account.

use md5::{Digest as _, Md5};
use serde::{Deserialize, Serialize};
use uuid::{Builder, Uuid};

use super::xbox::Profile;

/// A name that the game and its servers take, by Mojang's rules for new ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct OfflineName(String);

impl OfflineName {
    /// `None` unless it is 3 to 16 letters without accents, digits and
    /// underscores.
    pub fn new(name: &str) -> Option<Self> {
        let is_name = (3..=16).contains(&name.len())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        is_name.then(|| Self(name.to_string()))
    }

    /// The id that every server without account checks gives this name, so that
    /// the player is the same one in the user's own worlds. No account has it.
    pub fn uuid(&self) -> Uuid {
        let hash = Md5::digest(format!("OfflinePlayer:{}", self.0));
        Builder::from_md5_bytes(hash.into()).into_uuid()
    }

    pub fn profile(&self) -> Profile {
        Profile {
            uuid: self.uuid(),
            name: self.0.clone(),
        }
    }

    /// Whether it differs from `name` in upper and lower case at most.
    pub fn is_like(&self, name: &str) -> bool {
        self.0.eq_ignore_ascii_case(name)
    }
}

/// Whether `player` is the id of some offline name, not of an account.
pub fn is_of_name(player: Uuid) -> bool {
    player.get_version_num() == 3
}

impl TryFrom<String> for OfflineName {
    type Error = &'static str;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        Self::new(&name).ok_or("not a Minecraft name")
    }
}

impl From<OfflineName> for String {
    fn from(OfflineName(name): OfflineName) -> Self {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_game_takes_is_a_name() {
        for name in ["abc", "Steve_2", "ABCDEFGHIJKLMNOP"] {
            assert!(OfflineName::new(name).is_some(), "{name}");
        }
        for name in [
            "",
            "ab",
            "ABCDEFGHIJKLMNOPQ",
            "a b c",
            "Стів",
            "--demo",
            "abc\n",
        ] {
            assert!(OfflineName::new(name).is_none(), "{name:?}");
        }
        assert!(serde_json::from_str::<OfflineName>("\"a b c\"").is_err());
    }

    #[test]
    fn the_id_is_the_one_that_servers_give() {
        // What Java's UUID.nameUUIDFromBytes makes of "OfflinePlayer:Notch".
        let name = OfflineName::new("Notch").unwrap();
        let expected = "b50ad385-829d-3141-a216-7e7d7539ba7f";
        assert_eq!(name.uuid().to_string(), expected);
        assert!(is_of_name(name.uuid()));
        let account = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
        assert!(!is_of_name(account.parse().unwrap()));
    }
}
