//! What of a modpack a plan goes by, to tell whether it still is that modpack.

use crate::{
    Result,
    models::{InstalledModpack, ModLoader},
    modpacks::{items::PackItem, jars::unlisted},
    on_off::entry_file,
    pack_dir::{PackDir, files::pack_files},
    rules::Rules,
};

/// What a new name or icon of a mod doesn't change.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct AsPlanned {
    version: String,
    loader: ModLoader,
    entries: Vec<Entry>,
    /// The files that no entry names, and whether they are on.
    files: Vec<(String, bool)>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Entry {
    item: PackItem,
    url: String,
    /// `None` without its file.
    is_on: Option<bool>,
    rules: Rules,
}

impl AsPlanned {
    pub fn read(pack: &PackDir, manifest: &InstalledModpack) -> Result<Self> {
        let (folder, rules) = (pack.path(), pack.rules());
        let mods = manifest.mods.iter();
        let files = unlisted(&folder, pack_files(&folder)?, &manifest.mods).into_iter();
        let mut files: Vec<_> = files.map(|it| (it.file.to_string(), it.is_on)).collect();
        files.sort();
        Ok(Self {
            version: manifest.version.clone(),
            loader: manifest.mod_loader,
            entries: mods
                .map(|entry| Entry {
                    item: PackItem::of(entry),
                    url: entry.download_url.clone(),
                    is_on: entry_file(&folder, entry).map(|file| file.is_on),
                    rules: rules.of(&entry.source, &entry.id),
                })
                .collect(),
            files,
        })
    }

    pub fn entry(&self, item: &PackItem) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.item == *item)
    }
}
