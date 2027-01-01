//! Modpacks as one file: a `.mrpack`, a CurseForge zip or Quadrant's own
//! export. Reading one asks nobody and writes nothing; what its files are and
//! whether they can be had is for [`contents`].

pub(crate) mod contents;
mod curseforge;
pub mod missing;
mod modrinth;

use std::path::Path;

pub(crate) use curseforge::CurseForgeFile;
pub(crate) use modrinth::{ModrinthFile, download as allowed_link};

use crate::{
    Result,
    archive::{Archive, SeenFile},
    error::ErrorCode,
    identify::{CURSEFORGE_MANIFEST, FileKind, MODRINTH_INDEX, QUADRANT_MANIFESTS, identify},
    models::{
        FileInPack, InstalledMod, InstalledModpack, ModLoader, ModSource, ModType, PackServer,
        stated_version,
    },
    on_off::{file_of, read_name},
    pack_dir::{files::is_of_a_pack, is_own_file},
};

/// What a modpack's file says of itself.
#[derive(Debug, Clone)]
pub struct PackFile {
    /// One that [`FileKind::is_modpack`].
    pub kind: FileKind,
    pub name: String,
    /// The version of the pack itself, empty when it has none.
    pub version: String,
    pub minecraft_version: Option<String>,
    pub mod_loader: ModLoader,
    /// `None` for the newest one.
    pub loader_version: Option<String>,
    /// How much memory it asks for, in MB.
    pub memory: Option<u64>,
    /// The server it is for, which only Quadrant's own export says. Show its
    /// address before the pack is installed.
    pub server: Option<PackServer>,
    /// How many mods, resource packs and shaders come in the file itself without
    /// a website that they are from. Say so before the pack is installed.
    pub unlisted: usize,
    pub(crate) files: PackFiles,
    /// The folders in the archive whose files go to the game as they are. A
    /// later one wins.
    pub(crate) overrides: Vec<String>,
    pub(crate) archive: SeenFile,
}

/// The files that the pack names and that have to be downloaded.
#[derive(Debug, Clone)]
pub(crate) enum PackFiles {
    Modrinth(Vec<ModrinthFile>),
    CurseForge(Vec<CurseForgeFile>),
    /// Its archive has the files too.
    Quadrant(Vec<InstalledMod>),
}

