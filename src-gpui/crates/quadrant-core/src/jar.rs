//! Decides whether a file is a jar, by the rule the Quadrant API applies to an
//! upload (`src/quadrant_uploads/jar.rs` there, spelled out in its AGENTS.md).
//! The two must agree, or a file passes here and is refused after it was sent,
//! or a file the API would take is blocked here. Change both together.
//!
//! A jar starts with a local file header, has a central directory that parses
//! from end to end the way `java.util.zip.ZipFile` reads it, and names at
//! least one file that only a Java archive or a mod would hold. Entry counts,
//! compression methods, flags, extra fields and name encodings are not
//! checked, which is why this does not go through the `zip` crate. That crate
//! refuses archives Java opens.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const FILE_SIGNATURE: [u8; 4] = *b"PK\x03\x04";

const END_SIGNATURE: [u8; 4] = *b"PK\x05\x06";

const END_LEN: u64 = 22;

/// How far from the end of the file an end record may start. One with the
/// longest comment starts 22 + 65,535 bytes from the end, and Java's backward
/// scan in overlapping blocks reaches 79 bytes farther.
const END_SEARCH_LEN: u64 = 65_636;

const ZIP64_LOCATOR_SIGNATURE: [u8; 4] = *b"PK\x06\x07";

const ZIP64_LOCATOR_LEN: u64 = 20;

const ZIP64_END_SIGNATURE: [u8; 4] = *b"PK\x06\x06";

const ZIP64_END_LEN: u64 = 56;

const ENTRY_SIGNATURE: [u8; 4] = *b"PK\x01\x02";

const ENTRY_LEN: u64 = 46;

/// An entry with one of these names, in any ASCII letter case, makes a zip a
/// jar. So does any entry whose name ends in [`CLASS_SUFFIX`].
const MARKER_NAMES: [&str; 7] = [
    "META-INF/MANIFEST.MF",
    "fabric.mod.json",
    "quilt.mod.json",
    "META-INF/mods.toml",
    "META-INF/neoforge.mods.toml",
    "mcmod.info",
    "litemod.json",
];

const CLASS_SUFFIX: &[u8] = b".class";

fn u16_at(bytes: &[u8], at: usize) -> u64 {
    u64::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> u64 {
    u64::from(u32::from_le_bytes([
        bytes[at],
        bytes[at + 1],
        bytes[at + 2],
        bytes[at + 3],
    ]))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u32_at(bytes, at) | u32_at(bytes, at + 4) << 32
}

/// A file of known length, read at any offset.
struct Source<R> {
    reader: R,
    len: u64,
}

impl<R: Read + Seek> Source<R> {
    /// Fills `buf` from `offset`. Callers only ask for ranges inside the file.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.reader.seek(SeekFrom::Start(offset))?;
        self.reader.read_exact(buf)
    }

    /// Whether the file holds `signature` at `offset`.
    fn holds(&mut self, offset: u64, signature: [u8; 4]) -> io::Result<bool> {
        if offset.checked_add(4).is_none_or(|end| end > self.len) {
            return Ok(false);
        }
        let mut found = [0; 4];
        self.read_at(offset, &mut found)?;
        Ok(found == signature)
    }
}

/// What an end-of-central-directory record says, and where it is.
#[derive(Clone, Copy)]
struct End {
    position: u64,
    entries: u64,
    directory_len: u64,
    directory_offset: u64,
}

/// The end record Java would use. It scans back from the end of the file
/// through the last [`END_SEARCH_LEN`] bytes and takes the first record that
/// passes. A record whose comment runs exactly to the end of the file passes
/// as it is. One that leaves bytes over passes only if a directory entry
/// starts where its directory would begin and a local file header where its
/// first file would.
fn find_end<R: Read + Seek>(source: &mut Source<R>) -> io::Result<Option<End>> {
    if source.len < END_LEN {
        return Ok(None);
    }
    let window_start = source.len.saturating_sub(END_SEARCH_LEN);
    let mut window = vec![0; (source.len - window_start) as usize];
    source.read_at(window_start, &mut window)?;

    for at in (0..=window.len() - END_LEN as usize).rev() {
        if window[at..at + 4] != END_SIGNATURE {
            continue;
        }
        let end = End {
            position: window_start + at as u64,
            entries: u16_at(&window, at + 10),
            directory_len: u32_at(&window, at + 12),
            directory_offset: u32_at(&window, at + 16),
        };
        if end.position + END_LEN + u16_at(&window, at + 20) == source.len {
            return Ok(Some(end));
        }
        let Some(directory_start) = end.position.checked_sub(end.directory_len) else {
            continue;
        };
        let Some(first_file) = directory_start.checked_sub(end.directory_offset) else {
            continue;
        };
        if source.holds(directory_start, ENTRY_SIGNATURE)?
            && source.holds(first_file, FILE_SIGNATURE)?
        {
            return Ok(Some(end));
        }
    }
    Ok(None)
}

