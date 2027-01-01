//! What the account had after the last sync of this computer. It tells what was
//! deleted from what is new elsewhere, and a change from its original.
//!
//! What is remembered is only good for what it was remembered of. So its
//! [`digest`] is also kept with the favorites and in every
//! modpack's notes. Without the right one there, such as after a modpack was
//! deleted and installed again or a backup was brought back, nothing counts as
//! remembered, and what isn't there isn't taken for deleted.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    path::Path,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    cloud::CloudLibrary,
    item::{Item, Key},
};
use crate::{
    Result,
    fs::{sha512_hex, write_file_atomically},
};

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Memory {
    /// Whose it is.
    pub account: String,
    /// That of the account's library.
    pub revision: i64,
    /// Another one after the server was brought back from a backup.
    epoch: Option<String>,
    items: Vec<Remembered>,
    /// The modpacks here that are linked to one that isn't the account's.
    pub not_ours: BTreeSet<String>,
    /// What the account didn't take, by its digest. It isn't sent again until it
    /// is another.
    pub invalid: Vec<(Key, String)>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Remembered {
    #[serde(flatten)]
    key: Key,
    revision: i64,
    value: Value,
}

/// What an item was, and the revision it had.
#[derive(Clone)]
pub struct Known {
    pub item: Item,
    pub revision: i64,
}

impl Memory {
    /// What the account had once `there` was its library, without an item yet.
    pub fn of(there: &CloudLibrary, not_ours: BTreeSet<String>) -> Self {
        Self {
            account: there.account_id.clone(),
            revision: there.revision,
            epoch: there.epoch.clone(),
            not_ours,
            ..Self::default()
        }
    }

    /// Whether it can be compared with `there`. What a backup of the server
    /// lacks wasn't deleted by anybody. After one the epoch is another, or the
    /// revision earlier, which otherwise only grows.
    pub fn is_of(&self, there: &CloudLibrary) -> bool {
        let epochs = self.epoch.as_ref().zip(there.epoch.as_ref());
        self.account == there.account_id
            && self.revision <= there.revision
            && epochs.is_none_or(|(ours, theirs)| ours == theirs)
    }

    /// Whether any of it is from before the revision `at`.
    pub fn is_older_than(&self, at: i64) -> bool {
        self.revision < at || self.items.iter().any(|it| it.revision < at)
    }

    /// Nothing of a damaged file, after which a sync brings both sides together.
    pub fn read(path: &Path) -> Result<Self> {
        let raw = match std::fs::read(path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error.into()),
        };
        Ok(serde_json::from_slice(&raw).unwrap_or_else(|error| {
            let place = format!("{}:{}", error.line(), error.column());
            log::warn!("{} is damaged at {place}", path.display());
            Self::default()
        }))
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        Ok(write_file_atomically(path, serde_json::to_vec(self)?)?)
    }

    pub fn items(&self) -> BTreeMap<Key, Known> {
        let known = self.items.iter().filter_map(|it| {
            let item = Item::read(&it.key, &it.value)?;
            let revision = it.revision;
            Some((it.key.clone(), Known { item, revision }))
        });
        known.collect()
    }

    pub fn remember(&mut self, items: &BTreeMap<Key, Known>) {
        let items = items.iter().map(|(key, known)| Remembered {
            key: key.clone(),
            revision: known.revision,
            value: known.item.value(),
        });
        self.items = items.collect();
    }
}

/// Stands for a value that was sent.
pub fn digest_of(value: &Value) -> String {
    sha512_hex(value.to_string().as_bytes())[..32].to_string()
}

/// Stands for what is known of one modpack, or of the favorites for `None`.
/// There is none of nothing.
pub fn digest(items: &BTreeMap<Key, Known>, modpack: Option<&str>) -> Option<String> {
    let of_it = items.iter().filter(|(key, _)| key.modpack_id() == modpack);
    let of_it: Vec<_> = of_it.map(|(key, it)| (key, it.item.value())).collect();
    if of_it.is_empty() {
        return None;
    }
    let text = serde_json::to_vec(&of_it).unwrap_or_default();
    Some(sha512_hex(&text)[..32].to_string())
}
