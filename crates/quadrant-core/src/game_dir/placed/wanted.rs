//! What of a modpack belongs into a game's folder.

use std::path::{Path, PathBuf};

use super::{Origin, Placed};
use crate::{
    Result,
    fs::remembered_sha512,
    models::{FileInPack, InstalledMod},
    on_off::entry_file,
    pack_dir::{PackDir, files::content_files},
};

/// A file of the modpack that belongs into the game's folder.
pub(super) struct Wanted {
    pub(super) file: FileInPack,
    pub(super) from: PathBuf,
    pub(super) sha512: String,
    pub(super) origin: Origin,
}

impl Wanted {
    pub(super) fn placed(&self) -> Placed {
        Placed {
            file: self.file.to_string(),
            sha512: self.sha512.clone(),
            origin: self.origin.clone(),
        }
    }
}

/// The resource packs and shaders that are on in the modpack, in its order.
pub(super) fn wanted(pack: &PackDir, mods: &[InstalledMod]) -> Result<Vec<Wanted>> {
    let folder = pack.path();
    let place_of = |path: &Path| {
        mods.iter()
            .position(|entry| entry_file(&folder, entry).is_some_and(|file| file.path == path))
    };
    let mut wanted = Vec::new();
    for there in content_files(&folder, mods)? {
        if !there.is_on || !there.path.is_file() {
            continue;
        }
        let place = place_of(&there.path);
        let origin = match place {
            Some(place) => Origin::Project {
                source: mods[place].source.clone(),
                id: mods[place].id.clone(),
            },
            None => Origin::File {
                file: there.file.to_string(),
            },
        };
        let file = Wanted {
            sha512: remembered_sha512(&there.path)?,
            from: there.path,
            file: there.file,
            origin,
        };
        wanted.push((place.unwrap_or(mods.len()), file));
    }
    wanted.sort_by_cached_key(|(place, file)| (*place, file.file.key()));
    Ok(wanted.into_iter().map(|(_, file)| file).collect())
}

pub(super) fn mods_of(pack: &PackDir) -> Vec<InstalledMod> {
    match pack.manifest() {
        Ok(manifest) => manifest.map_or_else(Vec::new, |manifest| manifest.mods),
        Err(error) => {
            log::warn!(
                "Can't tell what the files of {:?} are: {error:#}",
                pack.name()
            );
            Vec::new()
        }
    }
}
