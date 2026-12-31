//! What was decided about single packs of a folder on this computer. It is kept
//! beside them, in a file with the form and the name that a modpack has for its
//! mods.

use std::{io::ErrorKind, path::Path};

use serde::{Deserialize, Serialize};

use crate::{
    Result,
    fs::{lock_file, write_file_atomically},
    models::ModSource,
};

const RULES: &str = ".quadrantPack.json";
const LOCK: &str = ".quadrantPack.json.lock";

/// Whether prereleases of something are offered, where that isn't as the setting
/// says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrereleaseChoice {
    #[default]
    AsInSettings,
    Always,
    Never,
}

impl PrereleaseChoice {
    /// Whether they are offered while the setting is `setting`.
    pub fn allows(self, setting: bool) -> bool {
        match self {
            Self::AsInSettings => setting,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LooseRules {
    /// Whether no update is offered.
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub prereleases: PrereleaseChoice,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct RulesFile {
    #[serde(default)]
    mods: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    source: ModSource,
    id: String,
    #[serde(flatten)]
    rules: LooseRules,
}

impl RulesFile {
    /// The rules of the project with this id.
    pub fn of(&self, source: &ModSource, id: &str) -> LooseRules {
        let mut entries = self.mods.iter();
        let found = entries.find(|entry| entry.id == id && entry.source == *source);
        found.map(|entry| entry.rules).unwrap_or_default()
    }
}

/// The rules of everything in `folder`. A damaged file has none, as only
/// convenience depends on it.
pub(crate) fn rules_in(folder: &Path) -> RulesFile {
    let raw = match std::fs::read(folder.join(RULES)) {
        Ok(raw) => raw,
        Err(error) if error.kind() == ErrorKind::NotFound => return RulesFile::default(),
        Err(error) => {
            log::warn!("Can't read the rules of {}: {error}", folder.display());
            return RulesFile::default();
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

/// Decides about the project with this id, whichever of its files `folder` has.
pub(crate) fn set_rules(
    folder: &Path,
    source: &ModSource,
    id: &str,
    rules: LooseRules,
) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    let _lock = lock_file(&folder.join(LOCK))?;
    let mut file = rules_in(folder);
    file.mods
        .retain(|entry| entry.id != id || entry.source != *source);
    if rules != LooseRules::default() {
        file.mods.push(Entry {
            source: source.clone(),
            id: id.to_string(),
            rules,
        });
    }
    let path = folder.join(RULES);
    if !file.mods.is_empty() {
        write_file_atomically(path, serde_json::to_string_pretty(&file)?)?;
    } else if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_is_kept_until_it_says_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let rules = |id| rules_in(folder).of(&ModSource::Modrinth, id);
        let set = |id, rules| set_rules(folder, &ModSource::Modrinth, id, rules).unwrap();
        let locked = LooseRules {
            locked: true,
            ..Default::default()
        };
        set("a", locked);
        set("b", locked);
        assert_eq!((rules("a"), rules("c")), (locked, LooseRules::default()));
        assert!(!rules_in(folder).of(&ModSource::CurseForge, "a").locked);
        let raw = std::fs::read_to_string(folder.join(RULES)).unwrap();
        let raw: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let expected = serde_json::json!({
            "source": "ModSource.modRinth", "id": "a", "locked": true, "prereleases": "asInSettings"
        });
        assert_eq!(raw["mods"][0], expected);

        set("a", LooseRules::default());
        set("b", LooseRules::default());
        assert!(!folder.join(RULES).exists());
        std::fs::write(folder.join(RULES), "{").unwrap();
        assert_eq!(rules("a"), LooseRules::default());
        set("a", locked);
        assert_eq!(rules("a"), locked);
    }
}
