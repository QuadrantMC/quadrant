//! The data packs of a world, which are files in its own folder. Which of them
//! the game itself has turned off is in the world's `level.dat`.

use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
};

use zip::ZipArchive;

use super::{level::Level, session::SessionLock, world_path};
use crate::{
    Result,
    content::{ContentFile, list_content_files, switch, updates::replace_file},
    error::ErrorCode,
    fs::{hash_file, is_portable_file_name},
    game_dir::ContentKind,
    install::copy_into_place,
    loose::{self, LooseFile, LooseFiles, WantedFiles, set_rules},
    models::{ModLoader, ModSource, ModType},
    on_off::{find_file, read_name},
    ports::{EventSink, SettingsStore},
    providers::{FileTarget, Provider},
    recently_deleted::{DeletedFrom, DeletedItem, DeletedKind},
    rules::Rules,
    settings,
};

/// The data packs of one world.
#[derive(Debug, Clone)]
pub struct DataPacks {
    world: PathBuf,
    folder: PathBuf,
}

impl DataPacks {
    pub fn of(game_folder: &Path, world: &str) -> Result<Self> {
        let world = world_path(game_folder, world)?;
        Ok(Self {
            folder: world.join("datapacks"),
            world,
        })
    }

    /// By their names. One is only on if neither its file nor the game says
    /// otherwise.
    pub fn list(&self) -> Vec<ContentFile> {
        let level = Level::open(&self.world);
        let disabled = level.map_or_else(|_| Vec::new(), |level| level.disabled_data_packs());
        // It has the same file that makes it a pack.
        let mut packs = list_content_files(&self.folder, ContentKind::ResourcePack);
        packs.retain(|pack| {
            let folder = || self.folder.join(&pack.file_name);
            !pack.is_directory || switch::folder_state(&folder(), switch::PACK_FILE).is_some()
        });
        for pack in &mut packs {
            pack.is_on &= !disabled.contains(&id(&pack.file_name));
        }
        packs
    }

    /// Turns packs on or off for the next time that the world is opened.
    pub fn switch(&self, file_names: &[String], on: bool) -> Result<()> {
        let _session = SessionLock::take(&self.world)?;
        switch::switch_packs(&self.folder, switch::PACK_FILE, file_names, on)?;
        if on && self.list().iter().any(|pack| !pack.is_on) {
            let mut level = Level::open(&self.world)?;
            let mut has_changed = false;
            for name in file_names {
                has_changed |= level.forget_disabled(&id(name));
            }
            if has_changed {
                level.save(&self.world)?;
            }
        }
        Ok(())
    }

    /// Copies a zip into the world and returns its name there. Another pack of
    /// this name moves to what was recently deleted.
    pub fn add_file(&self, file: &Path, from: &DeletedFrom) -> Result<String> {
        let name = file.file_name().and_then(|name| name.to_str());
        self.add(file, name.unwrap_or_default(), from)
    }

    fn add(&self, file: &Path, name: &str, from: &DeletedFrom) -> Result<String> {
        if !is_data_pack(file) {
            return Err(ErrorCode::NotADataPack.into());
        }
        let mut name = name.to_string();
        if !name.to_lowercase().ends_with(".zip") {
            name.push_str(".zip");
        }
        if !is_portable_file_name(&name) || name.starts_with('.') {
            return Err(ErrorCode::NotADataPack.into());
        }
        let _session = SessionLock::take(&self.world)?;
        std::fs::create_dir_all(&self.folder)?;
        if let Some(there) = find_file(&self.folder, &name) {
            let sha512 = hash_file(file)?.sha512;
            if there.is_on && loose::is_file(&there.path, &sha512) {
                return Ok(name);
            }
            from.put_file(DeletedKind::DataPack, &there.path)?;
        }
        copy_into_place(file, &self.folder.join(&name))?;
        Ok(name)
    }

    /// Downloads a data pack into the world and returns its name there: the file
    /// with the id `file_id`, or the newest for this Minecraft version.
    pub async fn add_project(
        &self,
        project: (Provider, &str),
        file_id: Option<&str>,
        minecraft: &str,
        from: &DeletedFrom,
        settings: &impl SettingsStore,
        events: &impl EventSink,
    ) -> Result<String> {
        let (provider, id) = project;
        let newest = match file_id {
            Some(_) => None,
            None => {
                let target = FileTarget {
                    minecraft: Some(minecraft.to_string()),
                    loader: ModLoader::Unknown,
                    mod_type: ModType::DataPack,
                    prereleases: settings.get(&settings::MOD_PRERELEASES)?,
                };
                Some(provider.newest(id, &target).await?.listed.id)
            }
        };
        let file_id = file_id.or(newest.as_deref()).unwrap_or_default();
        let (name, download) =
            loose::download(provider, id, file_id, true, settings, events).await?;
        let (packs, from) = (self.clone(), from.clone());
        tokio::task::spawn_blocking(move || packs.add(&download, &name, &from)).await?
    }

