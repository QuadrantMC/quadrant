//! What was decided about single mods of a pack on this computer. It is in a
//! file of its own, because a released Quadrant drops what it doesn't know
//! from the manifest, and hidden, so that no export has it.

use std::io::ErrorKind;

use serde::{Deserialize, Serialize};

use super::{PackDir, PacksLock};
use crate::{
    Result,
    fs::write_file_atomically,
    models::{InstalledMod, ModSource, PrereleaseChoice},
};

const RULES: &str = ".quadrantPack.json";

#[derive(Default, Serialize, Deserialize)]
struct RulesFile {
    #[serde(default)]
    mods: Vec<ModRules>,
}

/// What was decided about the mod with this id at this provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModRules {
    pub source: ModSource,
    pub id: String,
    /// Whether no update of it is offered. Another version can still be
    /// installed by hand.
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub prereleases: PrereleaseChoice,
}

impl ModRules {
    /// Those of a mod nothing was decided about.
    pub fn none(entry: &InstalledMod) -> Self {
        Self {
            source: entry.source.clone(),
            id: entry.id.clone(),
            locked: false,
            prereleases: PrereleaseChoice::default(),
        }
    }

    fn are_of(&self, entry: &InstalledMod) -> bool {
        self.id == entry.id && self.source == entry.source
    }

    fn say_something(&self) -> bool {
        self.locked || self.prereleases != PrereleaseChoice::default()
    }
}

/// The rules of `entry` among all of its pack's.
pub(crate) fn rules_for(rules: &[ModRules], entry: &InstalledMod) -> ModRules {
    let found = rules.iter().find(|rules| rules.are_of(entry));
    found.cloned().unwrap_or_else(|| ModRules::none(entry))
}

impl PackDir {
    /// The rules of the pack's mods, and maybe of some it no longer has. A
    /// damaged file has none, as only convenience depends on it.
    pub(crate) fn rules(&self) -> Vec<ModRules> {
        let raw = match std::fs::read(self.path().join(RULES)) {
            Ok(raw) => raw,
            Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
            Err(error) => {
                log::warn!("Can't read the rules of \"{}\": {error}", self.name());
                return Vec::new();
            }
        };
        serde_json::from_slice(&raw)
            .inspect_err(|error| {
                log::warn!("Ignoring the damaged rules of \"{}\": {error}", self.name());
            })
            .unwrap_or_else(|_| RulesFile::default())
            .mods
    }

    /// The rules of one of the pack's mods.
    pub fn rules_of(&self, entry: &InstalledMod) -> ModRules {
        rules_for(&self.rules(), entry)
    }

    /// Writes the rules of `mods`, which are all the pack has, and drops those
    /// of others.
    pub(crate) fn write_rules(
        &self,
        lock: &PacksLock,
        mut rules: Vec<ModRules>,
        mods: &[InstalledMod],
    ) -> Result<()> {
        rules.retain(|rules| rules.say_something() && mods.iter().any(|it| rules.are_of(it)));
        if rules.is_empty() {
            return self.forget_rules(lock);
        }
        let file = serde_json::to_string_pretty(&RulesFile { mods: rules })?;
        write_file_atomically(self.path().join(RULES), file)?;
        Ok(())
    }

    /// Gives the pack's mods, which are about to become `new` instead of
    /// `old`, the rules they have now, also when one comes from the other
    /// provider from now on. Those of `old` stay in case that fails.
    pub(crate) fn carry_rules(
        &self,
        lock: &PacksLock,
        old: &[InstalledMod],
        new: &[InstalledMod],
    ) -> Result<()> {
        let mut rules = self.rules();
        if rules.is_empty() {
            return Ok(());
        }
        for entry in new {
            if rules.iter().any(|rules| rules.are_of(entry)) {
                continue;
            }
            let before = old.iter().filter(|old| old.is_same_mod(entry));
            let known = before
                .filter_map(|old| rules.iter().find(|rules| rules.are_of(old)))
                .next();
            if let Some(known) = known.cloned() {
                rules.push(ModRules {
                    source: entry.source.clone(),
                    id: entry.id.clone(),
                    ..known
                });
            }
        }
        self.write_rules(lock, rules, &[old, new].concat())
    }

    pub(crate) fn forget_rules(&self, _lock: &PacksLock) -> Result<()> {
        match std::fs::remove_file(self.path().join(RULES)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::modpack_path;

    #[test]
    fn only_rules_that_say_something_about_a_mod_of_the_pack_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let folder = modpack_path(dir.path(), "alpha");
        std::fs::create_dir_all(&folder).unwrap();
        let pack = PackDir::open(dir.path(), "alpha").unwrap();
        let entry = |id: &str| InstalledMod::minimal(id.into(), ModSource::Modrinth, String::new());
        let (sodium, iris) = (entry("sodium"), entry("iris"));
        let locked = |entry: &InstalledMod| ModRules {
            locked: true,
            ..ModRules::none(entry)
        };
        let lock = pack.lock().unwrap();

        let rules = vec![
            locked(&sodium),
            locked(&entry("gone")),
            ModRules::none(&iris),
        ];
        pack.write_rules(&lock, rules, &[sodium.clone(), iris.clone()])
            .unwrap();
        assert_eq!(pack.rules(), [locked(&sodium)]);
        assert_eq!(pack.rules_of(&iris), ModRules::none(&iris));
        let elsewhere = InstalledMod {
            source: ModSource::CurseForge,
            ..sodium.clone()
        };
        assert!(!pack.rules_of(&elsewhere).locked, "another mod's id");

        std::fs::write(folder.join(RULES), "{").unwrap();
        assert!(!pack.rules_of(&sodium).locked);
        pack.write_rules(&lock, Vec::new(), &[sodium]).unwrap();
        assert!(!folder.join(RULES).exists());
    }
}
