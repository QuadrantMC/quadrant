//! The favorites and notes of this computer, as far as an account can have them.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use chrono::{DateTime, Utc};

use super::{
    item::{Item, Key, Kind, resolve},
    mark::OfMod,
    memory::{Known, digest},
};
use crate::{
    Result,
    favorites::{Favorite, Favorites},
    models::{InstalledMod, Note},
    pack_dir::{
        PackDir, PacksLock,
        notes::{Left, Writing},
    },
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
    /// The same about single items.
    doubted: BTreeSet<Key>,
    are_favorites_unreadable: bool,
    /// The modpacks whose notes can't be written. What is asked about them would be
    /// forgotten, and asked again with every sync.
    silent: BTreeSet<String>,
    /// When all of this was so.
    at: DateTime<Utc>,
}

pub struct Pack {
    dir: PackDir,
    synced: Option<String>,
    /// Whose notes they are, if they were synced before.
    pub owner: Option<String>,
    /// The mods that an account can have a note about. One that isn't in the
    /// modpack any more keeps its note, and that is synced like the others.
    mods: BTreeMap<Key, InstalledMod>,
    /// Those of the notes that the modpack doesn't have, also when the note's time
    /// was over.
    left: BTreeMap<Key, Left>,
    manifest: Writing,
    /// The mods whose note's time was over before the last sync. That it is
    /// missing says nothing.
    pub expired: BTreeMap<Key, InstalledMod>,
}

/// What an item was here when a sync looked, and what it is to become.
#[derive(Clone)]
pub struct Outcome {
    pub seen: Option<Item>,
    pub item: Option<Item>,
}