impl PackFile {
    /// Fails with [`ErrorCode::UnsupportedPackFile`] when the file at `path`
    /// is something else.
    pub fn read(path: &Path) -> Result<Self> {
        let kind = identify(path)?;
        if !kind.is_modpack() {
            return Err(ErrorCode::UnsupportedPackFile.into());
        }
        let (mut archive, seen) = Archive::open_seen(path)?;
        let mut pack = match kind {
            FileKind::ModrinthPack => modrinth::read(archive.read_json(MODRINTH_INDEX)?, seen)?,
            FileKind::CurseForgePack => {
                curseforge::read(archive.read_json(CURSEFORGE_MANIFEST)?, seen)?
            }
            _ => {
                let manifest = QUADRANT_MANIFESTS
                    .into_iter()
                    .find(|name| archive.has(name))
                    .ok_or(ErrorCode::UnsupportedPackFile)?;
                read_quadrant(archive.read_json(manifest)?, seen)
            }
        };
        if pack.name.trim().is_empty() {
            pack.name = path
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        pack.unlisted = pack.count_unlisted(&mut archive)?;
        Ok(pack)
    }

    fn count_unlisted(&self, archive: &mut Archive) -> Result<usize> {
        // A path in a game's folder, as an import finds it.
        let in_a_game = |path: &str| {
            let path = self.overrides.iter().find_map(|it| path.strip_prefix(it))?;
            match path.split_once('/')? {
                (folder, name) if folder.eq_ignore_ascii_case("mods") => {
                    FileInPack::new(ModType::Mod, name.rsplit('/').next()?)
                }
                _ => FileInPack::read(path).filter(|file| file.kind.is_some()),
            }
        };
        let mut count = 0;
        for entry in archive.entries().to_vec() {
            let file = match &self.files {
                PackFiles::Quadrant(_) => FileInPack::read(&entry.path),
                _ => in_a_game(&entry.path),
            };
            let is_one = |file: &FileInPack| {
                is_of_a_pack(file.mod_type(), &file.name) && !is_own_file(&file.name)
            };
            let on = |file: FileInPack| file.renamed(read_name(&file.name).0.to_string());
            let Some(file) = file.map(on).filter(is_one) else {
                continue;
            };
            let mut listed = match &self.files {
                PackFiles::Quadrant(mods) => mods.as_slice(),
                _ => &[],
            }
            .iter()
            .filter(|listed| file_of(listed).as_ref() == Some(&file))
            .peekable();
            if listed.peek().is_some() {
                let sha512 = archive.sha512(&entry)?;
                let is_it = |listed: &InstalledMod| {
                    // An uploaded file is named by its hash.
                    let known = match listed.source {
                        ModSource::Quadrant => Some(&listed.id),
                        _ => listed.sha512.as_ref(),
                    };
                    known.is_none_or(|known| known.eq_ignore_ascii_case(&sha512))
                };
                if listed.any(is_it) {
                    continue;
                }
            }
            count += 1;
        }
        Ok(count)
    }

    /// How many files it names, beside those in its archive.
    pub fn file_count(&self) -> usize {
        match &self.files {
            PackFiles::Modrinth(files) => files.len(),
            PackFiles::CurseForge(files) => files.len(),
            PackFiles::Quadrant(mods) => mods.len(),
        }
    }

    /// How many of its files it leaves to the player to turn on.
    pub fn optional_count(&self) -> usize {
        match &self.files {
            PackFiles::Modrinth(files) => files.iter().filter(|file| file.is_optional).count(),
            PackFiles::CurseForge(files) => files.iter().filter(|file| file.is_optional).count(),
            PackFiles::Quadrant(_) => 0,
        }
    }

    /// The websites it downloads files from beside Modrinth and CurseForge,
    /// which nobody has looked at. Name them before the pack is installed.
    pub fn other_sites(&self) -> Vec<String> {
        let mut sites: Vec<String> = match &self.files {
            PackFiles::Modrinth(files) => files
                .iter()
                .filter_map(|file| file.download.as_ref())
                .filter(|download| download.project.is_none())
                .filter_map(|download| host(&download.url))
                .collect(),
            PackFiles::CurseForge(_) => Vec::new(),
            PackFiles::Quadrant(mods) => mods
                .iter()
                .filter(|entry| entry.source == ModSource::Online)
                .filter_map(|entry| host(&entry.download_url))
                .collect(),
        };
        sites.sort();
        sites.dedup();
        sites
    }
}

fn host(url: &str) -> Option<String> {
    Some(reqwest::Url::parse(url).ok()?.host_str()?.to_string())
}

fn read_quadrant(manifest: InstalledModpack, archive: SeenFile) -> PackFile {
    PackFile {
        kind: FileKind::QuadrantPack,
        name: manifest.name,
        version: String::new(),
        minecraft_version: stated_version(&manifest.version).map(ToString::to_string),
        mod_loader: manifest.mod_loader,
        loader_version: None,
        memory: None,
        server: manifest.server,
        unlisted: 0,
        files: PackFiles::Quadrant(manifest.mods),
        overrides: Vec::new(),
        archive,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::test_support::zip_of;

    fn pack(file: &str, contents: &Value) -> Result<PackFile> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("My pack.zip");
        std::fs::write(&path, zip_of(&[(file, contents.to_string().as_bytes())])).unwrap();
        PackFile::read(&path)
    }

    fn index() -> Value {
        json!({
            "formatVersion": 1,
            "game": "minecraft",
            "versionId": "1.2.0",
            "name": "Fast",
            "files": [
                {
                    "path": "mods/sodium.jar",
                    "hashes": {"sha1": "A1", "sha512": "b2"},
                    "env": {"client": "required", "server": "unsupported"},
                    "downloads": ["https://cdn.modrinth.com/data/AANobbMI/versions/v1/sodium.jar"],
                    "fileSize": 7
                },
                {
                    "path": "mods/server.jar",
                    "hashes": {"sha1": "a2", "sha512": "b3"},
                    "env": {"client": "unsupported", "server": "required"},
                    "downloads": ["https://cdn.modrinth.com/data/x/versions/y/server.jar"],
                    "fileSize": 7
                },
                {
                    "path": "mods/extra.jar",
                    "hashes": {"sha1": "a3", "sha512": "b4"},
                    "env": {"client": "optional", "server": "optional"},
                    "downloads": [
                        "https://evil.example/extra.jar",
                        "https://github.com/a/b/releases/download/1/extra.jar"
                    ],
                    "fileSize": 7
                },
                {
                    "path": "resourcepacks/far.zip",
                    "hashes": {"sha1": "a4", "sha512": "b5"},
                    "downloads": ["https://evil.example/far.zip"],
                    "fileSize": 7
                }
            ],
            "dependencies": {"minecraft": "26.4.1", "fabric-loader": "0.20.1"}
        })
    }

    #[test]
    fn a_modrinth_pack_says_what_it_is_and_only_takes_files_from_known_sites() {
        let pack = pack(MODRINTH_INDEX, &index()).unwrap();
        assert_eq!(
            (pack.name.as_str(), pack.version.as_str()),
            ("Fast", "1.2.0")
        );
        assert_eq!(pack.minecraft_version.as_deref(), Some("26.4.1"));
        assert_eq!(pack.mod_loader, ModLoader::Fabric);
        assert_eq!(pack.loader_version.as_deref(), Some("0.20.1"));
        assert_eq!((pack.file_count(), pack.optional_count()), (3, 1));
        assert_eq!(pack.other_sites(), ["github.com"]);
        let PackFiles::Modrinth(files) = &pack.files else {
            panic!("{:?}", pack.files)
        };
        let sodium = files[0].download.as_ref().unwrap();
        assert_eq!(sodium.project.as_deref(), Some("AANobbMI"));
        assert_eq!(files[0].sha1, "a1");
        assert!(files[2].download.is_none());
    }

    #[test]
    fn a_modrinth_pack_that_leaves_its_folder_or_is_for_another_game_is_refused() {
        let with = |pointer: &str, value: Value| {
            let mut index = index();
            *index.pointer_mut(pointer).unwrap() = value;
            ErrorCode::classify(&pack(MODRINTH_INDEX, &index).unwrap_err())
        };
        let unsafe_path = Some(ErrorCode::UnsafeArchive);
        assert_eq!(with("/files/0/path", json!("../evil.jar")), unsafe_path);
        assert_eq!(with("/files/0/path", json!("/etc/passwd")), unsafe_path);
        assert_eq!(
            with("/files/0/path", json!("mods\\..\\..\\a.jar")),
            unsafe_path
        );
        let unsupported = Some(ErrorCode::UnsupportedPackFile);
        assert_eq!(with("/game", json!("terraria")), unsupported);
        assert_eq!(with("/formatVersion", json!(2)), unsupported);
    }

    fn manifest() -> Value {
        json!({
            "minecraft": {
                "version": "1.20.1",
                "modLoaders": [{"id": "forge-47.2.0", "primary": true}],
                "recommendedRam": 8192
            },
            "manifestType": "minecraftModpack",
            "manifestVersion": 1,
            "name": "Big",
            "version": "3",
            "author": "someone",
            "files": [
                {"projectID": 1, "fileID": 2, "required": true},
                {"projectID": 3, "fileID": 4, "required": false}
            ],
            "overrides": "overrides"
        })
    }

    #[test]
    fn a_curseforge_pack_says_what_it_is_and_how_much_memory_it_wants() {
        let pack = pack(CURSEFORGE_MANIFEST, &manifest()).unwrap();
        assert_eq!(pack.kind, FileKind::CurseForgePack);
        assert_eq!((pack.name.as_str(), pack.version.as_str()), ("Big", "3"));
        assert_eq!(pack.minecraft_version.as_deref(), Some("1.20.1"));
        assert_eq!(pack.mod_loader, ModLoader::Forge);
        assert_eq!(pack.loader_version.as_deref(), Some("47.2.0"));
        assert_eq!(pack.memory, Some(8192));
        assert_eq!((pack.file_count(), pack.optional_count()), (2, 1));
        assert_eq!(pack.overrides, ["overrides/"]);
    }

    #[test]
    fn the_loader_of_a_curseforge_pack_is_read_from_its_id() {
        let loader = |id: &str| {
            let mut manifest = manifest();
            manifest["minecraft"]["modLoaders"][0]["id"] = json!(id);
            let pack = pack(CURSEFORGE_MANIFEST, &manifest).unwrap();
            (pack.mod_loader, pack.loader_version)
        };
        let version = |version: &str| Some(version.to_string());
        assert_eq!(
            loader("fabric-0.16.0"),
            (ModLoader::Fabric, version("0.16.0"))
        );
        assert_eq!(
            loader("fabric-0.16.0-1.20.1"),
            (ModLoader::Fabric, version("0.16.0"))
        );
        assert_eq!(
            loader("neoforge-1.20.1-47.1.99"),
            (ModLoader::NeoForge, version("47.1.99"))
        );
        assert_eq!(
            loader("quilt-0.26.0-beta.1"),
            (ModLoader::Quilt, version("0.26.0-beta.1"))
        );
        assert_eq!(loader("forge-recommended"), (ModLoader::Forge, None));
        assert_eq!(loader("mystery-1"), (ModLoader::Unknown, None));
    }

    #[test]
    fn overrides_of_a_curseforge_pack_stay_in_the_archive() {
        let mut manifest = manifest();
        manifest["overrides"] = json!("../..");
        let error = pack(CURSEFORGE_MANIFEST, &manifest).unwrap_err();
        assert_eq!(ErrorCode::classify(&error), Some(ErrorCode::UnsafeArchive));
    }

    #[test]
    fn jars_that_come_inside_are_counted_wherever_an_import_finds_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pack.mrpack");
        let index = index().to_string();
        let files = [
            (MODRINTH_INDEX, index.as_bytes()),
            ("overrides/mods/a.jar", b"a"),
            ("overrides/Mods/b.jar", b"b"),
            ("client-overrides/mods/c.jar.disabled", b"c"),
            ("overrides/mods/.hidden.jar", b"d"),
            ("overrides/mods/notes.txt", b"e"),
            ("overrides/config/f.jar", b"f"),
        ];
        std::fs::write(&path, zip_of(&files)).unwrap();
        assert_eq!(PackFile::read(&path).unwrap().unlisted, 3);
    }

    #[test]
    fn a_nameless_pack_is_called_like_its_file() {
        let mut manifest = manifest();
        manifest["name"] = json!(" ");
        assert_eq!(
            pack(CURSEFORGE_MANIFEST, &manifest).unwrap().name,
            "My pack"
        );
    }

    #[test]
    fn an_old_quadrant_export_is_read_too() {
        let manifest = json!({
            "name": "Old", "version": "-", "modLoader": "Fabric", "mods": [
                {"id": "1", "source": "ModSource.online", "downloadUrl": "https://a.example/m.jar"}
            ]
        });
        let pack = pack("modConfig.json", &manifest).unwrap();
        assert_eq!((pack.kind, pack.file_count()), (FileKind::QuadrantPack, 1));
        assert_eq!(pack.minecraft_version, None);
        assert_eq!(pack.other_sites(), ["a.example"]);
    }
}
