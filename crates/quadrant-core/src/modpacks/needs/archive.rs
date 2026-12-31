//! Reading a mod's jar and the jars inside it. They come from strangers, so
//! what is read of one is bounded in every direction.

use std::{
    fs::File,
    io::{BufReader, Cursor, Read, Seek},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::SystemTime,
};

use zip::ZipArchive;

use super::metadata::{Format, JarMod};
use crate::models::ModLoader;

const MAX_METADATA: u64 = 1024 * 1024;
const MAX_INNER_JAR: u64 = 32 * 1024 * 1024;
/// Fabric API has some fifty jars inside.
const MAX_INNER_JARS: usize = 256;
const MAX_INNER_BYTES: u64 = 128 * 1024 * 1024;
const MAX_DEPTH: usize = 3;

/// What the jar says, remembered until its size or modification time changes.
/// One that says nothing, or can't be read, brings and needs nothing.
pub(super) fn read_jar(path: &Path, loader: ModLoader) -> Arc<JarMod> {
    type Key = (PathBuf, u64, Option<SystemTime>, Format);
    static JARS: LazyLock<moka::sync::Cache<Key, Arc<JarMod>>> =
        LazyLock::new(|| moka::sync::Cache::new(4096));

    let Ok(metadata) = std::fs::metadata(path) else {
        return Arc::default();
    };
    let [first, ..] = Format::in_order_for(loader);
    let key = (
        path.to_path_buf(),
        metadata.len(),
        metadata.modified().ok(),
        first,
    );
    JARS.get_with(key, || {
        let read = File::open(path)
            .map_err(anyhow::Error::from)
            .and_then(|file| Ok(ZipArchive::new(BufReader::new(file))?));
        match read {
            Ok(mut archive) => {
                let mut budget = Budget {
                    jars: MAX_INNER_JARS,
                    bytes: MAX_INNER_BYTES,
                };
                Arc::new(read_archive(&mut archive, loader, &mut budget, 0))
            }
            Err(error) => {
                log::warn!("Can't look into {}: {error}", path.display());
                Arc::default()
            }
        }
    })
}

/// What may still be read of the jars inside one.
struct Budget {
    jars: usize,
    bytes: u64,
}

fn read_archive<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    loader: ModLoader,
    budget: &mut Budget,
    depth: usize,
) -> JarMod {
    let mut jar = Format::in_order_for(loader)
        .into_iter()
        .find_map(|format| {
            let contents = read_entry(archive, format.file(), MAX_METADATA)?;
            format.read(&contents)
        })
        .unwrap_or_default();
    if depth < MAX_DEPTH {
        for contents in inner_jars(archive, budget) {
            if let Ok(mut inner) = ZipArchive::new(Cursor::new(contents)) {
                let inner = read_archive(&mut inner, loader, budget, depth + 1);
                jar.brings.extend(inner.brings);
            }
        }
    }
    jar.settle();
    jar
}

/// The jars inside one, which every loader keeps somewhere in `META-INF`.
fn inner_jars<R: Read + Seek>(archive: &mut ZipArchive<R>, budget: &mut Budget) -> Vec<Vec<u8>> {
    let mut names: Vec<_> = archive
        .file_names()
        .filter_map(|name| Some(name.ok()?.into_owned()))
        .filter(|name| name.starts_with("META-INF/") && name.ends_with(".jar"))
        .collect();
    names.truncate(budget.jars);
    budget.jars -= names.len();
    names
        .iter()
        .filter_map(|name| {
            let contents = read_entry(archive, name, MAX_INNER_JAR.min(budget.bytes))?;
            budget.bytes -= contents.len() as u64;
            Some(contents)
        })
        .collect()
}

/// An entry's contents, unless there are more than `limit` bytes of them,
/// whatever the archive says about its size.
fn read_entry<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Option<Vec<u8>> {
    let entry = archive.by_name(name).ok()?;
    let mut contents = Vec::new();
    entry.take(limit + 1).read_to_end(&mut contents).ok()?;
    (contents.len() as u64 <= limit).then_some(contents)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::zip_of;

    fn read(contents: &[u8], loader: ModLoader) -> Arc<JarMod> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mod.jar");
        std::fs::write(&path, contents).unwrap();
        read_jar(&path, loader)
    }

    #[test]
    fn a_jar_brings_what_the_jars_inside_it_bring() {
        let deepest = zip_of(&[("fabric.mod.json", br#"{"id":"deepest"}"#)]);
        let inner = zip_of(&[
            ("fabric.mod.json", br#"{"id":"inner","depends":{"x":"*"}}"#),
            ("META-INF/jars/deepest.jar", &deepest),
        ]);
        let library = zip_of(&[("some/Library.class", b"class")]);
        let jar = read(
            &zip_of(&[
                (
                    "fabric.mod.json",
                    br#"{"id":"outer","depends":{"inner":"*","deepest":"*","else":"*"}}"#,
                ),
                ("META-INF/jars/inner.jar", &inner),
                ("META-INF/jars/library.jar", &library),
                ("META-INF/jars/broken.jar", b"no jar"),
            ]),
            ModLoader::Fabric,
        );
        assert_eq!(jar.brings, ["outer", "inner", "deepest"]);
        // What an inner one needs is the author's business.
        assert_eq!(jar.needs.len(), 1);
        assert_eq!(jar.needs[0].name(), "else");
    }

    #[test]
    fn a_jar_for_several_loaders_is_read_as_the_packs() {
        let jar = zip_of(&[
            ("fabric.mod.json", br#"{"id":"on-fabric"}"#),
            ("META-INF/mods.toml", b"[[mods]]\nmodId=\"on_forge\""),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mod.jar");
        std::fs::write(&path, jar).unwrap();
        let brings = |loader| read_jar(&path, loader).brings.clone();
        assert_eq!(brings(ModLoader::Fabric), ["on-fabric"]);
        assert_eq!(brings(ModLoader::NeoForge), ["on_forge"]);
    }

    #[test]
    fn what_is_too_large_or_no_jar_says_nothing() {
        let huge = format!(
            r#"{{"id":"huge","name":"{}"}}"#,
            "x".repeat(MAX_METADATA as usize)
        );
        let jar = zip_of(&[("fabric.mod.json", huge.as_bytes())]);
        assert_eq!(*read(&jar, ModLoader::Fabric), JarMod::default());
        assert_eq!(*read(b"no jar", ModLoader::Fabric), JarMod::default());
    }

    #[test]
    fn another_file_in_its_place_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mod.jar");
        for id in ["one", "another"] {
            let metadata = format!(r#"{{"id":"{id}"}}"#);
            std::fs::write(&path, zip_of(&[("fabric.mod.json", metadata.as_bytes())])).unwrap();
            assert_eq!(read_jar(&path, ModLoader::Fabric).brings, [id]);
        }
    }
}
