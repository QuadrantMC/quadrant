//! What a file is that somebody dropped on Quadrant or picked. The names in an
//! archive tell, not the name of the file itself: a resource pack, a world and
//! a modpack are all `.zip`.

pub(crate) mod jar_info;

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{
    Result,
    archive::Archive,
    jar::{about::Format, has_jar_extension, is_jar},
};

pub(crate) const MODRINTH_INDEX: &str = "modrinth.index.json";
pub(crate) const CURSEFORGE_MANIFEST: &str = "manifest.json";
/// The manifest of Quadrant's own exports, and of those from old versions.
pub(crate) const QUADRANT_MANIFESTS: [&str; 2] = ["modConfigV2.json", "modConfig.json"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    Mod,
    ResourcePack,
    ShaderPack,
    DataPack,
    World,
    /// A `.mrpack`.
    ModrinthPack,
    CurseForgePack,
    /// What Quadrant's own export makes.
    QuadrantPack,
    PrismInstance,
    Unknown,
}

impl FileKind {
    /// Whether it is a modpack that
    /// [`PackFile::read`](crate::pack_file::PackFile::read) reads.
    pub fn is_modpack(self) -> bool {
        matches!(
            self,
            Self::ModrinthPack | Self::CurseForgePack | Self::QuadrantPack
        )
    }
}

/// What the file or folder at `path` is. One that is damaged is
/// [`FileKind::Unknown`]; an error is one of the disk.
pub fn identify(path: &Path) -> Result<FileKind> {
    if std::fs::metadata(path)?.is_dir() {
        return Ok(identify_folder(path));
    }
    // By its bytes and not through the archive: Java opens jars that a strict
    // reader refuses.
    let is_jar = is_jar(path);
    let mut archive = match Archive::open(path) {
        Ok(archive) => archive,
        Err(_) if is_jar => return Ok(FileKind::Mod),
        Err(error) => {
            log::info!("{} is no archive: {error:#}", path.display());
            return Ok(FileKind::Unknown);
        }
    };
    if archive.has(MODRINTH_INDEX) {
        return Ok(FileKind::ModrinthPack);
    }
    if is_curseforge_pack(&mut archive) {
        return Ok(FileKind::CurseForgePack);
    }
    if QUADRANT_MANIFESTS.iter().any(|name| archive.has(name)) {
        return Ok(FileKind::QuadrantPack);
    }
    let names: Vec<_> = archive
        .entries()
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    // Any zip may have been made with Java's tool, which leaves a manifest.
    let is_named_jar = path
        .file_name()
        .is_some_and(|name| has_jar_extension(&name.to_string_lossy()));
    let is_mod = is_jar && (is_named_jar || names.iter().any(|name| has_code(name)));
    let at_most_one_down = |file: &str| {
        names.iter().any(|name| {
            let folder = name.strip_suffix(file);
            folder.is_some_and(|folder| {
                folder.is_empty() || folder.find('/') == Some(folder.len() - 1)
            })
        })
    };
    let has_folder = |folder: &str| names.iter().any(|name| name.starts_with(folder));
    let is_save = |name: &str| {
        let parts: Vec<_> = name.split('/').collect();
        matches!(parts[..], ["saves", _, "level.dat"])
    };
    Ok(if is_mod {
        FileKind::Mod
    } else if at_most_one_down("instance.cfg") {
        FileKind::PrismInstance
    } else if at_most_one_down("level.dat") || names.iter().any(|name| is_save(name)) {
        FileKind::World
    } else if has_folder("shaders/") || names.iter().any(|name| is_wrapped_shader(name)) {
        FileKind::ShaderPack
    } else if archive.has("pack.mcmeta") && has_folder("assets/") {
        FileKind::ResourcePack
    } else if archive.has("pack.mcmeta") && has_folder("data/") {
        FileKind::DataPack
    } else {
        FileKind::Unknown
    })
}

/// Some shader packs are zipped with their folder around them, which the shader
/// loaders put up with.
fn is_wrapped_shader(name: &str) -> bool {
    name.split('/').nth(1) == Some("shaders") && name.split('/').count() > 2
}

/// Whether only a mod has a file of this name.
fn has_code(name: &str) -> bool {
    let mut files = Format::ALL.iter().map(|format| format.file());
    name.to_ascii_lowercase().ends_with(".class")
        || name.eq_ignore_ascii_case(jar_info::LITELOADER)
        || files.any(|file| name.eq_ignore_ascii_case(file))
}

