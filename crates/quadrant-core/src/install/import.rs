//! A modpack from the file that
//! [`export_modpack_to`](crate::modpacks::export::export_modpack_to) writes.
//!
//! Anybody can have made the file. So whatever Quadrant would never put into
//! one refuses all of it, what it says of its own size isn't believed, and it
//! never replaces a pack.

use std::{
    collections::HashSet,
    fs::File,
    io::{BufReader, ErrorKind, Read as _, Write},
    path::Path,
};

use anyhow::Context as _;
use uuid::Uuid;
use zip::ZipArchive;

use super::modpack::folders::StagingDir;
use crate::{
    Result,
    download::download_file_name,
    error::ErrorCode,
    fs::{Digests as _, Hasher, is_portable_file_name},
    jar::has_jar_extension,
    models::{InstalledModpack, ModSource, modpack_path},
    modpacks::{FREE_MODPACK, export::is_exported_file},
    pack_dir::{
        IMPORTING, MANIFEST, PackDir, lock_packs, parse_manifest, validate_new_modpack_name,
    },
};

const MAX_FILES: usize = 5_000;
const MAX_MANIFEST: u64 = 1024 * 1024;
/// Of all files together, unpacked.
const MAX_SIZE: u64 = 8 * 1024 * 1024 * 1024;

/// What there is to know of a file before it is imported.
#[derive(Debug, Clone)]
pub struct PackedModpack {
    /// With the name it was exported under.
    pub manifest: InstalledModpack,
    /// How many of its jars aren't what the manifest lists: nothing names
    /// them, or they are other files than those that were installed.
    pub unlisted: usize,
    /// In bytes, unpacked.
    pub size: u64,
}

/// Reads all of the file, so this can take a while.
pub fn read_export(archive: &Path) -> Result<PackedModpack> {
    let mut packed = Packed::open(archive)?;
    let mut manifest = Vec::new();
    let mut jars = Vec::new();
    for index in 0..packed.names.len() {
        let name = packed.names[index].clone();
        if name == MANIFEST {
            packed.unpack(index, &mut manifest)?;
        } else if has_jar_extension(&name) {
            let mut hasher = Hasher::default();
            packed.unpack(index, &mut hasher)?;
            jars.push((name, hasher.finish().sha512));
        } else {
            packed.unpack(index, &mut std::io::sink())?;
        }
    }
    let manifest = parse_manifest(&manifest, &archive.to_string_lossy())
        .context(ErrorCode::NotAModpackFile)?;
    jars.retain(|(name, sha512)| !is_listed(&manifest, name, sha512));
    Ok(PackedModpack {
        manifest,
        unlisted: jars.len(),
        size: MAX_SIZE - packed.left,
    })
}

fn is_listed(manifest: &InstalledModpack, jar: &str, sha512: &str) -> bool {
    manifest.mods.iter().any(|entry| {
        // An uploaded file is named by its hash.
        let known = match entry.source {
            ModSource::Quadrant => Some(&entry.id),
            _ => entry.sha512.as_ref(),
        };
        download_file_name(&entry.download_url).as_deref() == Some(jar)
            && known.is_none_or(|known| known.eq_ignore_ascii_case(sha512))
    })
}

/// Makes the file a new modpack `name`. This can take a while.
pub fn import_modpack(mc_folder: &Path, archive: &Path, name: &str) -> Result<()> {
    log::info!("Importing \"{name}\" from {}", archive.display());
    check_name(mc_folder, name)?;
    let mut packed = Packed::open(archive)?;
    let partial = PackDir::at(
        mc_folder,
        &format!("{IMPORTING}{}", Uuid::new_v4().simple()),
    );
    std::fs::create_dir_all(mc_folder.join("modpacks"))?;
    std::fs::create_dir(partial.path())?;
    let staging = StagingDir(partial.path());
    for index in 0..packed.names.len() {
        let mut file = File::create_new(staging.0.join(&packed.names[index])).map_err(|error| {
            match error.kind() {
                // The file system takes two of the names for the same.
                ErrorKind::AlreadyExists => refused("a name is in it twice"),
                _ => error.into(),
            }
        })?;
        packed.unpack(index, &mut file)?;
    }
    partial.manifest().context(ErrorCode::NotAModpackFile)?;

    let _lock = lock_packs(mc_folder)?;
    check_name(mc_folder, name)?;
    // The manifest gets the name when it is next written, as after a rename.
    std::fs::rename(&staging.0, modpack_path(mc_folder, name))?;
    Ok(())
}

