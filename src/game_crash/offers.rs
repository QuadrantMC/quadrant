//! What was done about a crash so far, and what a note still offers.

use std::{
    collections::{HashMap, HashSet},
    mem::discriminant,
};

use quadrant_core::{
    launcher::repair::{Lack, Repair},
    modpacks::items::PackItem,
};

use super::{
    fix::{Fix, ModRepair},
    op::Jar,
};

/// How many a note offers.
const MOST: usize = 4;

/// How the repair of a mod ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Done,
    Lacks(Lack),
}

/// What was done in the modpacks since their last games started.
#[derive(Default)]
pub struct Progress {
    /// The mods that were turned off for a crash, each by its jar, with those
    /// that went along because they need it.
    pub turned_off: HashMap<Jar, Vec<PackItem>>,
    pub deleted: HashSet<Jar>,
    /// By the modpack's name.
    pub repairs: HashMap<(String, Repair), Outcome>,
}

impl Progress {
    /// Forgets what was done in `pack`, whose mods may have been changed
    /// elsewhere by now.
    pub fn forget(&mut self, pack: &str) {
        self.turned_off.retain(|jar, _| jar.pack != pack);
        self.deleted.retain(|jar| jar.pack != pack);
        self.repairs.retain(|(of, _), _| of != pack);
    }

    pub fn outcome(&self, repair: &ModRepair) -> Option<Outcome> {
        self.repairs.get(&repair.key()).copied()
    }

