//! Files on disk whatever is in them: locking and writing them, their hashes,
//! and the names they can have. Whole folders are in [`folders`].

pub(crate) mod folders;
// Only instances are copied with it.
#[cfg_attr(not(feature = "launcher"), expect(dead_code))]
pub(crate) mod tree;

use std::{
    collections::HashMap,
    io::{Read, Write},
    marker::PhantomData,
    path::{Component, Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
    time::SystemTime,
};

use sha1::{Digest, Sha1};
use sha2::Sha512;

/// Opens `path`, creating it, and holds an exclusive advisory lock on it until
/// the returned file is dropped. Quadrant, Quadrant-Native and the CLI share
/// the data folder, the game folder and the mod cache, and this keeps their
/// read-modify-write cycles of one file from interleaving. Take it after any
/// in-process lock for the same file, never while holding it across an await.
pub fn lock_file(path: &Path) -> std::io::Result<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

/// Writes `contents` through a sibling temp file and an atomic rename, so a
/// crash mid-write never leaves a truncated manifest or metadata file behind.
pub fn write_file_atomically(
    path: impl AsRef<Path>,
    contents: impl AsRef<[u8]>,
) -> std::io::Result<()> {
    write_atomically(path.as_ref(), |file| file.write_all(contents.as_ref()))
}

/// [`write_file_atomically`] for a file of another program, which had the text
/// `was`, or none while it isn't there. It keeps who may read it, which is the
/// user alone for a new one, and where it is a link, it stays one. When the
/// other program has written it since, this fails with `ResourceBusy`.
pub fn replace_file(path: &Path, was: &str, contents: &str) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};

    let is_link = std::fs::symlink_metadata(path).is_ok_and(|about| about.is_symlink());
    let path = match std::fs::canonicalize(path) {
        Ok(path) => path,
        // A rename would put a file in the place of the link.
        Err(error) if is_link => return Err(error),
        Err(_) => path.to_path_buf(),
    };
    let permissions = std::fs::metadata(&path).map(|about| about.permissions());
    write_atomically(&path, |file| {
        // Before there is anything to read.
        if let Ok(permissions) = permissions {
            file.set_permissions(permissions)?;
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
        }
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        let now = match std::fs::read(&path) {
            Ok(now) => now,
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        match now == was.as_bytes() {
            true => Ok(()),
            false => Err(Error::from(ErrorKind::ResourceBusy)),
        }
    })
}

/// Fills a sibling temp file with `write` and renames it over `path`, so the
/// destination is either the old file or the whole new one. Streaming callers
/// use this instead of [`write_file_atomically`] to avoid holding the contents
/// in memory.
pub(crate) fn write_atomically(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let parent = parent.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no parent")
    })?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let temp_path = parent.join(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let fill = || -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temp_path)?;
        write(&mut file)?;
        file.sync_all()?;
        std::fs::rename(&temp_path, path)
    };
    let result = fill();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

/// Whether [`write_atomically`] made this name, for what isn't whole yet.
pub(crate) fn is_half_written(name: &str) -> bool {
    let name = name
        .strip_prefix('.')
        .and_then(|it| it.strip_suffix(".tmp"));
    let mut parts = name.unwrap_or_default().rsplitn(3, '.');
    let mut is_number = || parts.next().is_some_and(|part| part.parse::<u64>().is_ok());
    is_number() && is_number() && parts.next().is_some()
}

/// The lowercase hex digests a file is checked against: CurseForge publishes
/// the SHA-1, a modpack entry records the SHA-512, and Modrinth has both.
pub(crate) struct Hashes {
    pub sha1: String,
    pub sha512: String,
}

impl Hashes {
    pub fn of(bytes: &[u8]) -> Self {
        let mut hasher = Hasher::default();
        hasher.update(bytes);
        hasher.finish()
    }
}

/// The hashes of bytes that arrive in pieces.
#[derive(Default)]
pub(crate) struct Hasher {
    sha1: Sha1,
    sha512: Sha512,
}

/// Takes the hashes of a file while its bytes go by.
pub(crate) trait Digests: Default + Send {
    type Hashes;
    fn update(&mut self, bytes: &[u8]);
    fn finish(self) -> Self::Hashes;
}

impl Digests for Hasher {
    type Hashes = Hashes;

    fn update(&mut self, bytes: &[u8]) {
        self.sha1.update(bytes);
        self.sha512.update(bytes);
    }

    fn finish(self) -> Hashes {
        Hashes {
            sha1: hex::encode(self.sha1.finalize()),
            sha512: hex::encode(self.sha512.finalize()),
        }
    }
}

impl Write for Hasher {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Copies `reader` into `writer` and hashes the bytes copied.
pub(crate) fn copy_hashing<D: Digests>(
    reader: &mut impl Read,
    writer: &mut impl Write,
) -> std::io::Result<D::Hashes> {
    let mut hasher = D::default();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hasher.update(&buffer[..read]);
        writer.write_all(&buffer[..read])?;
    }
    Ok(hasher.finish())
}

/// Hashes a file on disk, read in chunks.
pub(crate) fn hash_file(path: &Path) -> std::io::Result<Hashes> {
    copy_hashing::<Hasher>(&mut std::fs::File::open(path)?, &mut std::io::sink())
}