/// Whether a new pack can be called `name`.
fn check_name(mc_folder: &Path, name: &str) -> Result<()> {
    validate_new_modpack_name(name)?;
    // The scratch pack, which is in no list and made anew by "Stop using".
    if name.eq_ignore_ascii_case(FREE_MODPACK) || name.starts_with(IMPORTING) {
        return Err(ErrorCode::InvalidModpackName.into());
    }
    let folder = modpack_path(mc_folder, name);
    if folder.try_exists()? || folder.is_symlink() {
        return Err(ErrorCode::ModpackExists.into());
    }
    Ok(())
}

fn refused(why: &str) -> anyhow::Error {
    anyhow::anyhow!("{why}").context(ErrorCode::NotAModpackFile)
}

/// An archive that has only what an export can have.
struct Packed {
    archive: ZipArchive<BufReader<File>>,
    names: Vec<String>,
    /// How many bytes may still come out of it.
    left: u64,
}

impl Packed {
    fn open(path: &Path) -> Result<Self> {
        let file = BufReader::new(File::open(path)?);
        let mut archive = ZipArchive::new(file).context(ErrorCode::NotAModpackFile)?;
        if archive.len() > MAX_FILES || archive.has_duplicate_names() {
            return Err(refused("too many files, or two of one name"));
        }
        let mut names = Vec::new();
        let mut seen = HashSet::new();
        for index in 0..archive.len() {
            let entry = archive
                .by_index_raw(index)
                .context(ErrorCode::NotAModpackFile)?;
            let name = entry.name().context(ErrorCode::NotAModpackFile)?;
            let is_exported =
                entry.is_file() && is_portable_file_name(&name) && is_exported_file(&name);
            // Some systems take `A` and `a` for the same.
            if !is_exported || !seen.insert(name.to_lowercase()) {
                return Err(refused(&format!("{name:?} can't be in an export")));
            }
            names.push(name.into_owned());
        }
        if !names.iter().any(|name| name == MANIFEST) {
            return Err(refused("no modConfigV2.json"));
        }
        Ok(Self {
            archive,
            names,
            left: MAX_SIZE,
        })
    }

    fn unpack(&mut self, index: usize, to: &mut impl Write) -> Result<()> {
        let mut entry = self
            .archive
            .by_index(index)
            .context(ErrorCode::NotAModpackFile)?;
        let mut most = match self.names[index].as_str() {
            MANIFEST => MAX_MANIFEST,
            _ => MAX_SIZE,
        };
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let read = entry
                .read(&mut buffer)
                .context(ErrorCode::NotAModpackFile)?;
            if read == 0 {
                return Ok(());
            }
            let bytes = read as u64;
            if bytes > most.min(self.left) {
                return Err(refused("too large"));
            }
            most -= bytes;
            self.left -= bytes;
            to.write_all(&buffer[..read])?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fs::sha512_hex,
        modpacks::{export::export_modpack_to, get_modpack, summarize_modpacks},
        test_support::{
            CollectingEvents, hashed, incoming, online_mod, seed_pack, setup_mc_folder,
        },
    };
    use std::path::PathBuf;
    use zip::{CompressionMethod, write::SimpleFileOptions};

    const MOD: &str = "https://cdn.modrinth.com/data/a/versions/1/a.jar";

    fn manifest() -> String {
        serde_json::to_string(&incoming(Vec::new())).unwrap()
    }

