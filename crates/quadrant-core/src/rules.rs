//! What was decided about the updates of single mods or packs, on this computer.
//! It is in a hidden file beside them, not in a modpack's manifest: a released
//! Quadrant drops what it doesn't know from that, and an export would have it.

use std::{io::ErrorKind, path::Path};

use serde::{Deserialize, Serialize};

use crate::{
    Result,
    fs::write_file_atomically,
    models::{ModSource, PrereleaseChoice},
};

pub(crate) const FILE: &str = ".quadrantPack.json";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rules {
    /// Whether no update is offered. Another version can still be installed by
    /// hand.
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub prereleases: PrereleaseChoice,
}

/// The rules of everything in one folder, by its provider and its id there.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct RulesFile {
    #[serde(default)]
    mods: Vec<Entry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    source: ModSource,
    id: String,
    #[serde(flatten)]
    rules: Rules,
}

impl RulesFile {
    /// A damaged file has no rules, as only convenience depends on them.
    pub fn read(folder: &Path) -> Self {
        let raw = match std::fs::read(folder.join(FILE)) {
            Ok(raw) => raw,
            Err(error) if error.kind() == ErrorKind::NotFound => return Self::default(),
            Err(error) => {
                log::warn!("Can't read the rules of {}: {error}", folder.display());
                return Self::default();
            }
        };
        serde_json::from_slice(&raw)
            .inspect_err(|error| {
                log::warn!(
                    "Ignoring the damaged rules of {}: {error}",
                    folder.display()
                );
            })
            .unwrap_or_default()
    }

    pub fn of(&self, source: &ModSource, id: &str) -> Rules {
        let mut entries = self.mods.iter();
        let found = entries.find(|entry| entry.id == id && entry.source == *source);
        found.map(|entry| entry.rules).unwrap_or_default()
    }

    pub fn set(&mut self, source: &ModSource, id: &str, rules: Rules) {
        self.mods
            .retain(|entry| entry.id != id || entry.source != *source);
        self.mods.push(Entry {
            source: source.clone(),
            id: id.to_string(),
            rules,
        });
    }

    pub fn retain(&mut self, keep: impl Fn(&ModSource, &str) -> bool) {
        self.mods.retain(|entry| keep(&entry.source, &entry.id));
    }

    #[cfg(test)]
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.mods.iter().map(|entry| entry.id.as_str())
    }

    /// Leaves out what says nothing, and leaves no file that has nothing to say.
    pub fn write(mut self, folder: &Path) -> Result<()> {
        self.mods.retain(|entry| entry.rules != Rules::default());
        let path = folder.join(FILE);
        if !self.mods.is_empty() {
            write_file_atomically(path, serde_json::to_string_pretty(&self)?)?;
            return Ok(());
        }
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_is_kept_until_it_says_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let rules = |id| RulesFile::read(folder).of(&ModSource::Modrinth, id);
        let set = |id, rules| {
            let mut file = RulesFile::read(folder);
            file.set(&ModSource::Modrinth, id, rules);
            file.write(folder).unwrap();
        };
        let locked = Rules {
            locked: true,
            ..Default::default()
        };
        set("a", locked);
        set("b", locked);
        assert_eq!((rules("a"), rules("c")), (locked, Rules::default()));
        let elsewhere = RulesFile::read(folder).of(&ModSource::CurseForge, "a");
        assert!(!elsewhere.locked, "another project's id");
        let raw = std::fs::read_to_string(folder.join(FILE)).unwrap();
        let raw: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let expected = serde_json::json!({
            "source": "ModSource.modRinth", "id": "a", "locked": true, "prereleases": "asInSettings"
        });
        assert_eq!(raw["mods"][0], expected);

        set("a", Rules::default());
        set("b", Rules::default());
        assert!(!folder.join(FILE).exists());
        std::fs::write(folder.join(FILE), "{").unwrap();
        assert_eq!(rules("a"), Rules::default());
        set("a", locked);
        assert_eq!(rules("a"), locked);
    }
}
