//! Which jar of the mods folder a mod or a class is in.

use std::{
    fs::File,
    io::{BufReader, Cursor, Read, Seek},
    path::Path,
};

use zip::ZipArchive;

use super::metadata::{self, Named};

/// More mods than any pack has.
const MAX_JARS: usize = 3000;
const MAX_METADATA: u64 = 1024 * 1024;
/// How much of the jars in a jar is unpacked, in one and in all.
const MAX_BUNDLED: u64 = 32 * 1024 * 1024;
const MAX_BUNDLED_IN_ALL: u64 = 256 * 1024 * 1024;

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
    let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
    // One that is off has another ending, and the game passes over it too.
    let mut names: Vec<_> = names
        .filter(|name| name.to_ascii_lowercase().ends_with(".jar"))
        .collect();
    names.sort();
    names.truncate(MAX_JARS);

    let mut jars = Vec::new();
    for file in names {
        let mut jar = Jar {
            file,
            ..Jar::default()
        };
        if let Some(mut archive) = open(&mods.join(&jar.file)) {
            jar.mods = mods_in(&mut archive);
            jar.classes = classes_in(&archive, classes);
        }
        jars.push(jar);
    }
    let missing: Vec<_> = classes
        .iter()
        .filter(|class| !jars.iter().any(|jar| jar.has_class(class)))
        .cloned()
        .collect();
    let mut left = MAX_BUNDLED_IN_ALL;
    for jar in jars.iter_mut().filter(|_| !missing.is_empty()) {
        if let Some(mut archive) = open(&mods.join(&jar.file)) {
            look_into_bundled(jar, &mut archive, &missing, &mut left);
        }
    }
    jars
}

fn open(path: &Path) -> Option<ZipArchive<BufReader<File>>> {
    if !path.metadata().is_ok_and(|file| file.is_file()) {
        return None;
    }
    ZipArchive::new(BufReader::new(File::open(path).ok()?)).ok()
}

fn mods_in(archive: &mut ZipArchive<impl Read + Seek>) -> Vec<Named> {
    for file in metadata::FILES {
        let Ok(entry) = archive.by_name(file) else {
            continue;
        };
        let mut text = Vec::new();
        if entry.take(MAX_METADATA).read_to_end(&mut text).is_err() {
            continue;
        }
        let mods = metadata::read(file, &String::from_utf8_lossy(&text));
        if !mods.is_empty() {
            return mods;
        }
    }
    Vec::new()
}

fn classes_in(archive: &ZipArchive<impl Read + Seek>, classes: &[String]) -> Vec<String> {
    let has = |class: &&String| archive.index_for_name(class).is_some();
    classes.iter().filter(has).cloned().collect()
}

/// Looks one level deep, where Fabric's and Forge's libraries are.
fn look_into_bundled(
    jar: &mut Jar,
    archive: &mut ZipArchive<impl Read + Seek>,
    classes: &[String],
    left: &mut u64,
) {
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index(index) else {
            continue;
        };
        let is_bundled = entry
            .name()
            .is_ok_and(|name| name.starts_with("META-INF/") && name.ends_with(".jar"));
        let max = MAX_BUNDLED.min(*left);
        if !is_bundled || entry.size() > max {
            continue;
        }
        let mut bytes = Vec::new();
        if entry.take(max).read_to_end(&mut bytes).is_err() {
            continue;
        }
        *left -= bytes.len() as u64;
        if let Ok(mut bundled) = ZipArchive::new(Cursor::new(bytes)) {
            jar.classes.extend(classes_in(&bundled, classes));
            jar.bundled.extend(mods_in(&mut bundled));
        }
    }
}
