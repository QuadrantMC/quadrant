//! Zip archives that nobody vouches for: what someone dropped on the app, or a
//! modpack from a provider. A name in one is looked at before anything is
//! written under it, links in one are never made, and what comes out is counted
//! while it comes, whatever the archive says of its sizes.

mod write;

use std::{
    fs::File,
    io::{BufReader, Cursor, Read, Seek, Write as _},
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{Context as _, anyhow};
use serde::de::DeserializeOwned;

use crate::{
    Result,
    error::ErrorCode,
    fs::{Hasher, copy_hashing, is_portable_file_name, is_single_path_component},
    give_up::GiveUp,
};

pub(crate) use write::ArchiveWriter;

/// The most entries that are looked at. The largest modpacks have some 20,000.
const MAX_ENTRIES: usize = 200_000;
/// The most that a text in an archive may have which is read as a whole.
pub(crate) const MAX_TEXT: u64 = 16 * 1024 * 1024;
/// How much larger than the archive its contents may be. Worlds and settings
/// get about ten times as small, and only an archive made to fill a disk
/// comes near this.
const MAX_GROWTH: u64 = 100;
const ALWAYS_ALLOWED: u64 = 512 * 1024 * 1024;
const NEVER_MORE_THAN: u64 = 64 * 1024 * 1024 * 1024;

/// A file in an archive.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    index: usize,
    /// With slashes between the folders, whatever the archive has there.
    pub path: String,
    /// In bytes, as the archive says.
    pub size: u64,
}

pub(crate) struct Archive<R = BufReader<File>> {
    zip: zip::ZipArchive<R>,
    entries: Vec<Entry>,
    /// How much may still come out.
    left: u64,
    whose: Whose,
}

/// Whose archive it is, and so what it can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// Made for every system by anybody.
    Anybodys,
    /// A backup, which has to come out as it went in.
    #[cfg(feature = "launcher")]
    Backup,
}

impl Archive {
    /// Fails with [`ErrorCode::ArchiveUnreadable`] for a file that is no zip
    /// archive.
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self::open_seen(path)?.0)
    }

    /// [`Self::open`] for a file that is opened again after somebody was asked
    /// about it.
    pub fn open_seen(path: &Path) -> Result<(Self, SeenFile)> {
        let file = File::open(path)?;
        let about = file.metadata()?;
        let seen = SeenFile {
            path: path.to_path_buf(),
            length: about.len(),
            modified: about.modified().ok(),
        };
        Ok((Self::new(BufReader::new(file), seen.length)?, seen))
    }

    /// [`Self::open`] for a backup of a world, which is as large as the world
    /// was. Only what it says of its size limits what comes out, so look for the
    /// room first. And every name has to be one that this system can have.
    #[cfg(feature = "launcher")]
    pub fn open_backup(path: &Path) -> Result<Self> {
        let mut archive = Self::read_names(BufReader::new(File::open(path)?), Whose::Backup)?;
        let sizes = archive.entries.iter().map(|entry| entry.size);
        archive.left = sizes.fold(0, u64::saturating_add);
        Ok(archive)
    }
}

/// An archive as it was when it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeenFile {
    path: PathBuf,
    length: u64,
    modified: Option<SystemTime>,
}

impl SeenFile {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Fails with [`ErrorCode::LocalFileChanged`] if it isn't what it was.
    pub fn open(&self) -> Result<Archive> {
        let (archive, now) = Archive::open_seen(&self.path)?;
        if now != *self {
            return Err(ErrorCode::LocalFileChanged.into());
        }
        Ok(archive)
    }
}

impl Archive<Cursor<Vec<u8>>> {
    /// An archive that was in another one.
    pub fn of_bytes(bytes: Vec<u8>) -> Result<Self> {
        let length = bytes.len() as u64;
        Self::new(Cursor::new(bytes), length)
    }
}

impl<R: Read + Seek> Archive<R> {
    fn new(from: R, length: u64) -> Result<Self> {
        let mut archive = Self::read_names(from, Whose::Anybodys)?;
        let allowed = length.saturating_mul(MAX_GROWTH).max(ALWAYS_ALLOWED);
        archive.left = allowed.min(NEVER_MORE_THAN);
        Ok(archive)
    }

