//! Deletes the notes about mods that left their modpack long ago, whether or not
//! anything is synced.

use std::path::Path;

use chrono::{DateTime, Utc};

use super::{Library, here::Here, memory::digest};
use crate::{
    Result,
    pack_dir::{PackDir, lock_packs},
    settings::Values,
};

impl Library {
    /// Brings the notes of every modpack in line with the mods that it has at
    /// `now`. A note whose mod is gone for long enough goes, also from what is
    /// remembered of the account. From the account it goes with a sync, see
    /// [`mark`](super::mark).
    pub fn delete_old_notes(&self, mc_folder: &Path, now: DateTime<Utc>) -> Result<()> {
        if !mc_folder.join("modpacks").is_dir() {
            return Ok(());
        }
        let _lock = self.lock()?;
        let packs = lock_packs(mc_folder)?;
        for pack in PackDir::all(mc_folder)? {
            if let Err(error) = pack.tidy_notes(&packs, now) {
                log::warn!("Can't tidy the notes of \"{}\": {error:#}", pack.name());
            }
        }

        let before = self.memory()?;
        let mut known = before.items();
        let here = Here::read(&packs, mc_folder, &Values::default(), now)?;
        for (id, pack) in &here.packs {
            let synced = digest(&known, Some(id));
            let mut rest = known.clone();
            rest.retain(|key, _| !pack.expired.contains_key(key));
            if rest.len() == known.len() {
                continue;
            }
            match pack.stays_known(&packs, synced, digest(&rest, Some(id))) {
                Ok(()) => known = rest,
                Err(error) => log::warn!("Can't forget an old note yet: {error:#}"),
            }
        }
        let mut after = before.clone();
        after.remember(&known);
        if after != before {
            after.write(&self.file())?;
        }
        Ok(())
    }
}
