//! What a sync comes to: what is sent, what changes here, and what is remembered
//! then.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    Unsent,
    cloud::{Change, CloudLibrary, Refused},
    here::{Here, Outcome},
    item::{Item, Key, Kind, resolve},
    mark::{Mark, OfMod, without_mark},
    memory::{Known, Memory, digest_of},
};
use crate::{Error, account::client::AccountClient, favorites::Favorites, ports::SecretStore};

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
    /// What was remembered of this account.
    pub before: BTreeMap<Key, Known>,
    /// What to remember if no change is made.
    pub known: BTreeMap<Key, Known>,
    pub unsent: Unsent,
    /// The mods that left their modpack here and that the account knows that of,
    /// or has no note about.
    pub told: BTreeSet<Key>,
    /// Those of which a change tells it.
    pub telling: BTreeSet<Key>,
    /// [`Memory::invalid`], as far as that is still so.
    pub invalid: Vec<(Key, String)>,
}

/// What became of the changes.
#[derive(Default)]
pub struct Sent {
    /// Of the account's library, if anything was applied.
    pub revision: i64,
    /// Whether somebody else changed one of the items since.
    pub has_conflicts: bool,
    /// Why the rest wasn't sent, or maybe was and nobody said so.
    pub failed: Option<Error>,
}

impl Plan {
    pub fn of(here: &Here, there: &CloudLibrary, memory: &Memory) -> Self {
        let of_account = memory.items();
        let mut before = of_account.clone();
        here.keep_valid(&mut before);
        // The account lost these without the user deleting them.
        before.retain(|key, known| {
            let left = key.modpack_id().and_then(|id| there.left.get(id));
            let lost = left.copied().max(there.cleared);
            lost.is_none_or(|lost| known.revision >= lost)
        });
        let values = there.items.iter().map(|it| (&it.key, &it.value));
        let values: BTreeMap<_, _> = values.collect();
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
        let untouched = of_account.iter().filter(|(key, _)| here.doubts(key));
        plan.known
            .extend(untouched.map(|(key, known)| (key.clone(), known.clone())));
        let all: BTreeSet<_> = here
            .items
            .keys()
            .chain(theirs.keys())
            .chain(before.keys())
            .collect();
        for key in all {
            let of_mod = here.of_mod(key);
            let is_here = here.knows(key);
            if !(is_here || of_mod.is_some()) || here.doubts(key) || unread.contains(key) {
                continue;
            }
            let (ours, theirs) = (here.items.get(key), theirs.get(key));
            let before = before.get(key).map(|known| &known.item);
            let their_item = theirs.map(|known| &known.item);
            let their_value = values.get(key).copied();
            let their_mark = their_value.and_then(Mark::of);
            let mut item = match is_here {
                true => resolve(before, ours, their_item),
                false => their_item.cloned(),
            };
            let is_over = their_mark.as_ref().zip(their_item);
            let is_over = is_over.zip(there.now.zip(of_mod));
            if is_over.is_some_and(|((mark, note), (now, of_mod))| mark.is_over(note, of_mod, now))
            {
                let is_as_it_was = ours.is_none()
                    || of_mod != Some(OfMod::Here) && (ours == before || ours == their_item);
                item = item.filter(|_| !is_as_it_was);
            }
            let is_gone = matches!(of_mod, Some(OfMod::Gone { .. }));
            let is_told = matches!(of_mod, Some(OfMod::Gone { is_told: true, .. }));
            if is_told && before.is_none() && their_item.is_none() {
                // The account had it, and it went there once its time was over. Here
                // it stays for when the mod comes back.
                let seen = ours.cloned();
                let item = seen.clone();
                plan.outcomes.insert(key.clone(), Outcome { seen, item });
                continue;
            }
            let mark = there.now.zip(of_mod).zip(item.as_ref());
            let mark = mark.and_then(|((now, of_mod), note)| {
                Mark::instead_of(their_mark.as_ref(), note, of_mod, now)
            });
            let is_silent = is_gone && mark.is_some() && here.is_silent(key);
            let mark = mark.filter(|_| !is_silent);
            let asks = is_gone && mark.is_some();
            if is_gone && !asks && !is_silent && there.now.is_some() {
                plan.told.insert(key.clone());
            }
            if item.as_ref() != their_item || mark.is_some() {
                let mut value = item.as_ref().map(|item| item.value_over(their_value));
                if let Some((value, mark)) = value.as_mut().zip(mark) {
                    mark.put(value);
                }
                let named = value
                    .as_ref()
                    .map(|it| (key.clone(), digest_of(&without_mark(it))));
                if item.as_ref().is_some_and(|item| !item.fits()) {
                    plan.unsent.too_long += 1;
                } else if let Some(invalid) = named.filter(|it| memory.invalid.contains(it)) {
                    plan.invalid.push(invalid);
                } else {
                    plan.telling.extend(asks.then(|| key.clone()));
                    plan.changes.push(Change {
                        key: key.clone(),
                        value,
                        base: theirs.map(|known| known.revision),
                    });
                }
            }
            if !is_here {
                continue;
            }
            plan.known
                .extend(theirs.map(|known| (key.clone(), known.clone())));
            let seen = ours.cloned();
            plan.outcomes.insert(key.clone(), Outcome { seen, item });
        }
        plan.leave_out_too_many_favorites(there);
        plan.before = of_account;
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

    /// Sends `changes` and notes what the account has then.
    pub async fn send<S: SecretStore>(
        &mut self,
        account: &AccountClient<S>,
        mut changes: Vec<Change>,
    ) -> Sent {
        // What is deleted makes room, and what is new needs it.
        changes.sort_by_key(|change| (change.value.is_some(), change.base.is_none()));
        let mut waiting = in_parts(changes);
        waiting.reverse();
        let (mut sent, mut requests) = (Sent::default(), 0);
        while let Some(mut part) = waiting.pop() {
            if requests >= MAX_REQUESTS {
                self.unsent.is_full = true;
                break;
            }
            requests += 1;
            let changed = match account.change_library(&part).await {
                Ok(Ok(changed)) => changed,
                Err(error) => {
                    sent.failed = Some(error);
                    break;
                }
                // It took none of them because of one.
                Ok(Err(_)) if part.len() > 1 => {
                    let rest = part.split_off(part.len() / 2);
                    waiting.extend([rest, part]);
                    continue;
                }
                Ok(Err(Refused::Full)) => {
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
                Ok(Err(Refused::Invalid)) => {
                    let values = part.into_iter().filter_map(|it| Some((it.key, it.value?)));
                    self.invalid
                        .extend(values.map(|(key, value)| (key, digest_of(&without_mark(&value)))));
                    log::warn!("The Quadrant ID doesn't take one of the favorites or notes");
                    continue;
                }
            };
            sent.revision = sent.revision.max(changed.revision);
            sent.has_conflicts |= !changed.conflicts.is_empty();
            for applied in changed.applied {
                self.told.extend(self.telling.take(&applied.key));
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
        sent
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
