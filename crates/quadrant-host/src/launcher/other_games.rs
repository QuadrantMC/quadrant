//! Copies of what Prism Launcher and Minecraft Launcher play.

use std::{collections::HashSet, path::PathBuf};

use quadrant_core::{
    Result,
    error::{ErrorCode, user_facing},
    events::{HostEvent, ImportProgress},
    launcher::instance::{GameId, Instance, OtherGame},
    ports::EventSink as _,
    prism::resolve_instance_dir,
};

use super::{GiveUp, Launcher};
use crate::{places::Places, prism::PrismLauncher};

/// A game of another launcher that can be copied.
#[derive(Debug, Clone, PartialEq)]
pub struct GameChoice {
    pub id: GameId,
    pub game: OtherGame,
    /// Whether one of Quadrant's instances is a copy of it already.
    pub is_imported: bool,
}

/// What came of an import that wasn't given up before the last of these.
#[derive(Debug, Default)]
pub struct Imported {
    pub made: Vec<Instance>,
    /// The names of those that couldn't be copied, and why: the key of an
    /// [`ErrorCode`](quadrant_core::error::ErrorCode) or an error's own words.
    pub failed: Vec<(String, String)>,
}

impl Imported {
    fn note_failure(&mut self, name: String, error: anyhow::Error) {
        log::warn!("Couldn't copy {name:?}: {error:#}");
        self.failed
            .push((name, format!("{:#}", user_facing(error))));
    }
}

impl Launcher {
    fn prisms_folder(&self) -> Result<Option<PathBuf>> {
        let config = &self.inner.config;
        let places = Places::new(config.clone(), self.clone());
        PrismLauncher::new(config.clone(), places).instances_dir_for_import()
    }

    /// Prism Launcher's instances and then Minecraft Launcher's profiles, each
    /// by their names. None of Prism Launcher's while the user doesn't let
    /// Quadrant use it. Somebody who only plays in Quadrant can still copy them.
    pub fn other_games(&self) -> Result<Vec<GameChoice>> {
        let made = self.inner.instances.list()?.instances;
        let made: HashSet<_> = made.iter().filter_map(Instance::copy_of).collect();
        let mut games = Vec::new();
        let mut failed = None;
        for read in [self.prisms_instances(), self.minecrafts_profiles()] {
            match read {
                Ok(found) => games.extend(found),
                Err(error) => {
                    log::warn!("Couldn't read the games of a launcher: {error:#}");
                    failed = failed.or(Some(error));
                }
            }
        }
        // One that can't be read doesn't hide what the other one has.
        if let Some(error) = failed.filter(|_| games.is_empty()) {
            return Err(error);
        }
        let choices = games.into_iter().filter_map(|game| {
            let id = game.source()?.clone();
            Some(GameChoice {
                is_imported: made.contains(&id),
                id,
                game,
            })
        });
        Ok(choices.collect())
    }

    fn prisms_instances(&self) -> Result<Vec<OtherGame>> {
        let Some(folder) = self.prisms_folder()? else {
            return Ok(Vec::new());
        };
        OtherGame::all_of_prism(&folder, &self.inner.config.minecraft_folder()?)
    }

    fn minecrafts_profiles(&self) -> Result<Vec<OtherGame>> {
        let mc_folder = self.inner.config.minecraft_folder()?;
        OtherGame::all_of_minecraft(&mc_folder, &self.inner.instances.place()?)
    }

    fn find_game(&self, id: &GameId) -> Result<OtherGame> {
        match id {
            GameId::Prism(name) => {
                let folder = self.prisms_folder()?;
                let folder = folder.ok_or(ErrorCode::PrismInstanceMissing)?;
                let folder = resolve_instance_dir(&folder, name)?;
                OtherGame::prism(&folder, &self.inner.config.minecraft_folder()?)
            }
            GameId::Minecraft(_) => {
                let mut profiles = self.minecrafts_profiles()?.into_iter();
                let game = profiles.find(|game| game.source() == Some(id));
                Ok(game.ok_or(ErrorCode::MinecraftProfileMissing)?)
            }
        }
    }

    /// How many bytes a copy of the game `id` takes.
    pub async fn other_game_size(&self, id: &GameId, give_up: GiveUp) -> Result<u64> {
        let game = self.find_game(id)?;
        tokio::task::spawn_blocking(move || game.size(&mut |_| give_up.check())).await?
    }

