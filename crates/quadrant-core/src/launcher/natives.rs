//! The folder the game loads its own programs from. Versions before 1.19 need
//! theirs unpacked there, later ones unpack into it themselves.

use std::{
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use sha1::{Digest, Sha1};

use super::{
    files::{self, Check},
    library::NativesJar,
    paths::{self, untrusted},
    platform::{Arch, Platform},
    shared::Shared,
};
use crate::{Result, error::ErrorCode};

/// Unpacks `jars` for the version `id` and returns the folder they are in. The
/// folder's name follows from the jars, so one that is there is complete, and
/// only a full check unpacks it again.
pub async fn unpack(
    shared: &Shared,
    id: &str,
    platform: &Platform,
    jars: &[NativesJar],
    check: Check,
) -> Result<PathBuf> {
    let mut name = format!("{}-{}", paths::file_name(id)?, platform.arch.name());
    if !jars.is_empty() {
        let mut hasher = Sha1::new();
        for jar in jars {
            hasher.update(format!("{:?}{:?}", jar.file, jar.exclude));
        }
        name.push('-');
        name.push_str(&hex::encode(hasher.finalize())[..12]);
    }
    let folder = shared.natives().join(name);
    if folder.is_dir() && (check == Check::Quick || jars.is_empty()) {
        return Ok(folder);
    }
    let jars = jars.to_vec();
    tokio::task::spawn_blocking(move || {
        let parent = folder.parent().context("the natives need a folder")?;
        std::fs::create_dir_all(parent)?;
        let partial = PartialFolder::beside(&folder)?;
        for jar in &jars {
            unpack_jar(jar, &partial.0)
                .with_context(|| format!("couldn't unpack {}", jar.file.name))?;
        }
        partial.repair(&folder)?;
        Ok(folder)
    })
    .await?
}

/// Deletes what [`unpack`] made for the version `id`.
pub fn delete(shared: &Shared, id: &str) -> Result<()> {
    for entry in shared.natives().read_dir()? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let rest = name
            .strip_prefix(id)
            .and_then(|rest| rest.strip_prefix('-'));
        let arch = rest.and_then(|rest| rest.split('-').next());
        if arch.and_then(Arch::parse).is_some() {
            std::fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

fn unpack_jar(jar: &NativesJar, folder: &Path) -> Result<()> {
    let file = std::fs::File::open(&jar.file.job.path)?;
    let mut archive =
        zip::ZipArchive::new(std::io::BufReader::new(file)).context(ErrorCode::BadResponse)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).context(ErrorCode::BadResponse)?;
        let name = entry.name().context(ErrorCode::BadResponse)?.into_owned();
        let excluded = jar.exclude.iter().any(|start| name.starts_with(start));
        if entry.is_dir() || excluded {
            continue;
        }
        if entry.is_symlink() {
            return Err(untrusted(format!("{name:?} is a link")));
        }
        let path = folder.join(paths::relative(&name)?);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::File::create(path)?;
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let read = entry.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read])?;
        }
    }
    Ok(())
}

/// A folder that is being filled, removed unless it is finished.
pub(super) struct PartialFolder(pub PathBuf);

impl PartialFolder {
    pub fn beside(folder: &Path) -> Result<Self> {
        let partial = files::partial_path(folder);
        std::fs::create_dir(&partial)?;
        Ok(Self(partial))
    }

    /// Gives it its real name. Another one that was faster is as good.
    pub fn finish(self, folder: &Path) -> Result<()> {
        match std::fs::rename(&self.0, folder) {
            Err(_) if folder.is_dir() => Ok(()),
            result => Ok(result?),
        }
    }

    /// Gives it its real name, or replaces what is wrong in the folder that has
    /// it already. The rest of that stays as it is, since another instance's
    /// game may run with it.
    pub fn repair(self, folder: &Path) -> Result<()> {
        if folder.is_dir() {
            repair_folder(&self.0, folder)
        } else {
            self.finish(folder)
        }
    }
}

