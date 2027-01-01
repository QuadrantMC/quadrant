//! What was decided about single mods of a pack on this computer.

use super::{PackDir, PacksLock};
use crate::{
    Result,
    models::{InstalledMod, ModSource},
    rules::{Rules, RulesFile},
};

impl PackDir {
    /// The rules of the pack's mods, and maybe of some it no longer has.
    pub(crate) fn rules(&self) -> RulesFile {
        RulesFile::read(&self.path())
    }

    /// The rules of one of the pack's mods.
    pub fn rules_of(&self, entry: &InstalledMod) -> Rules {
        self.rules().of(&entry.source, &entry.id)
    }

    /// Writes the rules of `mods`, which are all the pack has, and drops those
    /// of others.
    pub(crate) fn write_rules(
        &self,
        _lock: &PacksLock,
        mut rules: RulesFile,
        mods: &[InstalledMod],
    ) -> Result<()> {
        let has = |source: &ModSource, id: &str| {
            let mut mods = mods.iter();
            mods.any(|entry| entry.id == id && entry.source == *source)
        };
        rules.retain(has);
        rules.write(&self.path())
    }

    /// Gives the pack's mods, which are about to become `new` instead of
    /// `old`, the rules and the notes they have now, also when one comes from the other
    /// provider from now on. Those of `old` stay in case that fails.
    pub(crate) fn carry_rules(
        &self,
        lock: &PacksLock,
        old: &[InstalledMod],
        new: &[InstalledMod],
    ) -> Result<()> {
        let mut rules = self.rules();
        for entry in new {
            if rules.of(&entry.source, &entry.id) != Rules::default() {
                continue;
            }
            let before = old.iter().filter(|old| old.is_same_mod(entry));
            let known = before
                .map(|old| rules.of(&old.source, &old.id))
                .find(|rules| *rules != Rules::default());
            if let Some(known) = known {
                rules.set(&entry.source, &entry.id, known);
            }
        }
        self.write_rules(lock, rules, &[old, new].concat())?;
        self.carry_notes(lock, old, new)
    }

    pub(crate) fn forget_rules(&self, _lock: &PacksLock) -> Result<()> {
        RulesFile::default().write(&self.path())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::modpack_path;

    #[test]
    fn only_rules_about_a_mod_of_the_pack_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(modpack_path(dir.path(), "alpha")).unwrap();
        let pack = PackDir::open(dir.path(), "alpha").unwrap();
        let entry = |id: &str| InstalledMod::minimal(id.into(), ModSource::Modrinth, String::new());
        let (sodium, gone) = (entry("sodium"), entry("gone"));
        let locked = Rules {
            locked: true,
            ..Rules::default()
        };
        let lock = pack.lock().unwrap();

        let mut rules = pack.rules();
        for entry in [&sodium, &gone] {
            rules.set(&entry.source, &entry.id, locked);
        }
        pack.write_rules(&lock, rules, std::slice::from_ref(&sodium))
            .unwrap();
        assert_eq!(pack.rules_of(&sodium), locked);
        assert_eq!(pack.rules_of(&gone), Rules::default());
    }
}