    /// Finds out which projects the packs belong to and which have a newer file
    /// for this Minecraft version.
    pub async fn check_updates(
        &self,
        file_names: Vec<String>,
        minecraft: &str,
        settings: &impl SettingsStore,
    ) -> Result<LooseFiles> {
        let wanted = WantedFiles {
            mod_type: ModType::DataPack,
            minecraft: Some(minecraft),
        };
        loose::look_up(&self.folder, file_names, wanted, settings).await
    }

    /// Puts the update that [`Self::check_updates`] found in the place of the
    /// pack's file, and returns its name. Its place among the packs and whether
    /// it is on stay.
    pub async fn update(
        &self,
        file: &LooseFile,
        settings: &impl SettingsStore,
        events: &impl EventSink,
    ) -> Result<String> {
        let (new_name, download) = file.download_update(settings, events).await?;
        let packs = self.clone();
        let (old_name, sha512) = (file.file_name.clone(), file.sha512.clone());
        tokio::task::spawn_blocking(move || {
            if !is_data_pack(&download) {
                return Err(ErrorCode::NotADataPack.into());
            }
            let _session = SessionLock::take(&packs.world)?;
            let folder = &packs.folder;
            replace_file(folder, &old_name, &sha512, &download, &new_name, |new| {
                let mut level = Level::open(&packs.world)?;
                if level.rename_data_pack(&id(read_name(&old_name).0), &id(new)) {
                    level.save(&packs.world)?;
                }
                Ok(())
            })
        })
        .await?
    }

    /// Decides what is offered for the project with this id.
    pub fn set_rules(&self, source: &ModSource, id: &str, rules: Rules) -> Result<()> {
        set_rules(&self.folder, source, id, rules)
    }

    /// Moves packs to what was recently deleted. One that is gone already is left
    /// out.
    pub fn delete(&self, file_names: &[String], from: &DeletedFrom) -> Result<Vec<DeletedItem>> {
        let _session = SessionLock::take(&self.world)?;
        let listed = self.list();
        let mut paths = Vec::new();
        for name in file_names {
            // Which also is what keeps a name from leading out of the folder.
            if listed.iter().any(|pack| pack.file_name == *name) {
                paths.extend(find_file(&self.folder, name).map(|file| file.path));
            }
        }
        paths
            .iter()
            .map(|path| from.put_file(DeletedKind::DataPack, path))
            .collect()
    }
}

/// What the game calls a pack in a world's folder.
fn id(file_name: &str) -> String {
    format!("file/{file_name}")
}

/// Whether a zip is a data pack: one of resources has no `data`.
fn is_data_pack(file: &Path) -> bool {
    let Ok(file) = File::open(file) else {
        return false;
    };
    let Ok(zip) = ZipArchive::new(BufReader::new(file)) else {
        return false;
    };
    let has_data = zip
        .file_names()
        .any(|name| name.is_ok_and(|name| name.starts_with("data/")));
    has_data && zip.index_for_name(switch::PACK_FILE).is_some()
}

#[cfg(test)]
mod tests {
    use super::super::tests::make_world;
    use super::*;
    use crate::{
        launcher::nbt::{Compound, List, Tag},
        loose::tests::{modrinth_with, version},
        recently_deleted::RecentlyDeleted,
        test_support::{CollectingEvents, MemorySettings, ProviderServer, set_cache_dir, zip_with},
    };
    use httpmock::Method::GET;
    use serde_json::json;
    use tempfile::{TempDir, tempdir};

    fn code<T: std::fmt::Debug>(result: Result<T>) -> String {
        crate::error::user_facing(result.unwrap_err()).to_string()
    }

    fn pack(more: &str) -> Vec<u8> {
        zip_with(&["pack.mcmeta", "data/a/b.json", more])
    }

    /// A world with the packs `a.zip` and `b.zip`, the second turned off in the
    /// game.
    fn world() -> (TempDir, DataPacks, DeletedFrom) {
        let game = tempdir().unwrap();
        let world = make_world(game.path(), "Hill", "Hill", "1.21.1");
        let packs = DataPacks::of(game.path(), "Hill").unwrap();
        std::fs::create_dir_all(&packs.folder).unwrap();
        for name in ["a.zip", "b.zip"] {
            std::fs::write(packs.folder.join(name), pack(name)).unwrap();
        }
        let list = |names: &[&str]| {
            let mut list = List::of_strings();
            list.values = names.iter().map(|name| Tag::string(name)).collect();
            Tag::List(list)
        };
        let mut chosen = Compound::default();
        chosen.set("Enabled", list(&["vanilla", "file/a.zip"]));
        chosen.set("Disabled", list(&["file/b.zip", "bundle"]));
        let mut level = Level::open(&world).unwrap();
        level.set_data_packs(chosen);
        level.save(&world).unwrap();
        let from = DeletedFrom::minecraft(game.path());
        (game, packs, from)
    }