    /// Copies these games of other launchers into Quadrant's instances, one
    /// after the other, and tells how far it is as [`HostEvent::GameImport`].
    /// One that fails doesn't keep the others from being copied. Those that
    /// were copied before it is given up stay.
    pub async fn import_games(&self, ids: Vec<GameId>, give_up: GiveUp) -> Result<Imported> {
        self.require_quadrant_id()?;
        let copying = self.copying(&give_up);
        let launcher = self.clone();
        let import = move || {
            let _copying = copying;
            // All at once, before somebody chooses another folder of Prism's.
            let games = ids.into_iter().map(|id| {
                let game = launcher.find_game(&id);
                (id.name().to_string(), game)
            });
            launcher.import_all(games.collect(), &give_up)
        };
        tokio::task::spawn_blocking(import).await?
    }

    /// Makes an instance of the one that somebody exported from Prism Launcher to
    /// `archive`. Tells how far it is as [`Self::import_games`] does, once it is
    /// unpacked.
    pub async fn import_prism_archive(
        &self,
        archive: PathBuf,
        give_up: GiveUp,
    ) -> Result<Instance> {
        self.require_quadrant_id()?;
        let copying = self.copying(&give_up);
        let launcher = self.clone();
        let import = move || {
            let _copying = copying;
            let mc_folder = launcher.inner.config.minecraft_folder()?;
            let instances = &launcher.inner.instances;
            let unpacked = instances.unpack_prism(&archive, &mc_folder, &give_up)?;
            launcher.import_measured(&unpacked.game, &give_up)
        };
        tokio::task::spawn_blocking(import).await?
    }

    /// Copies the instance of Prism Launcher in `folder`, which can be anywhere.
    /// Tells how far it is as [`Self::import_games`] does.
    pub async fn import_prism_folder(&self, folder: PathBuf, give_up: GiveUp) -> Result<Instance> {
        self.require_quadrant_id()?;
        let copying = self.copying(&give_up);
        let launcher = self.clone();
        let import = move || {
            let _copying = copying;
            let folder = folder.canonicalize()?;
            let mc_folder = launcher.inner.config.minecraft_folder()?;
            let game = OtherGame::prism(&folder, &mc_folder)?.from_elsewhere();
            launcher.import_measured(&game, &give_up)
        };
        tokio::task::spawn_blocking(import).await?
    }

    fn import_measured(&self, game: &OtherGame, give_up: &GiveUp) -> Result<Instance> {
        let bytes = game.size(&mut |_| give_up.check())?;
        self.import_game(game, 0, bytes, give_up)
    }

    /// Copies those of `found` that could be read, which are named for the ones
    /// that couldn't.
    fn import_all(
        &self,
        found: Vec<(String, Result<OtherGame>)>,
        give_up: &GiveUp,
    ) -> Result<Imported> {
        let mut imported = Imported::default();
        let mut games = Vec::new();
        for (id, game) in found {
            let measured = game.and_then(|game| {
                let size = game.size(&mut |_| give_up.check())?;
                Ok((size, game))
            });
            match measured {
                Ok(game) => games.push(game),
                Err(_) if give_up.is_asked() => return Ok(imported),
                Err(error) => imported.note_failure(id, error),
            }
        }
        let bytes = games.iter().map(|(size, _)| size).sum();
        // Of those before.
        let mut done = 0;
        for (size, game) in games {
            if give_up.is_asked() {
                break;
            }
            let made = self.import_game(&game, done, bytes, give_up);
            match made {
                Ok(instance) => imported.made.push(instance),
                Err(_) if give_up.is_asked() => break,
                Err(error) => imported.note_failure(game.name, error),
            }
            done += size;
        }
        Ok(imported)
    }