fn is_curseforge_pack(archive: &mut Archive) -> bool {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Manifest {
        manifest_type: String,
    }
    archive.has(CURSEFORGE_MANIFEST)
        && archive
            .read_json::<Manifest>(CURSEFORGE_MANIFEST)
            .is_ok_and(|manifest| manifest.manifest_type == "minecraftModpack")
}

fn identify_folder(folder: &Path) -> FileKind {
    let has = |name: &str| folder.join(name).exists();
    if has("instance.cfg") {
        FileKind::PrismInstance
    } else if has("level.dat") {
        FileKind::World
    } else if has("shaders") {
        FileKind::ShaderPack
    } else if has("pack.mcmeta") && has("assets") {
        FileKind::ResourcePack
    } else if has("pack.mcmeta") && has("data") {
        FileKind::DataPack
    } else {
        FileKind::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{jar_bytes, zip_of};

    fn kind(name: &str, files: &[&str]) -> FileKind {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        let files: Vec<_> = files.iter().map(|name| (*name, &b"{}"[..])).collect();
        std::fs::write(&path, zip_of(&files)).unwrap();
        identify(&path).unwrap()
    }

    #[test]
    fn the_names_in_an_archive_tell_what_it_is() {
        for (files, expected) in [
            (
                &["modrinth.index.json", "overrides/a"][..],
                FileKind::ModrinthPack,
            ),
            (&["modConfigV2.json", "sodium.jar"], FileKind::QuadrantPack),
            (&["modConfig.json"], FileKind::QuadrantPack),
            (
                &["instance.cfg", "minecraft/level.dat"],
                FileKind::PrismInstance,
            ),
            (&["Survival/instance.cfg"], FileKind::PrismInstance),
            (&["level.dat", "region/r.0.0.mca"], FileKind::World),
            (&["Hilltop/level.dat"], FileKind::World),
            (&["saves/Hilltop/level.dat"], FileKind::World),
            (&["a/b/c/level.dat"], FileKind::Unknown),
            (&["shaders/final.fsh"], FileKind::ShaderPack),
            (&["Bliss/shaders/final.fsh"], FileKind::ShaderPack),
            (
                &["pack.mcmeta", "assets/minecraft/a.png"],
                FileKind::ResourcePack,
            ),
            (
                &["pack.mcmeta", "data/minecraft/a.json"],
                FileKind::DataPack,
            ),
            (
                &["pack.mcmeta", "assets/a.png", "data/a.json"],
                FileKind::ResourcePack,
            ),
            // Zipped with Java's tool, and still no mod.
            (
                &["META-INF/MANIFEST.MF", "pack.mcmeta", "assets/a.png"],
                FileKind::ResourcePack,
            ),
            // A mod has resources too.
            (
                &["fabric.mod.json", "pack.mcmeta", "assets/a.png"],
                FileKind::Mod,
            ),
            (&["readme.txt"], FileKind::Unknown),
            // Another manifest than CurseForge's.
            (&["manifest.json"], FileKind::Unknown),
        ] {
            assert_eq!(kind("file.zip", files), expected, "{files:?}");
        }
        assert_eq!(kind("a.jar", &["META-INF/MANIFEST.MF"]), FileKind::Mod);
    }

    #[test]
    fn a_curseforge_pack_is_known_by_what_its_manifest_says() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pack.zip");
        let manifest = br#"{ "manifestType": "minecraftModpack", "manifestVersion": 1 }"#;
        std::fs::write(&path, zip_of(&[("manifest.json", manifest)])).unwrap();
        assert_eq!(identify(&path).unwrap(), FileKind::CurseForgePack);
    }

    #[test]
    fn a_file_that_is_no_archive_is_unknown_and_a_missing_one_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "text").unwrap();
        assert_eq!(identify(&path).unwrap(), FileKind::Unknown);
        std::fs::write(&path, &jar_bytes()[..500]).unwrap();
        assert_eq!(identify(&path).unwrap(), FileKind::Unknown);
        assert!(identify(&dir.path().join("gone.zip")).is_err());
    }

    #[test]
    fn folders_are_told_apart_too() {
        let dir = tempfile::tempdir().unwrap();
        for (file, expected) in [
            ("world/level.dat", FileKind::World),
            ("prism/instance.cfg", FileKind::PrismInstance),
            ("shader/shaders/final.fsh", FileKind::ShaderPack),
            ("other/notes.txt", FileKind::Unknown),
        ] {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            let folder = dir.path().join(file.split('/').next().unwrap());
            assert_eq!(identify(&folder).unwrap(), expected, "{file}");
        }
    }
}