    /// The repairs that nothing could be found for and whose mods are still
    /// in the way.
    pub fn lacking<'a>(&self, fixes: &'a [Fix]) -> Vec<(&'a ModRepair, Lack)> {
        let repairs = fixes.iter().filter_map(Fix::repair);
        let lacking = repairs.filter_map(|repair| match self.outcome(repair)? {
            Outcome::Lacks(lack) if !repair.jar().is_some_and(|jar| self.is_gone(&jar)) => {
                Some((repair, lack))
            }
            _ => None,
        });
        let mut found: Vec<(&ModRepair, Lack)> = Vec::new();
        for (repair, lack) in lacking {
            if !found.iter().any(|(it, _)| it.key() == repair.key()) {
                found.push((repair, lack));
            }
        }
        found
    }

    fn is_gone(&self, jar: &Jar) -> bool {
        self.turned_off.contains_key(jar) || self.deleted.contains(jar)
    }

    /// Whether the jar isn't what it was, so that it can't be switched.
    fn is_replaced(&self, jar: &Jar) -> bool {
        let file = jar.file.clone();
        let change = (jar.pack.clone(), Repair::Change { file });
        self.deleted.contains(jar) || self.repairs.get(&change) == Some(&Outcome::Done)
    }

    /// What of `fixes`, which are all there are, is to be offered now. Several
    /// mods are repaired with one button.
    pub fn offers(&self, fixes: &[Fix]) -> Vec<Fix> {
        let mut repairs: Vec<&ModRepair> = Vec::new();
        for repair in fixes.iter().filter_map(Fix::repair) {
            if !repairs.iter().any(|it| it.key() == repair.key()) {
                repairs.push(repair);
            }
        }
        let are_several = repairs.len() > 1;
        let is_left = |repair: &&&ModRepair| {
            self.outcome(repair).is_none() && !repair.jar().is_some_and(|jar| self.is_gone(&jar))
        };
        let left: Vec<_> = repairs.iter().filter(is_left).copied().cloned().collect();

        let mut offers = Vec::new();
        if are_several {
            match left.as_slice() {
                [] => {}
                [one] => offers.push(Fix::Repair(one.clone())),
                _ => offers.push(Fix::RepairAll(left.clone())),
            }
        }
        for fix in fixes {
            let Fix::Repair(repair) = fix else {
                offers.push(fix.clone());
                continue;
            };
            match &self.outcome(repair) {
                Some(Outcome::Lacks(lack)) => {
                    let is_gone = repair.jar().is_some_and(|jar| self.is_gone(&jar));
                    let instead = repair.instead(*lack, are_several).into_iter();
                    offers.extend(instead.filter(|fix| !is_gone || fix.jar().is_some()));
                }
                Some(Outcome::Done) if !are_several => offers.push(fix.clone()),
                None if !are_several && left.contains(repair) => offers.push(fix.clone()),
                _ => {}
            }
        }

        let mut shown: Vec<Fix> = Vec::new();
        for fix in offers {
            let jar = fix.jar();
            // Two causes may have another name for the same jar.
            let is_same = |it: &Fix| {
                *it == fix
                    || jar.is_some() && it.jar() == jar && discriminant(it) == discriminant(&fix)
            };
            if jar.is_some_and(|jar| self.is_replaced(jar)) || shown.iter().any(is_same) {
                continue;
            }
            // Once it is off it may as well go.
            let delete = match &fix {
                Fix::TurnOff { jar, name } if self.turned_off.contains_key(jar) => {
                    Some(Fix::Delete {
                        jar: jar.clone(),
                        name: name.clone(),
                    })
                }
                _ => None,
            };
            shown.push(fix);
            shown.extend(delete);
        }
        // What is off isn't in the way any more, so it makes room for the rest,
        // and so does what of several only leads to another page.
        shown.sort_by_key(|fix| match fix {
            Fix::FindMod { .. } | Fix::OtherVersion { .. } if are_several => 1,
            _ if fix
                .jar()
                .is_some_and(|jar| self.turned_off.contains_key(jar)) =>
            {
                2
            }
            _ => 0,
        });
        shown.truncate(MOST);
        shown
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::launcher::repair::Game;

    use super::*;

    fn jar(file: &str) -> Jar {
        Jar {
            pack: "Alpha".into(),
            file: file.into(),
        }
    }

    fn repair(name: &str, repair: Repair) -> Fix {
        Fix::Repair(ModRepair {
            pack: "Alpha".into(),
            name: name.into(),
            game: Game {
                minecraft: "1.21.1".into(),
                loader: None,
            },
            repair,
            link: None,
        })
    }

    fn change(name: &str) -> Fix {
        let file = format!("{name}.jar");
        repair(name, Repair::Change { file })
    }

    fn install(name: &str) -> Fix {
        repair(name, Repair::Install { id: name.into() })
    }

    fn off(name: &str) -> Fix {
        Fix::TurnOff {
            jar: jar(&format!("{name}.jar")),
            name: name.into(),
        }
    }

    fn delete(name: &str) -> Fix {
        Fix::Delete {
            jar: jar(&format!("{name}.jar")),
            name: name.into(),
        }
    }

    fn ended(progress: &mut Progress, fix: &Fix, outcome: Outcome) {
        let key = fix.repair().unwrap().key();
        progress.repairs.insert(key, outcome);
    }

    #[test]
    fn a_mod_without_a_version_for_the_game_can_be_turned_off_or_deleted() {
        let mut progress = Progress::default();
        let fixes = [change("iris")];
        assert_eq!(progress.offers(&fixes), fixes);

        ended(&mut progress, &fixes[0], Outcome::Lacks(Lack::NoneForGame));
        assert_eq!(progress.offers(&fixes), [off("iris"), delete("iris")]);
        assert_eq!(progress.lacking(&fixes).len(), 1);

        progress.deleted.insert(jar("iris.jar"));
        assert_eq!(progress.offers(&fixes), []);
        assert!(progress.lacking(&fixes).is_empty());
    }

    #[test]
    fn a_mod_that_two_causes_name_differently_is_repaired_once() {
        let file = "create.jar".to_string();
        let again = repair("create", Repair::Change { file: file.clone() });
        let fixes = [repair("Create", Repair::Change { file }), again];
        let mut progress = Progress::default();
        assert_eq!(progress.offers(&fixes), fixes[..1]);
        ended(&mut progress, &fixes[0], Outcome::Lacks(Lack::NoneFits));
        assert_eq!(progress.lacking(&fixes).len(), 1);
    }

    #[test]
    fn every_mod_that_is_on_can_be_turned_off() {
        let mut progress = Progress::default();
        let mut fixes: Vec<_> = ["a", "b", "c", "d"].map(install).to_vec();
        fixes.push(change("e"));
        for fix in &fixes {
            ended(&mut progress, fix, Outcome::Lacks(Lack::NoneFits));
        }
        assert_eq!(progress.offers(&fixes)[0], off("e"));
    }

    #[test]
    fn a_jar_with_two_names_has_one_button() {
        let mut progress = Progress::default();
        let other_name = Fix::TurnOff {
            jar: jar("iris.jar"),
            name: "Iris Shaders".into(),
        };
        let fixes = [change("iris"), other_name];
        ended(&mut progress, &fixes[0], Outcome::Lacks(Lack::NoneForGame));
        assert_eq!(progress.offers(&fixes), [off("iris"), delete("iris")]);
    }

    #[test]
    fn a_missing_mod_that_isnt_found_can_be_looked_for() {
        let mut progress = Progress::default();
        let fixes = [install("fabric-api")];
        ended(&mut progress, &fixes[0], Outcome::Lacks(Lack::Unknown));
        let find = Fix::FindMod {
            pack: "Alpha".into(),
            name: "fabric-api".into(),
        };
        assert_eq!(progress.offers(&fixes), [find]);
    }

    #[test]
    fn several_mods_are_repaired_with_one_button() {
        let mut progress = Progress::default();
        let fixes = [install("a"), change("b"), change("b"), install("c")];
        let all = |fixes: &[&Fix]| {
            let repairs = fixes.iter().filter_map(|fix| fix.repair().cloned());
            Fix::RepairAll(repairs.collect())
        };
        let [a, b, _, c] = &fixes;
        assert_eq!(progress.offers(&fixes), [all(&[a, b, c])]);

        ended(&mut progress, a, Outcome::Done);
        ended(&mut progress, b, Outcome::Lacks(Lack::NoneFits));
        assert_eq!(progress.offers(&fixes), [c.clone(), off("b")]);

        progress.forget("Another");
        assert_eq!(progress.offers(&fixes).len(), 2);
        progress.forget("Alpha");
        assert_eq!(progress.offers(&fixes), [all(&[a, b, c])]);
    }

    #[test]
    fn the_mods_that_are_still_on_come_before_those_that_are_off() {
        let mut progress = Progress::default();
        let fixes = ["a", "b", "c"].map(change);
        for fix in &fixes {
            ended(&mut progress, fix, Outcome::Lacks(Lack::NoneForGame));
        }
        for name in ["a", "b"] {
            let jar = jar(&format!("{name}.jar"));
            progress.turned_off.insert(jar, Vec::new());
        }
        let offers = progress.offers(&fixes);
        assert_eq!(offers, [off("c"), off("a"), delete("a"), off("b")]);
    }

    #[test]
    fn a_mod_with_another_version_is_no_longer_switched() {
        let mut progress = Progress::default();
        let fixes = [change("iris"), off("iris")];
        assert_eq!(progress.offers(&fixes), fixes);
        ended(&mut progress, &fixes[0], Outcome::Done);
        assert_eq!(progress.offers(&fixes), [change("iris")]);
    }
}