/// The position, directory length and directory offset from the zip64 end
/// record, if the file has one that Java would use. That takes a locator right
/// before the end record, a zip64 end record where the locator points, and in
/// it values that equal the end record's wherever the end record's field is
/// not all ones.
fn zip64_end<R: Read + Seek>(
    source: &mut Source<R>,
    end: End,
) -> io::Result<Option<(u64, u64, u64)>> {
    let Some(locator_at) = end.position.checked_sub(ZIP64_LOCATOR_LEN) else {
        return Ok(None);
    };
    let mut locator = [0; ZIP64_LOCATOR_LEN as usize];
    source.read_at(locator_at, &mut locator)?;
    if locator[..4] != ZIP64_LOCATOR_SIGNATURE {
        return Ok(None);
    }
    let record_at = u64_at(&locator, 8);
    let inside = record_at
        .checked_add(ZIP64_END_LEN)
        .is_some_and(|record_end| record_end <= source.len);
    if !inside {
        return Ok(None);
    }
    let mut record = [0; ZIP64_END_LEN as usize];
    source.read_at(record_at, &mut record)?;
    if record[..4] != ZIP64_END_SIGNATURE {
        return Ok(None);
    }
    let (entries, directory_len, directory_offset) = (
        u64_at(&record, 32),
        u64_at(&record, 40),
        u64_at(&record, 48),
    );
    let agrees = (directory_len == end.directory_len || end.directory_len == 0xFFFF_FFFF)
        && (directory_offset == end.directory_offset || end.directory_offset == 0xFFFF_FFFF)
        && (entries == end.entries || end.entries == 0xFFFF);
    Ok(agrees.then_some((record_at, directory_len, directory_offset)))
}

fn is_marker(name: &[u8]) -> bool {
    MARKER_NAMES
        .iter()
        .any(|marker| name.eq_ignore_ascii_case(marker.as_bytes()))
        || name
            .len()
            .checked_sub(CLASS_SUFFIX.len())
            .is_some_and(|start| name[start..].eq_ignore_ascii_case(CLASS_SUFFIX))
}

/// Whether `reader`, `len` bytes long, is a jar. An error is a failure to
/// read, never a verdict.
fn reads_as_jar<R: Read + Seek>(reader: R, len: u64) -> io::Result<bool> {
    let mut source = Source { reader, len };
    if !source.holds(0, FILE_SIGNATURE)? {
        return Ok(false);
    }
    let Some(end) = find_end(&mut source)? else {
        return Ok(false);
    };
    // The directory ends where the end record starts, or the zip64 end record
    // when one is used, and is as long as that record says. The offset field
    // only has to leave room for it.
    let (directory_end, directory_len, directory_offset) = match zip64_end(&mut source, end)? {
        Some(zip64) => zip64,
        None => (end.position, end.directory_len, end.directory_offset),
    };
    let Some(directory_start) = directory_end.checked_sub(directory_len) else {
        return Ok(false);
    };
    if directory_offset > directory_start {
        return Ok(false);
    }

    let mut has_marker = false;
    let mut header = [0; ENTRY_LEN as usize];
    let mut name = Vec::new();
    let mut position = directory_start;
    // The whole directory is walked even after a marker turns up, because a
    // directory that does not parse to its last byte is not a zip Java opens.
    while position < directory_end {
        if directory_end - position < ENTRY_LEN {
            return Ok(false);
        }
        source.read_at(position, &mut header)?;
        if header[..4] != ENTRY_SIGNATURE {
            return Ok(false);
        }
        let name_len = u16_at(&header, 28);
        let next = position + ENTRY_LEN + name_len + u16_at(&header, 30) + u16_at(&header, 32);
        if next > directory_end {
            return Ok(false);
        }
        name.resize(name_len as usize, 0);
        source.read_at(position + ENTRY_LEN, &mut name)?;
        has_marker |= is_marker(&name);
        position = next;
    }
    Ok(has_marker)
}

/// Whether the file at `path` is a jar. A file that can't be read is not one.
/// Only the first four bytes, the end of the file and the central directory
/// are read, not the entries.
pub(crate) fn is_jar(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let Ok(len) = file.metadata().map(|metadata| metadata.len()) else {
        return false;
    };
    reads_as_jar(io::BufReader::new(file), len).unwrap_or(false)
}

