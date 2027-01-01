//! The favorites and notes of this computer, as far as an account can have them.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use super::{
    item::{Item, Key, resolve},
    memory::{Known, digest},
};
use crate::{
    Result,
    favorites::{Favorite, Favorites},
    models::{InstalledMod, Note},
    pack_dir::{PackDir, PacksLock},
    settings::{FAVORITES_SYNCED, Values},
};

/// What is here, and what about an item that isn't is known too.
#[derive(Default)]
pub struct Here {
    pub items: BTreeMap<Key, Item>,
    /// By the id in Quadrant Sync.
    pub packs: BTreeMap<String, Pack>,
    /// The digest that the favorites were left with.
    favorites_synced: Option<String>,
    /// The modpacks whose notes or mods can't be read. Nothing follows from
    /// what they don't have.
    pub unreadable: BTreeSet<String>,
}

pub struct Pack {
    dir: PackDir,
    synced: Option<String>,
    /// The mods in it that an account can have a note about.
    mods: BTreeMap<Key, InstalledMod>,
}

/// What an item was here when a sync looked, and what it is to become.
#[derive(Clone)]
pub struct Outcome {
    pub seen: Option<Item>,
    pub item: Option<Item>,
}

impl Here {
    pub fn read(lock: &PacksLock, mc_folder: &Path, values: &Values) -> Result<Self> {
        let mut here = Self::default();
        here.read_favorites(values);
        let mut packs = PackDir::all(mc_folder)?;
        packs.sort_by(|a, b| a.name().cmp(b.name()));
        for dir in packs {
            let Some(id) = dir.sync_info().and_then(|info| info.modpack_id) else {
                continue;
            };
            // Of two copies with one link only the first counts, or their notes
            // would be taken for changes of each other.
            if here.packs.contains_key(&id) || here.unreadable.contains(&id) {
                continue;
            }
            match here.read_pack(lock, dir.clone(), &id) {
                Ok(true) => {}
                unread => {
                    let why = unread.err().map(|error| format!(": {error:#}"));
                    let why = why.unwrap_or_default();
                    log::warn!("The notes of \"{}\" can't be synced{why}", dir.name());
                    here.unreadable.insert(id);
                }
            }
        }
        Ok(here)
    }

    /// Returns whether its notes can be read.
    fn read_pack(&mut self, lock: &PacksLock, dir: PackDir, id: &str) -> Result<bool> {
        let entries = dir.manifest_or_empty()?.mods;
        let Some(file) = dir.notes_to_sync(lock)? else {
            return Ok(false);
        };
        let note = Item::note(file.pack());
        self.items.extend(note.map(|note| (Key::modpack(id), note)));
        let mut mods = BTreeMap::new();
        for entry in entries {
            if let Some(key) = Key::of_mod(id, &entry.source, &entry.id) {
                let note = file.of(&entry).and_then(Item::note);
                self.items.extend(note.map(|note| (key.clone(), note)));
                mods.insert(key, entry);
            }
        }
        let synced = file.synced().map(str::to_string);
        self.packs
            .insert(id.to_string(), Pack { dir, synced, mods });
        Ok(true)
    }

    fn read_favorites(&mut self, values: &Values) {
        let synced = FAVORITES_SYNCED.read(values);
        self.favorites_synced = (!synced.is_empty()).then_some(synced);
        let favorites = Favorites::read(values);
        let items = favorites.each().filter_map(|it| {
            let key = Key::favorite(it)?;
            Some((key, Item::Favorite(Box::new(it.clone()))))
        });
        self.items.extend(items);
    }

    /// Whether the item isn't here if it isn't in [`Self::items`]. It also
    /// isn't known to be missing when there is nowhere to put it.
    pub fn knows(&self, key: &Key) -> bool {
        match key.modpack_id() {
            None => true,
            Some(id) => self
                .packs
                .get(id)
                .is_some_and(|pack| *key == Key::modpack(id) || pack.mods.contains_key(key)),
        }
    }