    /// An archive of these files, a manifest among them unless they have one.
    fn archive(dir: &Path, files: &[(&str, &[u8])]) -> PathBuf {
        let path = dir.join("made.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let manifest = manifest();
        let has_one = files.iter().any(|(name, _)| *name == MANIFEST);
        let own = (!has_one).then_some((MANIFEST, manifest.as_bytes()));
        for (name, contents) in own.iter().chain(files) {
            match name.strip_suffix("->") {
                Some(link) => zip.add_symlink(link, "/etc", options).unwrap(),
                None if name.ends_with('/') => zip.add_directory(*name, options).unwrap(),
                None => {
                    zip.start_file(*name, options).unwrap();
                    zip.write_all(contents).unwrap();
                }
            }
        }
        zip.finish().unwrap();
        path
    }

    fn code(error: anyhow::Error) -> ErrorCode {
        *crate::error::user_facing(error).downcast_ref().unwrap()
    }

    /// What is in the folder of the modpacks, without the lock.
    fn folders(mc_folder: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(mc_folder.join("modpacks")).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.filter(|name| name != ".modpacks.lock").collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn an_exported_modpack_is_imported_again() {
        let (dir, mc_folder) = setup_mc_folder();
        let other = MOD.replace("a.jar", "b.jar");
        let mods = vec![
            hashed(online_mod("a", MOD.to_string()), b"listed"),
            hashed(online_mod("b", other), b"what was installed"),
        ];
        let files = [
            ("a.jar", "listed"),
            ("b.jar", "another build"),
            ("mine.jar", "unknown"),
            ("notes.txt", "text"),
            ("quadrantSync.json", "{}"),
        ];
        seed_pack(&mc_folder, mods, &files);
        let archive = dir.path().join("alpha.quadrantExport.zip");
        export_modpack_to(&mc_folder, "alpha", &archive, &CollectingEvents::default()).unwrap();

        let packed = read_export(&archive).unwrap();
        assert_eq!(packed.manifest.name, "alpha");
        assert_eq!(packed.manifest.version, "1.20.1");
        assert_eq!(packed.manifest.mods.len(), 2);
        assert_eq!(
            packed.unlisted, 2,
            "b.jar isn't the file that was installed"
        );
        let manifest = std::fs::metadata(modpack_path(&mc_folder, "alpha").join(MANIFEST));
        let others: usize = files[..4].iter().map(|(_, contents)| contents.len()).sum();
        assert_eq!(packed.size, manifest.unwrap().len() + others as u64);

        import_modpack(&mc_folder, &archive, "Beta").unwrap();
        let beta = get_modpack(&mc_folder, "Beta").await.unwrap().unwrap();
        assert_eq!((beta.name.as_str(), beta.last_synced), ("Beta", 0));
        assert_eq!(beta.mods[0].sha512, Some(sha512_hex(b"listed")));
        let folder = modpack_path(&mc_folder, "Beta");
        for (name, contents) in &files[..4] {
            assert_eq!(
                std::fs::read_to_string(folder.join(name)).unwrap(),
                *contents
            );
        }
        assert!(!folder.join("quadrantSync.json").exists());
        assert_eq!(folders(&mc_folder), ["Beta", "alpha"]);
    }

    #[test]
    fn what_quadrant_does_not_export_is_refused_whole() {
        let (dir, mc_folder) = setup_mc_folder();
        let big = " ".repeat(MAX_MANIFEST as usize) + &manifest();
        let refused: &[(&str, &[u8])] = &[
            ("../evil.jar", b"x"),
            ("/tmp/evil.jar", b"x"),
            ("C:\\evil.jar", b"x"),
            ("folder/mod.jar", b"x"),
            ("folder/", b""),
            ("link.jar->", b""),
            (".hidden", b"x"),
            ("quadrantSync.json", b"{}"),
            ("QuadrantSync.json", b"{}"),
            ("NUL.jar", b"x"),
            ("ModConfigV2.json", b"{}"),
            (MANIFEST, b"{}"),
            (MANIFEST, b"not json"),
            (MANIFEST, big.as_bytes()),
        ];
        for file in refused {
            let archive = archive(dir.path(), &[*file, ("fine.jar", b"x")]);
            let name = file.0;
            let read = read_export(&archive).unwrap_err();
            assert_eq!(code(read), ErrorCode::NotAModpackFile, "{name}");
            let imported = import_modpack(&mc_folder, &archive, "Beta").unwrap_err();
            assert_eq!(code(imported), ErrorCode::NotAModpackFile, "{name}");
            assert!(folders(&mc_folder).is_empty(), "{name}");
        }
        assert!(!dir.path().join("evil.jar").exists());
    }

    #[test]
    fn a_file_that_is_damaged_or_something_else_is_refused() {
        let (dir, mc_folder) = setup_mc_folder();
        let refuses = |path: &Path| {
            let read = code(read_export(path).unwrap_err());
            let imported = code(import_modpack(&mc_folder, path, "Beta").unwrap_err());
            assert_eq!([read, imported], [ErrorCode::NotAModpackFile; 2]);
            assert!(folders(&mc_folder).is_empty());
        };
        let path = dir.path().join("other.zip");
        std::fs::write(&path, "no archive").unwrap();
        refuses(&path);
        // A modpack of Modrinth's.
        std::fs::write(
            &path,
            crate::test_support::zip_with(&["modrinth.index.json"]),
        )
        .unwrap();
        refuses(&path);

        let contents = "a text that is there once".repeat(40);
        let path = archive(dir.path(), &[("a.jar", contents.as_bytes())]);
        let mut damaged = std::fs::read(&path).unwrap();
        let at = damaged
            .windows(5)
            .position(|part| part == b"a.jar")
            .unwrap();
        damaged[at + 12] ^= 0xff;
        std::fs::write(&path, damaged).unwrap();
        refuses(&path);

        let many: Vec<_> = (0..MAX_FILES).map(|index| format!("{index}.jar")).collect();
        let many: Vec<_> = many.iter().map(|name| (name.as_str(), &b""[..])).collect();
        refuses(&archive(dir.path(), &many));
    }

    /// The size an archive states is whatever its maker wrote.
    #[test]
    fn what_comes_out_of_a_file_is_counted() {
        let (dir, _mc_folder) = setup_mc_folder();
        let zeros = vec![0; 300_000];
        let path = archive(dir.path(), &[("a.jar", &zeros), ("b.jar", &zeros)]);
        let mut packed = Packed::open(&path).unwrap();
        packed.left = 500_000;
        let mut out = Vec::new();
        packed.unpack(1, &mut out).unwrap();
        assert_eq!((out.len(), packed.left), (300_000, 200_000));
        let refused = packed.unpack(2, &mut out).unwrap_err();
        assert_eq!(code(refused), ErrorCode::NotAModpackFile);
        assert!(out.len() <= 500_000);
    }

    #[test]
    fn an_import_replaces_nothing() {
        let (dir, mc_folder) = setup_mc_folder();
        let kept = seed_pack(&mc_folder, Vec::new(), &[("a.jar", "mine")]);
        let archive = archive(dir.path(), &[("a.jar", b"theirs")]);
        for (name, expected) in [
            ("alpha", ErrorCode::ModpackExists),
            ("free", ErrorCode::InvalidModpackName),
            ("Free", ErrorCode::InvalidModpackName),
            ("", ErrorCode::InvalidModpackName),
            ("a/b", ErrorCode::InvalidModpackName),
            ("..", ErrorCode::InvalidModpackName),
            ("dot.", ErrorCode::InvalidModpackName),
            (".quadrant-import-x", ErrorCode::InvalidModpackName),
        ] {
            let error = import_modpack(&mc_folder, &archive, name).unwrap_err();
            assert_eq!(code(error), expected, "{name:?}");
        }
        assert_eq!(folders(&mc_folder), ["alpha"]);
        let folder = modpack_path(&mc_folder, "alpha");
        assert_eq!(
            std::fs::read_to_string(folder.join(MANIFEST)).unwrap(),
            kept
        );
        assert_eq!(
            std::fs::read_to_string(folder.join("a.jar")).unwrap(),
            "mine"
        );
    }

    #[test]
    fn a_pack_that_is_being_imported_is_in_no_list() {
        let (_dir, mc_folder) = setup_mc_folder();
        for name in [".quadrant-import-1", ".mine", "alpha"] {
            std::fs::create_dir(modpack_path(&mc_folder, name)).unwrap();
        }
        let listed = summarize_modpacks(&mc_folder).unwrap();
        let names: Vec<_> = listed.iter().map(|pack| pack.name.as_str()).collect();
        assert_eq!(names, [".mine", "alpha"]);
    }
}
