//! Which jar of the mods folder a mod or a class is in.

use std::{
    collections::HashSet,
    io::{Read, Seek},
    path::Path,
};

use crate::{
    archive::Archive,
    jar::{
        about::About,
        inner::{Budget, inner_jars},
    },
    models::ModLoader,
};

/// More mods than any pack has.
const MAX_JARS: usize = 3000;
/// How much of the jars in jars is looked into.
const MAX_BUNDLED: usize = 20_000;
const MAX_BUNDLED_BYTES: u64 = 256 * 1024 * 1024;

/// A mod as its jar names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Named {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
}

/// A jar of the mods folder that is loaded.
#[derive(Debug, Default)]
pub(super) struct Jar {
    /// Its name in the folder.
    pub file: String,
    /// The mods it is, the first one for the jar itself.
    pub mods: Vec<Named>,
    /// Those it brings along. They are only known where a class was looked for
    /// that no jar itself has.
    pub bundled: Vec<Named>,
    /// Those of the classes looked for that it has.
    classes: Vec<String>,
}

impl Jar {
    pub fn has_class(&self, file: &str) -> bool {
        self.classes.iter().any(|class| class == file)
    }

    pub fn is_mod(&self, id: &str) -> bool {
        self.name_of(id).is_some()
    }

    /// What the jar calls the mod `id`, which is the jar's own name for one it
    /// only brings along.
    pub fn name_of(&self, id: &str) -> Option<&str> {
        let is_it = |one: &&Named| one.id == id;
        if let Some(own) = self.mods.iter().find(is_it) {
            return Some(&own.name);
        }
        let bundled = self.bundled.iter().find(is_it)?;
        let own = self.mods.first();
        Some(own.map_or(&bundled.name, |own| &own.name))
    }
}

/// The jars in `mods`, and which of them have the files in `classes`. A jar
/// that can't be read is only known by its name.
pub(super) fn scan(mods: &Path, classes: &[String]) -> Vec<Jar> {
    let entries = std::fs::read_dir(mods).into_iter().flatten().flatten();
    let files = entries.filter(|entry| entry.path().is_file());
    let names = files.filter_map(|entry| entry.file_name().into_string().ok());
    // One that is off has another ending, and the game passes over it too.
    let mut names: Vec<_> = names
        .filter(|name| name.to_ascii_lowercase().ends_with(".jar"))
        .collect();
    names.sort();
    names.truncate(MAX_JARS);

    let wanted: HashSet<_> = classes.iter().map(String::as_str).collect();
    let mut jars = Vec::new();
    for file in names {
        let mut jar = Jar {
            file,
            ..Jar::default()
        };
        if let Ok(mut archive) = Archive::open(&mods.join(&jar.file)) {
            jar.mods = mods_in(&mut archive);
            jar.classes = classes_in(&archive, &wanted);
        }
        jars.push(jar);
    }
    let mut missing = wanted;
    missing.retain(|class| !jars.iter().any(|jar| jar.has_class(class)));
    let mut budget = Budget {
        jars: MAX_BUNDLED,
        bytes: MAX_BUNDLED_BYTES,
    };
    for jar in jars.iter_mut().filter(|_| !missing.is_empty()) {
        // One level deep is where Fabric's and Forge's libraries are.
        if let Ok(mut archive) = Archive::open(&mods.join(&jar.file)) {
            for mut bundled in inner_jars(&mut archive, &mut budget) {
                jar.classes.extend(classes_in(&bundled, &missing));
                jar.bundled.extend(mods_in(&mut bundled));
            }
        }
    }
    jars
}

fn mods_in(archive: &mut Archive<impl Read + Seek>) -> Vec<Named> {
    let about = About::read(archive, ModLoader::Unknown).unwrap_or_default();
    let own = about.mods.first().cloned();
    let provided = about.provides.into_iter().filter_map(|id| {
        let own = own.clone()?;
        Some((id, own.name().to_string(), own.version))
    });
    let mods = about.mods.iter();
    let mods = mods.map(|it| (it.id.clone(), it.name().to_string(), it.version.clone()));
    mods.chain(provided)
        .map(|(id, name, version)| Named { id, name, version })
        .collect()
}

fn classes_in(archive: &Archive<impl Read + Seek>, classes: &HashSet<&str>) -> Vec<String> {
    let files = archive.entries().iter().map(|entry| &entry.path);
    files
        .filter(|file| classes.contains(file.as_str()))
        .cloned()
        .collect()
}
