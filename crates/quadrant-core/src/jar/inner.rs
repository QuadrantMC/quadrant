//! The jars inside a jar. They come from strangers, so what is read of them is
//! bounded in every direction.

use std::io::{Cursor, Read, Seek};

use crate::archive::Archive;

const MAX_JAR: u64 = 32 * 1024 * 1024;

/// What may still be read of the jars inside others.
pub(crate) struct Budget {
    pub jars: usize,
    pub bytes: u64,
}

/// The jars inside one, which every loader keeps somewhere in `META-INF`.
pub(crate) fn inner_jars(
    archive: &mut Archive<impl Read + Seek>,
    budget: &mut Budget,
) -> Vec<Archive<Cursor<Vec<u8>>>> {
    let entries = archive.entries().iter().map(|entry| &entry.path);
    let mut names: Vec<_> = entries
        .filter(|name| name.starts_with("META-INF/") && name.ends_with(".jar"))
        .cloned()
        .collect();
    names.truncate(budget.jars);
    budget.jars -= names.len();
    names
        .iter()
        .filter_map(|name| {
            let contents = archive.read_up_to(name, MAX_JAR.min(budget.bytes)).ok()??;
            budget.bytes -= contents.len() as u64;
            Archive::of_bytes(contents).ok()
        })
        .collect()
}