/// Whether `file_name` ends in `.jar`, in any case.
pub(crate) fn has_jar_extension(file_name: &str) -> bool {
    let bytes = file_name.as_bytes();
    bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".jar")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    fn zip_with(names: &[&str]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for name in names {
            zip.start_file(*name, options).unwrap();
            zip.write_all(b"content").unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn is_jar_bytes(bytes: &[u8]) -> bool {
        reads_as_jar(Cursor::new(bytes), bytes.len() as u64).unwrap()
    }

    /// Where the end record of a zip without a comment starts.
    fn end_of(zip: &[u8]) -> usize {
        zip.len() - END_LEN as usize
    }

    #[test]
    fn a_zip_is_a_jar_when_it_names_a_marker_file() {
        for marker in [
            "META-INF/MANIFEST.MF",
            "meta-inf/manifest.mf",
            "fabric.mod.json",
            "quilt.mod.json",
            "META-INF/mods.toml",
            "META-INF/neoforge.mods.toml",
            "mcmod.info",
            "litemod.json",
            "net/example/Mod.CLASS",
            ".class",
        ] {
            assert!(is_jar_bytes(&zip_with(&["readme.txt", marker])), "{marker}");
        }
        let unmarked = zip_with(&["readme.txt", "assets/icon.png", "Mod.class.txt"]);
        assert!(!is_jar_bytes(&unmarked));
    }

    #[test]
    fn a_file_that_is_not_a_whole_zip_is_not_a_jar() {
        let real = zip_with(&["META-INF/MANIFEST.MF", "a.class"]);
        assert!(!is_jar_bytes(&real[..real.len() - 30]));
        assert!(!is_jar_bytes(&real[..real.len() / 2]));
        let mut signature_only = FILE_SIGNATURE.to_vec();
        signature_only.extend([b'q'; 4096]);
        assert!(!is_jar_bytes(&signature_only));
        assert!(!is_jar_bytes(b""));
        assert!(!is_jar_bytes(b"PK"));
        // The API refuses a jar with anything before its first file.
        let mut prefixed = b"#!/bin/sh\n".to_vec();
        prefixed.extend(&real);
        assert!(!is_jar_bytes(&prefixed));
        // A directory that stops parsing before the end record.
        let mut broken = real.clone();
        let directory_start = end_of(&real) - u32_at(&real, end_of(&real) + 12) as usize;
        broken[directory_start] = b'Q';
        assert!(!is_jar_bytes(&broken));
    }

    /// The `zip` crate refuses each of these, Java and the API take them.
    #[test]
    fn archives_java_opens_are_jars_whatever_a_strict_reader_thinks() {
        let real = zip_with(&["META-INF/MANIFEST.MF", "a.class"]);
        let end = end_of(&real);

        let mut count_too_high = real.clone();
        count_too_high[end + 8..end + 12].copy_from_slice(&[9, 0, 9, 0]);
        assert!(is_jar_bytes(&count_too_high));

        let mut count_too_low = real.clone();
        count_too_low[end + 8..end + 12].copy_from_slice(&[0, 0, 0, 0]);
        assert!(is_jar_bytes(&count_too_low));

        let mut other_disk = real.clone();
        other_disk[end + 4..end + 8].copy_from_slice(&[1, 0, 2, 0]);
        assert!(is_jar_bytes(&other_disk));

        let mut bytes_after = real.clone();
        bytes_after.extend(vec![b'q'; 65_600]);
        assert!(is_jar_bytes(&bytes_after));
        let mut too_many_after = real.clone();
        too_many_after.extend(vec![b'q'; 65_700]);
        assert!(!is_jar_bytes(&too_many_after));

        // A name that is not UTF-8, in an entry that says it is.
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("ab.class", zip::write::SimpleFileOptions::default())
            .unwrap();
        let mut odd_name = zip.finish().unwrap().into_inner();
        let directory_start =
            end_of(&odd_name) - u32_at(&odd_name, end_of(&odd_name) + 12) as usize;
        odd_name[directory_start + 9] |= 0x08;
        odd_name[directory_start + 46] = 0xFF;
        odd_name[directory_start + 47] = 0xFE;
        assert!(is_jar_bytes(&odd_name));
    }

    /// Runs the API's own fixtures through this implementation. Write them
    /// with the API's `writes_the_cases_for_the_java_probe` test, then run
    /// `JAR_CASES_DIR=<dir> cargo test -p quadrant-core -- --ignored agrees_with_the_api`.
    /// A fixture ends in `.jar` when the API accepts it and in `.refused`
    /// when it does not.
    #[test]
    #[ignore = "needs the fixtures the API's tests write"]
    fn agrees_with_the_api_on_its_fixtures() {
        let dir = std::env::var("JAR_CASES_DIR").expect("set JAR_CASES_DIR");
        let mut checked = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let expected = match path.extension().and_then(|extension| extension.to_str()) {
                Some("jar") => true,
                Some("refused") => false,
                _ => continue,
            };
            assert_eq!(is_jar(&path), expected, "{}", path.display());
            checked += 1;
        }
        assert!(checked > 0, "no fixtures found");
    }
}
