use std::{
    fs::File,
    io::{Read, Write as _},
    path::{Path, PathBuf},
};

use anyhow::anyhow;
use zip::{CompressionMethod, System, ZipWriter, write::SimpleFileOptions};

use crate::Result;
use crate::give_up::GiveUp;

/// An archive that is written beside its destination and takes that name once
/// it is whole. The same files in the same order make the same bytes on every
/// system: it has no dates and nothing of this computer in it.
pub(crate) struct ArchiveWriter {
    zip: Option<ZipWriter<File>>,
    partial: PathBuf,
    destination: PathBuf,
}

impl ArchiveWriter {
    pub fn create(destination: &Path) -> Result<Self> {
        let mut name = destination
            .file_name()
            .ok_or_else(|| anyhow!("Invalid export destination"))?
            .to_os_string();
        name.push(".part");
        let partial = destination.with_file_name(name);
        Ok(Self {
            zip: Some(ZipWriter::new(File::create(&partial)?)),
            partial,
            destination: destination.to_path_buf(),
        })
    }

    /// Adds the file `name`, with slashes between its folders.
    pub fn add(&mut self, name: &str, contents: impl Read, give_up: &GiveUp) -> Result<()> {
        self.add_as(name, 0o644, contents, give_up)
    }

    /// [`Self::add`] for what Unix is to run.
    #[cfg(feature = "launcher")]
    pub fn add_program(&mut self, name: &str, contents: impl Read, give_up: &GiveUp) -> Result<()> {
        self.add_as(name, 0o755, contents, give_up)
    }

    fn add_as(
        &mut self,
        name: &str,
        mode: u32,
        mut contents: impl Read,
        give_up: &GiveUp,
    ) -> Result<()> {
        // Jars and zips are compressed already.
        let extension = name.rsplit('.').next().unwrap_or_default();
        let is_packed = ["jar", "zip"]
            .iter()
            .any(|packed| extension.eq_ignore_ascii_case(packed));
        let method = if is_packed {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        let options = SimpleFileOptions::default()
            .compression_method(method)
            .last_modified_time(zip::DateTime::default())
            .system(System::Unix)
            .unix_permissions(mode)
            .large_file(true);
        let zip = self.zip.as_mut().expect("it is not finished");
        zip.start_file(name, options)?;
        let mut buffer = vec![0; 64 * 1024];
        loop {
            give_up.check()?;
            let read = contents.read(&mut buffer)?;
            if read == 0 {
                return Ok(());
            }
            zip.write_all(&buffer[..read])?;
        }
    }

    pub fn finish(mut self) -> Result<()> {
        let zip = self.zip.take().expect("it is not finished");
        zip.finish()?.sync_all()?;
        std::fs::rename(&self.partial, &self.destination)?;
        Ok(())
    }
}

impl Drop for ArchiveWriter {
    fn drop(&mut self) {
        // Windows doesn't delete an open file.
        self.zip = None;
        let _ = std::fs::remove_file(&self.partial);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::Archive;

    #[test]
    fn the_same_files_make_the_same_archive_which_anybody_can_read() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str| {
            let path = dir.path().join(name);
            let mut archive = ArchiveWriter::create(&path).unwrap();
            let give_up = GiveUp::default();
            archive.add("manifest.json", &b"{}"[..], &give_up).unwrap();
            archive
                .add("overrides/mods/a.jar", &b"jar"[..], &give_up)
                .unwrap();
            archive.finish().unwrap();
            std::fs::read(path).unwrap()
        };
        assert_eq!(write("one.zip"), write("two.zip"));

        let file = File::open(dir.path().join("one.zip")).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        for index in 0..2 {
            let entry = zip.by_index(index).unwrap();
            assert_eq!(entry.unix_mode().map(|mode| mode & 0o777), Some(0o644));
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn an_archive_that_is_given_up_leaves_what_was_there() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.zip");
        std::fs::write(&path, "an older export").unwrap();
        let give_up = GiveUp::default();
        let mut archive = ArchiveWriter::create(&path).unwrap();
        archive.add("a.txt", &b"a"[..], &give_up).unwrap();
        give_up.now();
        assert!(archive.add("b.txt", &b"b"[..], &give_up).is_err());
        drop(archive);
        assert_eq!(std::fs::read(&path).unwrap(), b"an older export");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(Archive::open(&path).is_err());
    }
}
