//! The mods that can cause a problem, in an order in which the first ones never
//! need a later one.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::modpacks::{items::PackItem, needs::LinkedMod};

/// A mod that was on when the search began.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suspect {
    /// What it is where the user has it.
    pub item: PackItem,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The name of its jar.
    pub file: String,
    /// The places of the mods that it doesn't work without.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    needs: Vec<usize>,
}

impl From<LinkedMod> for Suspect {
    fn from(it: LinkedMod) -> Self {
        Self {
            item: it.item,
            name: it.name,
            version: it.version,
            file: it.file,
            needs: it.needs,
        }
    }
}

/// Mods that are only ever on together: one, or several that need each other.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Unit {
    members: BTreeSet<usize>,
    /// Those and all that they need.
    whole: BTreeSet<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<Suspect>", into = "Vec<Suspect>")]
pub struct Suspects {
    mods: Vec<Suspect>,
    /// Each after those it needs.
    units: Vec<Unit>,
}

impl From<Suspects> for Vec<Suspect> {
    fn from(suspects: Suspects) -> Self {
        suspects.mods
    }
}

impl From<Vec<Suspect>> for Suspects {
    fn from(mut mods: Vec<Suspect>) -> Self {
        let count = mods.len();
        for it in &mut mods {
            it.needs.retain(|need| *need < count);
        }
        let mut units: Vec<Unit> = Vec::new();
        for place in 0..count {
            let whole = whole(&mods, place);
            // Those that need each other need the same.
            match units.iter_mut().find(|unit| unit.whole == whole) {
                Some(unit) => drop(unit.members.insert(place)),
                None => units.push(Unit {
                    members: BTreeSet::from([place]),
                    whole,
                }),
            }
        }
        // What something needs has less to it than the thing itself.
        units.sort_by_key(|unit| unit.whole.len());
        Self { mods, units }
    }
}

/// The mod at `place` with all that it needs, and what that needs in turn.
fn whole(mods: &[Suspect], place: usize) -> BTreeSet<usize> {
    let mut whole = BTreeSet::from([place]);
    let mut left = vec![place];
    while let Some(place) = left.pop() {
        left.extend(mods[place].needs.iter().filter(|need| whole.insert(**need)));
    }
    whole
}

impl Suspects {
    pub fn all(&self) -> &[Suspect] {
        &self.mods
    }

    /// The others that don't work without the mod at `place`.
    pub fn needing(&self, place: usize) -> Vec<&Suspect> {
        let others = (0..self.mods.len()).filter(|other| *other != place);
        let needing = others.filter(|other| whole(&self.mods, *other).contains(&place));
        needing.map(|other| &self.mods[other]).collect()
    }

    pub(super) fn units(&self) -> usize {
        self.units.len()
    }

    /// The mods of `units`, each once.
    pub(super) fn members(&self, units: &[usize]) -> Vec<usize> {
        let members = units.iter().flat_map(|unit| &self.units[*unit].members);
        members.copied().collect()
    }

    /// The mods of `units` and all that they need.
    pub(super) fn with_needed(&self, units: &[usize]) -> BTreeSet<usize> {
        let whole = units.iter().flat_map(|unit| &self.units[*unit].whole);
        whole.copied().collect()
    }

    pub(super) fn is_in(&self, unit: usize, mods: &BTreeSet<usize>) -> bool {
        self.units[unit].members.is_subset(mods)
    }
}