    /// Copies `game` after others with `done` of the `bytes` that all have.
    fn import_game(
        &self,
        game: &OtherGame,
        done: u64,
        bytes: u64,
        give_up: &GiveUp,
    ) -> Result<Instance> {
        let mut progress = ImportProgress {
            name: game.name.clone(),
            bytes_done: done,
            bytes,
        };
        let tell = |progress: &ImportProgress| {
            let event = HostEvent::GameImport(progress.clone());
            self.inner.events.publish(event);
        };
        tell(&progress);
        let mut told = progress.progress().percent();
        let made = self.inner.instances.import(game, &mut |copied| {
            give_up.check()?;
            progress.bytes_done += copied;
            let percent = progress.progress().percent();
            if percent != std::mem::replace(&mut told, percent) {
                tell(&progress);
            }
            Ok(())
        })?;
        log::info!("Copied {:?} from another launcher", game.name);
        Ok(self.as_new(made))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::testing::{Folders, write_components};
    use quadrant_core::error::ErrorCode;
    use serde_json::json;

    /// An instance with a world of `size` bytes.
    fn write(folders: &Folders, id: &str, size: usize) {
        let world = folders.write_instance(id, id).join("minecraft/saves/World");
        fs::create_dir_all(&world).unwrap();
        fs::write(world.join("level.dat"), vec![0; size]).unwrap();
    }

    fn prism(id: &str) -> GameId {
        GameId::Prism(id.to_string())
    }

    fn ids(ids: &[&str]) -> Vec<GameId> {
        ids.iter().map(|id| prism(id)).collect()
    }

    fn listed(launcher: &Launcher) -> Vec<(String, bool)> {
        let choices = launcher.other_games().unwrap().into_iter();
        choices
            .map(|choice| (choice.id.name().to_string(), choice.is_imported))
            .collect()
    }

    #[tokio::test]
    async fn one_can_be_copied_from_any_folder() {
        let folders = Folders::new();
        write(&folders, "a", 100);
        let elsewhere = folders.path().join("unpacked");
        let prism = folders.prism().instance_dir("a").unwrap();
        fs::rename(prism, &elsewhere).unwrap();
        let host = folders.host();
        let (launcher, mut events) = (host.launcher(), host.subscribe_events());
        let import = launcher.import_prism_folder(elsewhere.clone(), GiveUp::default());
        let made = import.await.unwrap();
        // One of Prism's own that is called the same isn't imported by this.
        assert_eq!((made.id(), made.copy_of()), ("a", None));
        let world = launcher.game_folder("a").unwrap();
        assert!(world.join("saves/World/level.dat").is_file());
        let told = std::iter::from_fn(|| events.try_recv().ok());
        let mut told = told.filter(|event| matches!(event, HostEvent::GameImport(_)));
        assert!(told.next().is_some());

        let give_up = GiveUp::default();
        give_up.now();
        assert!(
            launcher
                .import_prism_folder(elsewhere, give_up)
                .await
                .is_err()
        );
        let nothing = folders.path().join("nothing");
        let import = launcher.import_prism_folder(nothing, GiveUp::default());
        assert!(import.await.is_err());
        assert_eq!(launcher.list().unwrap().instances.len(), 1);
    }

    #[tokio::test]
    async fn the_chosen_instances_are_copied_and_the_others_are_not() {
        let folders = Folders::new();
        for (id, size) in [("a", 100), ("b", 300), ("c", 5)] {
            write(&folders, id, size);
        }
        let host = folders.host();
        let (launcher, mut events) = (host.launcher(), host.subscribe_events());
        assert_eq!(
            launcher
                .other_game_size(&prism("b"), GiveUp::default())
                .await
                .unwrap(),
            300
        );

        let import = launcher.import_games(ids(&["a", "b"]), GiveUp::default());
        let imported = import.await.unwrap();
        assert!(imported.failed.is_empty(), "{:?}", imported.failed);
        let made: Vec<_> = imported.made.iter().map(|made| made.id()).collect();
        assert_eq!(made, ["a", "b"]);
        let expected = [("a", true), ("b", true), ("c", false)];
        assert_eq!(listed(launcher), expected.map(|(id, on)| (id.into(), on)));
        let world = launcher.game_folder("b").unwrap();
        assert!(world.join("saves/World/level.dat").is_file());

        let told = std::iter::from_fn(|| events.try_recv().ok());
        let told = told.filter_map(|event| match event {
            HostEvent::GameImport(progress) => Some((progress.name, progress.bytes_done)),
            _ => None,
        });
        let expected = [("a", 0), ("a", 100), ("b", 100), ("b", 400)];
        let expected = expected.map(|(name, done)| (name.to_string(), done));
        assert_eq!(told.collect::<Vec<_>>(), expected);
    }

    #[tokio::test]
    async fn one_that_fails_leaves_the_others_to_be_copied() {
        let folders = Folders::new();
        write(&folders, "good", 1);
        write_components(&folders.write_instance("bad", "Bad"), json!([]));
        let host = folders.host();
        let import = host
            .launcher()
            .import_games(ids(&["bad", "../good", "gone", "good"]), GiveUp::default());
        let imported = import.await.unwrap();
        assert_eq!(imported.made.len(), 1);
        let failed = [
            ("../good", ErrorCode::InvalidRequest),
            ("gone", ErrorCode::PrismInstanceMissing),
            ("Bad", ErrorCode::GameVersionMissing),
        ];
        let failed = failed.map(|(name, code)| (name.to_string(), code.key().to_string()));
        assert_eq!(imported.failed, failed);
    }

    #[tokio::test]
    async fn an_import_can_be_given_up() {
        let folders = Folders::new();
        write(&folders, "a", 1);
        let host = folders.host();
        let give_up = GiveUp::default();
        give_up.clone().now();
        let import = host.launcher().import_games(ids(&["a"]), give_up);
        let imported = import.await.unwrap();
        assert!(imported.made.is_empty() && imported.failed.is_empty());
        assert!(host.launcher().list().unwrap().instances.is_empty());
    }

    #[tokio::test]
    async fn the_launcher_stays_until_the_copy_ends() {
        let folders = Folders::new();
        let host = folders.host_with(&[]);
        let launcher = host.launcher();
        assert!(!launcher.is_shown());
        let give_up = GiveUp::default();
        let copying = launcher.copying(&give_up);
        launcher.decide();
        assert!(launcher.is_shown());
        launcher.give_up_copies();
        assert!(give_up.is_asked());
        drop(copying);
        assert!(!launcher.is_shown());
    }

    #[tokio::test]
    async fn without_prism_launcher_there_is_nothing_to_copy() {
        let folders = Folders::new();
        write(&folders, "a", 1);
        folders.use_prism(false);
        let host = folders.host();
        assert_eq!(listed(host.launcher()), []);
        assert!(
            host.launcher()
                .other_game_size(&prism("a"), GiveUp::default())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn minecraft_launchers_profiles_are_copied_too() {
        let folders = Folders::new();
        write(&folders, "a", 1);
        let host = folders.host();
        let launcher = host.launcher();
        let mc_folder = launcher.inner.config.minecraft_folder().unwrap();
        fs::write(mc_folder.join("launcher_profiles.json"), "{").unwrap();
        assert_eq!(listed(launcher), [("a".to_string(), false)], "for now");

        let profile = json!({"name": "Mine", "type": "custom", "lastVersionId": "1.21.1"});
        let profiles = json!({"profiles": {"a": profile}}).to_string();
        fs::write(mc_folder.join("launcher_profiles.json"), profiles).unwrap();
        let prisms = folders.prism_dir.join("instances");
        let away = folders.prism_dir.join("away");
        fs::rename(&prisms, &away).unwrap();
        fs::write(&prisms, "no folder").unwrap();
        assert_eq!(listed(launcher), [("a".to_string(), false)], "only Mine");
        fs::remove_file(&prisms).unwrap();
        fs::rename(&away, &prisms).unwrap();
        fs::create_dir_all(mc_folder.join("saves/World")).unwrap();
        fs::write(mc_folder.join("saves/World/level.dat"), "world").unwrap();
        // The same name in both launchers is two games.
        let id = GameId::Minecraft("a".into());
        let size = launcher.other_game_size(&id, GiveUp::default());
        assert_eq!(size.await.unwrap(), 5);
        let gone = GameId::Minecraft("gone".into());
        let import = launcher.import_games(vec![id.clone(), gone], GiveUp::default());
        let imported = import.await.unwrap();
        assert_eq!(imported.made[0].copy_of(), Some(id));
        let missing = ErrorCode::MinecraftProfileMissing.key().to_string();
        assert_eq!(imported.failed, [("gone".to_string(), missing)]);
        let expected = [("a", false), ("a", true)];
        assert_eq!(listed(launcher), expected.map(|(id, on)| (id.into(), on)));
        let world = launcher.game_folder("Mine").unwrap();
        assert!(world.join("saves/World/level.dat").is_file());
    }
}