    /// One that nothing may come out of yet.
    fn read_names(from: R, whose: Whose) -> Result<Self> {
        let zip = zip::ZipArchive::new(from).context(ErrorCode::ArchiveUnreadable)?;
        if whose == Whose::Anybodys && zip.len() > MAX_ENTRIES {
            return Err(ErrorCode::ArchiveTooLarge.into());
        }
        let mut entries = Vec::new();
        for index in 0..zip.len() {
            // A name that can't be read can't be asked for either.
            let Ok(entry) = zip.by_index_data(index) else {
                continue;
            };
            let Ok(name) = entry.name() else { continue };
            if entry.is_dir() || entry.is_symlink() {
                continue;
            }
            let path = match whose.keeps_backslashes(&name) {
                true => name.to_string(),
                false => name.replace('\\', "/"),
            };
            if path.ends_with('/') {
                continue;
            }
            entries.push(Entry {
                index,
                path: path.trim_start_matches("./").to_string(),
                size: entry.size(),
            });
        }
        Ok(Self {
            zip,
            entries,
            left: 0,
            whose,
        })
    }

    /// What the archive says of itself.
    #[cfg(feature = "launcher")]
    pub fn comment(&self) -> &[u8] {
        self.zip.comment()
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn has(&self, path: &str) -> bool {
        self.entries.iter().any(|entry| entry.path == path)
    }

    /// The contents of the file `path`, or `None` when there is none. It may
    /// have [`MAX_TEXT`] at most.
    pub fn read(&mut self, path: &str) -> Result<Option<Vec<u8>>> {
        self.read_up_to(path, MAX_TEXT)
    }

    /// [`Self::read`] for a file that may have `max` bytes at most.
    pub fn read_up_to(&mut self, path: &str, max: u64) -> Result<Option<Vec<u8>>> {
        let Some(index) = self
            .entries
            .iter()
            .find(|entry| entry.path == path)
            .map(|entry| entry.index)
        else {
            return Ok(None);
        };
        let entry = self
            .zip
            .by_index(index)
            .context(ErrorCode::ArchiveUnreadable)?;
        let mut contents = Vec::new();
        entry
            .take(max + 1)
            .read_to_end(&mut contents)
            .context(ErrorCode::ArchiveUnreadable)?;
        if contents.len() as u64 > max {
            return Err(ErrorCode::ArchiveTooLarge.into());
        }
        Ok(Some(contents))
    }

    /// The JSON in the file `path`, which has to be there.
    pub fn read_json<T: DeserializeOwned>(&mut self, path: &str) -> Result<T> {
        let text = self.read(path)?.ok_or(ErrorCode::ArchiveUnreadable)?;
        serde_json::from_slice(&text)
            .with_context(|| format!("{path} can't be read"))
            .context(ErrorCode::ArchiveUnreadable)
    }

    pub fn sha512(&mut self, entry: &Entry) -> Result<String> {
        let from = self
            .zip
            .by_index(entry.index)
            .context(ErrorCode::ArchiveUnreadable)?;
        // It can hold more than it says.
        let hashes = copy_hashing::<Hasher>(&mut from.take(entry.size), &mut std::io::sink())
            .context(ErrorCode::ArchiveUnreadable)?;
        Ok(hashes.sha512)
    }

    /// Writes the file `entry` to `to`, whose folder has to be there. What is
    /// at `to` is replaced.
    pub fn extract(&mut self, entry: &Entry, to: &Path, give_up: &GiveUp) -> Result<()> {
        let mut from = self
            .zip
            .by_index(entry.index)
            .context(ErrorCode::ArchiveUnreadable)?;
        let mut file = File::create(to)?;
        let mut buffer = vec![0; 64 * 1024];
        loop {
            give_up.check()?;
            let read = from
                .read(&mut buffer)
                .context(ErrorCode::ArchiveUnreadable)?;
            if read == 0 {
                break;
            }
            self.left = self
                .left
                .checked_sub(read as u64)
                .ok_or(ErrorCode::ArchiveTooLarge)?;
            file.write_all(&buffer[..read])?;
        }
        Ok(())
    }

    /// Writes every file that `place` gives a path for to that path in `to`,
    /// and returns how many it wrote. One whose name some system can't have is
    /// left out, but not of a backup. One that leads out of `to` fails it all with
    /// [`ErrorCode::UnsafeArchive`], since nobody makes such a file by
    /// accident.
    pub fn unpack(
        &mut self,
        to: &Path,
        place: impl Fn(&str) -> Option<String>,
        give_up: &GiveUp,
    ) -> Result<usize> {
        let mut files = Vec::new();
        for entry in &self.entries {
            let Some(path) = place(&entry.path) else {
                continue;
            };
            match self.whose.place(&path)? {
                Some(path) => files.push((entry.clone(), path)),
                None => log::warn!("Leaving out {path:?}, which not every system can have"),
            }
        }
        let sizes = files.iter().map(|(entry, _)| entry.size);
        if sizes.fold(0, u64::saturating_add) > self.left {
            return Err(ErrorCode::ArchiveTooLarge.into());
        }
        let _writing = give_up.writing()?;
        for (entry, path) in &files {
            let path = to.join(path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            self.extract(entry, &path, give_up)?;
        }
        Ok(files.len())
    }
}

impl Whose {
    /// Whether the backslashes of `name` are part of it. Whoever puts slashes
    /// between the folders has them for nothing else.
    fn keeps_backslashes(self, name: &str) -> bool {
        self != Self::Anybodys && cfg!(unix) && name.contains('/')
    }

    /// Where `path` goes in a folder. See [`relative`].
    fn place(self, path: &str) -> Result<Option<PathBuf>> {
        if self == Self::Anybodys {
            return relative(path);
        }
        if cfg!(not(unix)) {
            let place = relative(path)?;
            return place.map(Some).ok_or_else(|| {
                anyhow!("{path:?} can't be written here").context(ErrorCode::BackupNames)
            });
        }
        if !path.split('/').all(is_single_path_component) {
            return Err(unsafe_path(path));
        }
        Ok(Some(path.into()))
    }
}

fn unsafe_path(path: &str) -> anyhow::Error {
    anyhow!("the path {path:?} is not allowed").context(ErrorCode::UnsafeArchive)
}

/// `path` as one that can be joined to a folder, or `None` if it stays in there
/// but has a name that some system can't have. Fails if it doesn't stay.
pub(crate) fn relative(path: &str) -> Result<Option<PathBuf>> {
    let parts: Vec<_> = path.split('/').collect();
    let leaves = |part: &&str| {
        let is_drive = part.len() == 2 && part.ends_with(':');
        part.is_empty() || matches!(*part, "." | "..") || is_drive || part.contains('\\')
    };
    if parts.iter().any(leaves) {
        return Err(unsafe_path(path));
    }
    Ok(parts
        .iter()
        .all(|part| is_portable_file_name(part))
        .then(|| parts.iter().collect()))
}

/// Unpacks a Prism instance somebody zipped into the empty folder `to`, and
/// returns the folder in there that has its `instance.cfg`: Prism puts it at
/// the root, and other tools the instance's folder around it.
#[cfg(feature = "launcher")]
pub(crate) fn unpack_prism_instance(zip: &Path, to: &Path, give_up: &GiveUp) -> Result<PathBuf> {
    const FILE: &str = "instance.cfg";
    let mut archive = Archive::open(zip)?;
    let within = archive
        .entries()
        .iter()
        .filter_map(|entry| entry.path.strip_suffix(FILE))
        .filter(|folder| folder.is_empty() || folder.find('/') == Some(folder.len() - 1))
        .min_by_key(|folder| folder.len())
        .ok_or(ErrorCode::ArchiveUnreadable)?
        .to_string();
    let folder = to.join("instance");
    let place = |path: &str| path.strip_prefix(&within).map(ToString::to_string);
    archive.unpack(&folder, place, give_up)?;
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::zip_of;

    fn archive(files: &[(&str, &[u8])]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.zip");
        std::fs::write(&path, zip_of(files)).unwrap();
        (dir, path)
    }

    fn code(error: &anyhow::Error) -> Option<&ErrorCode> {
        error.downcast_ref()
    }

    #[test]
    fn a_file_that_leads_out_of_the_folder_stops_it_all() {
        for name in [
            "../evil.txt",
            "a/../../evil.txt",
            "/evil.txt",
            "C:/evil.txt",
            "..\\evil.txt",
            "a//evil.txt",
        ] {
            let (dir, path) = archive(&[("good.txt", b"good"), (name, b"evil")]);
            let to = dir.path().join("to");
            let error = Archive::open(&path)
                .unwrap()
                .unpack(&to, |path| Some(path.to_string()), &GiveUp::default())
                .unwrap_err();
            assert_eq!(code(&error), Some(&ErrorCode::UnsafeArchive), "{name}");
            assert!(!to.exists(), "nothing is written for {name}");
            assert!(!dir.path().join("evil.txt").exists());
        }
    }

    #[test]
    fn a_name_that_windows_cant_have_is_left_out() {
        let (dir, path) = archive(&[("a/good.txt", b"good"), ("a/NUL.txt", b""), ("b?.txt", b"")]);
        let to = dir.path().join("to");
        let written = Archive::open(&path)
            .unwrap()
            .unpack(&to, |path| Some(path.to_string()), &GiveUp::default())
            .unwrap();
        assert_eq!(written, 1);
        assert_eq!(
            std::fs::read(to.join("a").join("good.txt")).unwrap(),
            b"good"
        );
        assert_eq!(std::fs::read_dir(to.join("a")).unwrap().count(), 1);
    }

    #[test]
    fn links_are_not_made() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.add_symlink("out", "/etc", options).unwrap();
        zip.start_file("file.txt", options).unwrap();
        zip.finish().unwrap();

        let archive = Archive::open(&path).unwrap();
        let paths: Vec<_> = archive.entries().iter().map(|entry| &entry.path).collect();
        assert_eq!(paths, ["file.txt"]);
    }

    #[test]
    fn what_comes_out_is_counted() {
        let (dir, path) = archive(&[("a.txt", &[b'q'; 4096]), ("b.txt", &[b'q'; 4096])]);
        let mut archive = Archive::open(&path).unwrap();
        archive.left = 6000;
        let error = archive
            .unpack(
                dir.path(),
                |path| Some(path.to_string()),
                &GiveUp::default(),
            )
            .unwrap_err();
        assert_eq!(code(&error), Some(&ErrorCode::ArchiveTooLarge));
        // Whatever the archive says.
        let entries = archive.entries().to_vec();
        let mut extract = |entry| archive.extract(entry, &dir.path().join("a"), &GiveUp::default());
        extract(&entries[0]).unwrap();
        assert!(extract(&entries[1]).is_err());

        let give_up = GiveUp::default();
        drop(give_up.when_dropped());
        let mut archive = Archive::open(&path).unwrap();
        let place = |path: &str| Some(path.to_string());
        assert!(archive.unpack(dir.path(), place, &give_up).is_err());
    }

    #[cfg(feature = "launcher")]
    #[test]
    fn a_zipped_prism_instance_is_found_one_folder_down_too() {
        for within in ["", "Survival/"] {
            let name = |name: &str| format!("{within}{name}");
            let (dir, path) = archive(&[
                (&name("instance.cfg"), b"name=Survival"),
                (&name("minecraft/options.txt"), b"fov:1"),
                ("other/deep/instance.cfg", b""),
            ]);
            let folder =
                unpack_prism_instance(&path, &dir.path().join("to"), &GiveUp::default()).unwrap();
            assert_eq!(
                std::fs::read(folder.join("instance.cfg")).unwrap(),
                b"name=Survival"
            );
            assert!(folder.join("minecraft").join("options.txt").is_file());
        }
        let (dir, path) = archive(&[("a.txt", b"")]);
        assert!(unpack_prism_instance(&path, dir.path(), &GiveUp::default()).is_err());
    }
}