impl Here {
    pub fn read(
        lock: &PacksLock,
        mc_folder: &Path,
        values: &Values,
        now: DateTime<Utc>,
    ) -> Result<Self> {
        let mut here = Self {
            at: now,
            ..Self::default()
        };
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
            match here.read_pack(lock, dir.clone(), &id, now) {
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
    fn read_pack(
        &mut self,
        lock: &PacksLock,
        dir: PackDir,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let manifest = dir.manifest_or_empty()?;
        let Some(file) = dir.notes_to_sync(lock)? else {
            return Ok(false);
        };
        let Some(unread) = file.unread_mods() else {
            return Ok(false);
        };
        if file.is_pack_unread() {
            self.doubted.insert(Key::modpack(id));
        }
        let note = Item::note(file.pack());
        self.items.extend(note.map(|note| (Key::modpack(id), note)));
        let named = |entry: InstalledMod| {
            let key = Key::of_mod(id, &entry.source, &entry.id)?;
            Some((key, entry))
        };
        let expired = file.expired().into_iter().filter_map(named).collect();
        let writing = Writing::of(&dir, &manifest);
        let left = file.left(&manifest, &writing, now).into_iter();
        let left = left.filter_map(|it| Some((named(it.entry.clone())?.0, it)));
        let left = left.collect();
        let mut mods = BTreeMap::new();
        for entry in manifest.mods.into_iter().chain(file.noted()) {
            if let Some(key) = Key::of_mod(id, &entry.source, &entry.id) {
                let note = file.of(&entry).and_then(Item::note);
                if note.is_none() && unread.contains(&entry.id) {
                    self.doubted.insert(key.clone());
                }
                self.items.extend(note.map(|note| (key.clone(), note)));
                mods.entry(key).or_insert(entry);
            }
        }
        let [synced, owner] = [file.synced(), file.owner()].map(|it| it.map(str::to_string));
        let pack = Pack {
            dir,
            manifest: writing,
            synced,
            owner,
            mods,
            left,
            expired,
        };
        self.packs.insert(id.to_string(), pack);
        Ok(true)
    }

    fn read_favorites(&mut self, values: &Values) {
        let synced = FAVORITES_SYNCED.read(values);
        self.favorites_synced = (!synced.is_empty()).then_some(synced);
        let favorites = Favorites::read(values);
        match favorites.unread() {
            Some(unread) => {
                let keys = unread.iter().filter_map(|(source, id)| Key::of(source, id));
                self.doubted.extend(keys);
            }
            None => self.are_favorites_unreadable = true,
        }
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

    /// What is known of the mod that the item is about. `None` of an item that
    /// isn't about one, or of a modpack that isn't here.
    pub fn of_mod(&self, key: &Key) -> Option<OfMod> {
        let pack = self.packs.get(key.modpack_id()?)?;
        (key.kind == Kind::Mod).then(|| match pack.left.get(key) {
            Some(left) => OfMod::Gone {
                is_told: left.is_told,
                away: left.away,
            },
            None if pack.mods.contains_key(key) => OfMod::Here,
            None => OfMod::Unknown,
        })
    }

    /// Finds out which modpacks of `asked` nothing may be asked about.
    pub fn find_silent(&mut self, lock: &PacksLock, asked: &BTreeSet<Key>) {
        let ids: BTreeSet<_> = asked.iter().filter_map(Key::modpack_id).collect();
        let packs = ids
            .into_iter()
            .filter_map(|id| Some((id, self.packs.get(id)?)));
        let silent = packs.filter(|(_, pack)| !pack.dir.can_write_notes(lock));
        self.silent = silent.map(|(id, _)| id.to_string()).collect();
    }

    pub fn is_silent(&self, key: &Key) -> bool {
        key.modpack_id().is_some_and(|id| self.silent.contains(id))
    }

    /// Whether there is something about the item that can't be read, so that
    /// nothing follows from what is in [`Self::items`].
    pub fn doubts(&self, key: &Key) -> bool {
        let is_unreadable = match key.modpack_id() {
            None => self.are_favorites_unreadable,
            Some(id) => self.unreadable.contains(id),
        };
        is_unreadable || self.doubted.contains(key)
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
        known.retain(|key, _| {
            let pack = key.modpack_id().and_then(|id| self.packs.get(id));
            let is_expired = pack.is_some_and(|pack| pack.expired.contains_key(key));
            valid.contains(&of(key)) && !is_expired
        });
    }
}

impl Pack {
    /// Has the rest still count as remembered after something of what `was` known
    /// was forgotten.
    pub fn stays_known(
        &self,
        lock: &PacksLock,
        was: Option<String>,
        is: Option<String>,
    ) -> Result<()> {
        match self.dir.notes_to_sync(lock)? {
            Some(mut file) if self.synced == was => {
                file.set_synced(is);
                self.dir.write_notes(lock, file)
            }
            _ => Ok(()),
        }
    }

    /// Gives the notes of this modpack what became of them, and what the user
    /// wrote since stays. The account knows of the mods in `told` that they are
    /// gone. `known` becomes what there is to remember, and only of
    /// notes that there still can be. Returns whether a note is another now.
    pub fn settle(
        &self,
        lock: &PacksLock,
        now: &Here,
        (id, account): (&str, &str),
        (outcomes, told): (&BTreeMap<Key, Outcome>, &BTreeSet<Key>),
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
        for (_, left) in current.left.iter().filter(|(key, _)| told.contains(key)) {
            file.set_told(&left.entry, &current.manifest, now.at);
        }
        for (_, entry) in self.expired.iter().filter(|(key, _)| now.knows(key)) {
            file.forget_expired(entry);
        }
        file.set_synced(digest(known, Some(id)));
        if file.synced().is_some() {
            file.set_owner(account);
        }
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
    if favorites.unread().is_none() {
        return false;
    }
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

/// Whether `pack` is the copy whose notes are synced, of those here that are
/// linked to the modpack `id`.
pub fn is_synced_copy(mc_folder: &Path, pack: &PackDir, id: &str) -> bool {
    let packs = PackDir::all(mc_folder).unwrap_or_default();
    let mut before = packs.iter().filter(|other| other.name() < pack.name());
    !before.any(|other| {
        other
            .sync_info()
            .and_then(|link| link.modpack_id)
            .as_deref()
            == Some(id)
    })
}
