//! What a sync comes to: what is sent, what changes here, and what is remembered
//! then.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    Unsent,
    cloud::{Change, CloudLibrary, Refused},
    here::{Here, Outcome},
    item::{Item, Key, Kind, resolve},
    memory::Known,
};
use crate::{Result, account::client::AccountClient, favorites::Favorites, ports::SecretStore};

/// How much one request changes, of the 500 items and 2 MiB that the API takes.
const MAX_CHANGES: usize = 500;
const MAX_BYTES: usize = 1024 * 1024;
/// How many requests a sync makes to find out which change was refused.
const MAX_REQUESTS: usize = 40;

/// Everything that a sync decided on, before it is done.
#[derive(Default)]
pub struct Plan {
    pub outcomes: BTreeMap<Key, Outcome>,
    pub changes: Vec<Change>,
    /// What to remember if no change is made.
    pub known: BTreeMap<Key, Known>,
    pub unsent: Unsent,
}

impl Plan {
    pub fn of(here: &Here, there: &CloudLibrary, of_account: &BTreeMap<Key, Known>) -> Self {
        let mut before = of_account.clone();
        here.keep_valid(&mut before);
        // The account lost these without the user deleting them.
        before.retain(|key, known| {
            let left = key.modpack_id().and_then(|id| there.left.get(id));
            left.is_none_or(|left| known.revision >= *left)
        });
        let mut theirs = BTreeMap::new();
        let mut unread = BTreeSet::new();
        for it in &there.items {
            match Item::read(&it.key, &it.value) {
                Some(item) => {
                    let revision = it.revision;
                    theirs.insert(it.key.clone(), Known { item, revision });
                }
                // Of a later Quadrant, whose it stays.
                None => drop(unread.insert(&it.key)),
            }
        }

        let mut plan = Self::default();
        let of_unreadable = |key: &Key| {
            key.modpack_id()
                .is_some_and(|id| here.unreadable.contains(id))
        };
        let untouched = of_account.iter().filter(|(key, _)| of_unreadable(key));
        plan.known
            .extend(untouched.map(|(key, known)| (key.clone(), known.clone())));
        let all: BTreeSet<_> = here
            .items
            .keys()
            .chain(theirs.keys())
            .chain(before.keys())
            .collect();
        for key in all {
            if !here.knows(key) || unread.contains(key) {
                continue;
            }
            let (ours, theirs) = (here.items.get(key), theirs.get(key));
            let before = before.get(key).map(|known| &known.item);
            let their_item = theirs.map(|known| &known.item);
            let item = resolve(before, ours, their_item);
            if item.as_ref() != their_item {
                if item.as_ref().is_none_or(Item::fits) {
                    plan.changes.push(Change {
                        key: key.clone(),
                        value: item.as_ref().map(Item::value),
                        base: theirs.map(|known| known.revision),
                    });
                } else {
                    plan.unsent.too_long += 1;
                }
            }
            plan.known
                .extend(theirs.map(|known| (key.clone(), known.clone())));
            let seen = ours.cloned();
            plan.outcomes.insert(key.clone(), Outcome { seen, item });
        }
        plan.leave_out_too_many_favorites(there);
        plan
    }

    /// The account refuses everything in a request that has one favorite too
    /// many, so the oldest ones that are new to it aren't sent.
    fn leave_out_too_many_favorites(&mut self, there: &CloudLibrary) {
        let of_favorite = |change: &Change| change.key.kind == Kind::Favorite;
        let has = there
            .items
            .iter()
            .filter(|it| it.key.kind == Kind::Favorite);
        let deleted = self
            .changes
            .iter()
            .filter(|it| of_favorite(it) && it.value.is_none());
        let room = (Favorites::MAX + deleted.count()).saturating_sub(has.count());
        let added = |change: &Change| match self.outcomes.get(&change.key)?.item {
            Some(Item::Favorite(ref it)) if change.base.is_none() => Some(it.added),
            _ => None,
        };
        let mut new: Vec<_> = self
            .changes
            .iter()
            .filter_map(|change| Some((added(change)?, change.key.clone())))
            .collect();
        if new.len() <= room {
            return;
        }
        new.sort();
        new.truncate(new.len() - room);
        let left_out: BTreeSet<_> = new.into_iter().map(|(_, key)| key).collect();
        self.changes
            .retain(|change| !left_out.contains(&change.key));
        self.unsent.is_full = true;
    }

    pub fn is_about_packs(&self) -> bool {
        let is_changed = |(key, outcome): (&Key, &Outcome)| {
            key.modpack_id().is_some() && outcome.seen != outcome.item
        };
        self.outcomes.iter().any(is_changed)
            || self.changes.iter().any(|it| it.key.modpack_id().is_some())
    }

    /// Sends `changes` and notes what the account has then. Returns its revision,
    /// or `None` if somebody else changed one of the items since.
    pub async fn send<S: SecretStore>(
        &mut self,
        account: &AccountClient<S>,
        mut changes: Vec<Change>,
    ) -> Result<Option<i64>> {
        // What is deleted makes room, and what is new needs it.
        changes.sort_by_key(|change| (change.value.is_some(), change.base.is_none()));
        let mut waiting = in_parts(changes);
        waiting.reverse();
        let (mut revision, mut is_current, mut requests) = (0, true, 0);
        while let Some(mut part) = waiting.pop() {
            if requests >= MAX_REQUESTS {
                self.unsent.is_full = true;
                break;
            }
            requests += 1;
            let changed = match account.change_library(&part).await? {
                Ok(changed) => changed,
                // It took none of them because of one.
                Err(_) if part.len() > 1 => {
                    let rest = part.split_off(part.len() / 2);
                    waiting.extend([rest, part]);
                    continue;
                }
                Err(Refused::Full) => {
                    self.unsent.is_full = true;
                    // Trying the rest of its kind too would use up the requests
                    // that the account may make, with every sync.
                    let is_favorite = |change: &Change| change.key.kind == Kind::Favorite;
                    let refused = part.first().map(is_favorite);
                    for part in &mut waiting {
                        part.retain(|change| {
                            change.base.is_some() || Some(is_favorite(change)) != refused
                        });
                    }
                    waiting.retain(|part| !part.is_empty());
                    continue;
                }
                Err(Refused::Invalid) => {
                    log::warn!("The Quadrant ID doesn't take one of the favorites or notes");
                    continue;
                }
            };
            revision = revision.max(changed.revision);
            is_current &= changed.conflicts.is_empty();
            for applied in changed.applied {
                let outcome = self.outcomes.get(&applied.key);
                match outcome.and_then(|outcome| outcome.item.clone()) {
                    Some(item) => {
                        let revision = applied.revision;
                        self.known.insert(applied.key, Known { item, revision });
                    }
                    None => drop(self.known.remove(&applied.key)),
                }
            }
        }
        Ok(is_current.then_some(revision))
    }
}

/// `changes` in requests that aren't too large.
fn in_parts(changes: Vec<Change>) -> Vec<Vec<Change>> {
    let mut parts: Vec<Vec<Change>> = Vec::new();
    let mut bytes = 0;
    for change in changes {
        let value = change.value.as_ref().map(ToString::to_string);
        let size = value.map_or(0, |value| value.len()) + change.key.key.len() + 100;
        match parts.last_mut() {
            Some(part) if part.len() < MAX_CHANGES && bytes + size <= MAX_BYTES => {
                part.push(change);
                bytes += size;
            }
            _ => {
                parts.push(vec![change]);
                bytes = size;
            }
        }
    }
    parts
}