fn repair_folder(right: &Path, folder: &Path) -> Result<()> {
    for entry in std::fs::read_dir(right)? {
        let entry = entry?;
        let (from, to) = (entry.path(), folder.join(entry.file_name()));
        let kind = entry.file_type()?;
        let there = to.symlink_metadata().ok().map(|there| there.file_type());
        if kind.is_dir() && there.is_some_and(|there| there.is_dir()) {
            repair_folder(&from, &to)?;
            continue;
        }
        let same = if kind.is_symlink() {
            from.read_link().ok() == to.read_link().ok()
        } else {
            there.is_some_and(|there| there.is_file())
                && crate::fs::hash::<Sha1>(&from)? == crate::fs::hash::<Sha1>(&to)?
        };
        if same {
            continue;
        }
        if kind.is_dir() && there.is_some() {
            std::fs::remove_file(&to)?;
        } else if there.is_some_and(|there| there.is_dir()) {
            std::fs::remove_dir_all(&to)?;
        }
        std::fs::rename(&from, &to)
            .with_context(|| format!("couldn't replace {}", to.display()))?;
    }
    Ok(())
}

impl Drop for PartialFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::{
        files::{Expected, FileJob},
        library::LibraryFile,
        platform::{Arch, Os},
    };
    use tempfile::tempdir;

    fn jar(folder: &Path, files: &[&str]) -> NativesJar {
        let path = folder.join("natives.jar");
        let mut archive = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for file in files {
            archive
                .start_file(*file, zip::write::SimpleFileOptions::default())
                .unwrap();
            archive.write_all(file.as_bytes()).unwrap();
        }
        archive.finish().unwrap();
        NativesJar {
            file: LibraryFile {
                name: "org.lwjgl:lwjgl:2:natives-linux".parse().unwrap(),
                job: FileJob {
                    url: None,
                    path,
                    size: None,
                    expected: Expected::Sidecar,
                    executable: false,
                },
            },
            exclude: vec!["META-INF/".to_string()],
        }
    }

    fn linux() -> Platform {
        Platform {
            os: Os::Linux,
            arch: Arch::X64,
            os_version: String::new(),
        }
    }

    #[tokio::test]
    async fn natives_are_unpacked_once_without_what_is_excluded() {
        let dir = tempdir().unwrap();
        let shared = Shared::new(dir.path());
        let jar = jar(dir.path(), &["liblwjgl.so", "META-INF/MANIFEST.MF"]);
        let unpack = async |check| {
            unpack(&shared, "1.8.9", &linux(), &[jar.clone()], check)
                .await
                .unwrap()
        };
        let folder = unpack(Check::Quick).await;
        assert_eq!(
            std::fs::read(folder.join("liblwjgl.so")).unwrap(),
            b"liblwjgl.so"
        );
        assert!(!folder.join("META-INF").exists());

        std::fs::write(folder.join("liblwjgl.so"), "kept").unwrap();
        assert_eq!(unpack(Check::Quick).await, folder);
        assert_eq!(std::fs::read(folder.join("liblwjgl.so")).unwrap(), b"kept");
        assert_eq!(unpack(Check::Full).await, folder);
        assert_eq!(
            std::fs::read(folder.join("liblwjgl.so")).unwrap(),
            b"liblwjgl.so"
        );
        assert_eq!(std::fs::read_dir(shared.natives()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn a_jar_can_not_write_outside_its_folder() {
        let dir = tempdir().unwrap();
        let shared = Shared::new(dir.path());
        let jar = jar(dir.path(), &["../../evil.so"]);
        let unpacked = unpack(&shared, "1.8.9", &linux(), &[jar], Check::Quick).await;
        assert!(unpacked.is_err());
        assert_eq!(std::fs::read_dir(shared.natives()).unwrap().count(), 0);
        assert!(!dir.path().join("evil.so").exists());
    }
}