    fn states(packs: &DataPacks) -> Vec<(String, bool)> {
        let packs = packs.list().into_iter();
        packs.map(|pack| (pack.file_name, pack.is_on)).collect()
    }

    fn named(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn a_pack_is_off_by_its_file_or_by_the_game() {
        let (_game, packs, _) = world();
        std::fs::create_dir(packs.folder.join("notes")).unwrap();
        let expected = |a, b| vec![("a.zip".to_string(), a), ("b.zip".to_string(), b)];
        assert_eq!(states(&packs), expected(true, false));
        packs.switch(&named(&["a.zip"]), false).unwrap();
        assert_eq!(states(&packs), expected(false, false));
        packs.switch(&named(&["a.zip", "b.zip"]), true).unwrap();
        assert_eq!(states(&packs), expected(true, true));
        let level = Level::open(&packs.world).unwrap();
        assert_eq!(level.disabled_data_packs(), ["bundle"]);
        assert_eq!(level.name().as_deref(), Some("Hill"));
    }

    #[test]
    fn a_file_is_added_and_nothing_lost() {
        let (game, packs, from) = world();
        let file = game.path().join("a.zip");
        std::fs::write(&file, pack("newer")).unwrap();
        for _ in 0..2 {
            assert_eq!(packs.add_file(&file, &from).unwrap(), "a.zip");
        }
        let deleted = RecentlyDeleted::of(game.path());
        assert_eq!(deleted.list().len(), 1, "the one that had its name");
        let there = std::fs::read(packs.folder.join("a.zip")).unwrap();
        assert_eq!(there, pack("newer"));

        for (name, contents) in [
            ("resources.zip", zip_with(&["pack.mcmeta", "assets/a.png"])),
            ("folder.zip", zip_with(&["a/pack.mcmeta", "a/data/b"])),
            ("text.zip", b"no zip".to_vec()),
        ] {
            let file = game.path().join(name);
            std::fs::write(&file, contents).unwrap();
            assert_eq!(code(packs.add_file(&file, &from)), "errorNotADataPack");
        }
        let gone = packs.delete(&named(&["b.zip", "../level.dat", "x"]), &from);
        assert_eq!(gone.unwrap().len(), 1);
        assert_eq!(states(&packs).len(), 1);
        assert!(DataPacks::of(game.path(), "None").is_err());
    }

    #[tokio::test]
    async fn packs_come_from_a_provider_and_are_updated_in_their_place() {
        let _cache = set_cache_dir();
        let server = ProviderServer::start().await;
        let url = server.url("/data/P/Terralith%202.zip");
        let newer = pack("newer");
        let new = version("new", 5, "release", &url, &newer);
        modrinth_with(&server, "P", &pack("b.zip"), json!([]));
        // Without the loader it would be the mod.
        server.mock(|when, then| {
            when.method(GET)
                .path("/v2/project/P/version")
                .query_param("loaders", "[\"datapack\"]");
            then.status(200).json_body(json!([new.clone()]));
        });
        server.mock(|when, then| {
            when.method(GET).path("/v2/version/new");
            then.status(200).json_body(new.clone());
        });
        server.mock(|when, then| {
            when.method(GET).path("/data/P/Terralith%202.zip");
            then.status(200).body(&newer);
        });
        let settings = MemorySettings::with(json!({ "curseforge": false }));
        let events = CollectingEvents::default();
        let (_game, packs, from) = world();

        let found = packs.check_updates(named(&["b.zip"]), "26.1", &settings);
        let found = &found.await.unwrap().files[0];
        let updated = packs.update(found, &settings, &events).await.unwrap();
        assert_eq!(updated, "Terralith 2.zip");
        let expected = [("a.zip".to_string(), true), (updated.clone(), false)];
        assert_eq!(states(&packs), expected, "it stays off in the game");

        packs.delete(&[updated.clone()], &from).unwrap();
        let project = (Provider::Modrinth, "P");
        let added = packs.add_project(project, None, "26.1", &from, &settings, &events);
        assert_eq!(added.await.unwrap(), updated);
        assert!(!events.all().is_empty());
    }
}