/// The hash of the file at `path`, in lowercase hex. [`hash_file`] takes both
/// hashes, which costs about twice as much: this is for who needs one.
pub(crate) fn hash<D: Digest + Default + Send>(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    copy_hashing::<Hex<D>>(&mut file, &mut std::io::sink())
}

/// One digest, in lowercase hex.
pub(crate) struct Hex<D>(D, PhantomData<D>);

impl<D: Digest + Default> Default for Hex<D> {
    fn default() -> Self {
        Self(D::default(), PhantomData)
    }
}

impl<D: Digest + Default + Send> Digests for Hex<D> {
    type Hashes = String;

    fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    fn finish(self) -> String {
        hex::encode(self.0.finalize())
    }
}

/// The SHA-512 of the file at `path`, the hash a modpack entry records.
pub(crate) fn sha512_of(path: &Path) -> std::io::Result<String> {
    hash::<Sha512>(path)
}

/// A file's SHA-512, remembered until the file's size or modification time
/// changes, for what is asked again and again.
pub(crate) fn remembered_sha512(file: &Path) -> std::io::Result<String> {
    type Hashed = (u64, SystemTime, String);
    static HASHES: LazyLock<Mutex<HashMap<PathBuf, Hashed>>> = LazyLock::new(Default::default);
    let hashes = || HASHES.lock().unwrap_or_else(PoisonError::into_inner);

    let metadata = std::fs::metadata(file)?;
    let (size, modified) = (metadata.len(), metadata.modified()?);
    if let Some((known_size, known_modified, sha512)) = hashes().get(file)
        && (*known_size, *known_modified) == (size, modified)
    {
        return Ok(sha512.clone());
    }
    let sha512 = sha512_of(file)?;
    hashes().insert(file.to_path_buf(), (size, modified, sha512.clone()));
    Ok(sha512)
}

/// Lowercase hex SHA-512 of a payload, the `sha512` a modpack entry records.
pub fn sha512_hex(bytes: &[u8]) -> String {
    hex::encode(sha2::Sha512::digest(bytes))
}

/// Whether `name` is a single normal path component, which is what a
/// caller-supplied name must be before it is joined onto a Quadrant-owned
/// folder. Each caller turns `false` into the error code its surface reports.
pub(crate) fn is_single_path_component(name: &str) -> bool {
    let mut components = Path::new(name).components();
    !name.is_empty()
        && matches!(components.next(), Some(Component::Normal(_)))
        && components.next().is_none()
}

/// Whether some platform can't have `c` in a file or folder name.
pub fn is_refused_in_names(c: char) -> bool {
    c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

/// A file's name for `name` with `ending`, without what some platform refuses.
pub fn file_name_for(name: &str, ending: &str) -> String {
    /// In bytes. The file has a longer name while it is written.
    const LONGEST: usize = 200;
    let name = name.replace(is_refused_in_names, "_");
    let name = name.trim_matches(['.', ' ']);
    let end = name.floor_char_boundary(LONGEST);
    let name = name[..end].trim_end_matches(['.', ' ']);
    let file = format!("{name}{ending}");
    if !name.is_empty() && is_portable_file_name(&file) {
        return file;
    }
    format!("_{file}")
}

/// Whether `name` can be created as a file or folder on every platform without
/// aliasing another one. Windows strips a trailing dot or space (`Survival.`
/// opens `Survival`), maps reserved device stems (`NUL.jar`) to devices, and
/// reads `x.jar:s` as an alternate data stream.
pub fn is_portable_file_name(name: &str) -> bool {
    if !is_single_path_component(name) || name.len() > 255 {
        return false;
    }
    if name.ends_with(['.', ' ']) || name.contains(is_refused_in_names) {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let numbered_device = stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.as_bytes()[3].is_ascii_digit();
    !numbered_device && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn an_exports_name_can_be_created_everywhere() {
        for (name, expected) in [
            ("Survival", "Survival.zip"),
            ("a/b: c?", "a_b_ c_.zip"),
            (".hidden. ", "hidden.zip"),
            ("...", "_.zip"),
            ("NUL", "_NUL.zip"),
        ] {
            let file = file_name_for(name, ".zip");
            assert_eq!(file, expected);
            assert!(is_portable_file_name(&file));
        }
        let long = file_name_for(&"界".repeat(100), ".zip");
        assert_eq!(long, format!("{}.zip", "界".repeat(66)));
    }

    #[test]
    fn write_file_atomically_replaces_contents_and_cleans_temp_files() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("modConfigV2.json");
        write_file_atomically(&path, b"first").unwrap();
        write_file_atomically(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(write_file_atomically(dir.path().join("missing").join("x.json"), b"x").is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn portable_file_names_reject_names_windows_would_alias() {
        for name in [
            "Survival",
            "my mod v1.2.jar",
            "пак",
            "pack.v2",
            "COM",
            "console.jar",
        ] {
            assert!(is_portable_file_name(name), "{name:?}");
        }
        for name in [
            "",
            "..",
            "a/b",
            "a\\b",
            "Survival.",
            "Survival ",
            "x.jar:s",
            "what?",
            "tab\there",
            "NUL",
            "nul.jar",
            "Con .txt",
            "COM1",
            "lpt9.zip",
            &"a".repeat(256),
        ] {
            assert!(!is_portable_file_name(name), "{name:?}");
        }
    }
}