    /// Takes away what of `known` wasn't remembered of what is here now.
    pub fn keep_valid(&self, known: &mut BTreeMap<Key, Known>) {
        let is_valid = |modpack: Option<&str>| {
            let synced = match modpack {
                None => &self.favorites_synced,
                Some(id) => match self.packs.get(id) {
                    Some(pack) => &pack.synced,
                    None => return false,
                },
            };
            *synced == digest(known, modpack)
        };
        let of = |key: &Key| key.modpack_id().map(str::to_string);
        let all: BTreeSet<_> = known.keys().map(of).collect();
        let valid: BTreeSet<_> = all
            .into_iter()
            .filter(|of| is_valid(of.as_deref()))
            .collect();
        known.retain(|key, _| valid.contains(&of(key)));
    }
}

impl Pack {
    /// Gives the notes of this modpack what became of them, and what the user
    /// wrote since stays. `known` becomes what there is to remember, and only of
    /// notes that there still can be. Returns whether a note is another now.
    pub fn settle(
        &self,
        lock: &PacksLock,
        now: &Here,
        id: &str,
        outcomes: &BTreeMap<Key, Outcome>,
        known: &mut BTreeMap<Key, Known>,
    ) -> Result<bool> {
        let of_it = |key: &Key| key.modpack_id() == Some(id);
        let current = now.packs.get(id);
        let current = current.filter(|current| current.synced == self.synced);
        let file = match current {
            Some(current) => current.dir.notes_to_sync(lock)?,
            None => None,
        };
        let (Some(current), Some(mut file)) = (current, file) else {
            // Another one has its place, or it is gone. The next sync sees.
            known.retain(|key, _| !of_it(key));
            return Ok(false);
        };
        known.retain(|key, _| !of_it(key) || now.knows(key));
        let mut is_changed = false;
        for (key, outcome) in outcomes.iter().filter(|(key, _)| of_it(key)) {
            let now_it = now.items.get(key);
            let item = resolve(outcome.seen.as_ref(), now_it, outcome.item.as_ref());
            if item.as_ref() == now_it {
                continue;
            }
            let note = match item {
                Some(Item::Note(note)) => note,
                _ => Note::default(),
            };
            if *key == Key::modpack(id) {
                file.set_pack(&note);
            } else if let Some(entry) = current.mods.get(key) {
                file.set(entry, &note);
            } else {
                continue;
            }
            is_changed = true;
        }
        file.set_synced(digest(known, Some(id)));
        current.dir.write_notes(lock, file)?;
        Ok(is_changed)
    }
}

/// [`Pack::settle`] for the favorites.
pub fn settle_favorites(
    values: &mut Values,
    outcomes: &BTreeMap<Key, Outcome>,
    known: &BTreeMap<Key, Known>,
) -> bool {
    let mut favorites = Favorites::read(values);
    let mut each: Vec<(Option<Key>, Favorite)> = favorites
        .each()
        .map(|it| (Key::favorite(it), it.clone()))
        .collect();
    let mut is_changed = false;
    for (key, outcome) in outcomes
        .iter()
        .filter(|(key, _)| key.modpack_id().is_none())
    {
        let place = each.iter().position(|(it, _)| it.as_ref() == Some(key));
        let now = place.map(|place| Item::Favorite(Box::new(each[place].1.clone())));
        let item = resolve(outcome.seen.as_ref(), now.as_ref(), outcome.item.as_ref());
        if item == now {
            continue;
        }
        is_changed = true;
        place.map(|place| each.remove(place));
        if let Some(Item::Favorite(favorite)) = item {
            each.push((Some(key.clone()), *favorite));
        }
    }
    if is_changed {
        favorites.replace(each.into_iter().map(|(_, it)| it).collect());
        favorites.write(values);
    }
    match digest(known, None) {
        Some(synced) => FAVORITES_SYNCED.write(values, synced),
        None => drop(values.remove(FAVORITES_SYNCED.key)),
    }
    is_changed
}
