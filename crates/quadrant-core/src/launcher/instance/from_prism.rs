//! Copies of Prism Launcher's instances.
//!
//! A copy has the game folder, the Minecraft version, the loader in the version
//! it has now, and of the options only the memory and the window's size.
//! Arguments, variables and commands stay behind, since an instance runs those
//! as they are and somebody else may have made the one in Prism.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use super::{
    Instance, InstanceLoader, Instances, LoaderVersion, MAX_NAME, NewInstance, folders::Leftover,
};
use crate::{
    Result,
    archive::unpack_prism_instance,
    error::ErrorCode,
    export_parts::is_about_the_past,
    fs::tree::{Links, Tree},
    game_dir::{GameDir, placed},
    give_up::GiveUp,
    launcher::options::InstanceOptions,
    models::GameWindow,
    prism::{self, components::Parts, config::ini_value},
    settings::is_memory,
};

/// An instance of Prism Launcher as a copy would be.
#[derive(Debug, Clone, PartialEq)]
pub struct PrismGame {
    /// The name of its folder.
    pub id: String,
    pub name: String,
    /// Without one it can't be copied.
    pub minecraft_version: Option<String>,
    pub loader: Option<InstanceLoader>,
    /// The modpack of Quadrant that is applied to it, and would be to the copy.
    pub modpack: Option<String>,
    /// Whether its game has more parts than Quadrant can install, such as a jar
    /// mod, which the copy would lack.
    pub loses_parts: bool,
    /// Whether it isn't among Prism's own instances, so that its id says
    /// nothing.
    is_elsewhere: bool,
    folder: PathBuf,
    options: InstanceOptions,
    last_played: Option<DateTime<Utc>>,
    seconds_played: u64,
}

impl PrismGame {
    /// Every instance in `instances_dir` that can be read, by their names.
    pub fn list(instances_dir: &Path, mc_folder: &Path) -> Result<Vec<Self>> {
        let folders = prism::instance_dirs(instances_dir)?.into_iter();
        let games = folders.filter_map(|folder| {
            let game = Self::read(&folder, mc_folder);
            game.inspect_err(|error| {
                log::warn!("Skipping {}: {error:#}", folder.display());
            })
            .ok()
        });
        let mut games: Vec<_> = games.collect();
        games.sort_by_cached_key(|game| (game.name.to_lowercase(), game.id.clone()));
        Ok(games)
    }

    /// The one in `folder`.
    pub fn read(folder: &Path, mc_folder: &Path) -> Result<Self> {
        let id = folder.file_name().unwrap_or_default().to_string_lossy();
        let instance = prism::read_instance(folder, id.to_string(), mc_folder)?;
        let parts = Parts::of(&prism::read_pack_manifest(folder)?)?;
        let config = std::fs::read_to_string(folder.join("instance.cfg"))?;
        let number = |key| -> Option<u64> { ini_value(&config, key)?.parse().ok() };
        let last_played = number("lastLaunchTime").filter(|at| *at > 0);
        Ok(Self {
            name: instance.name,
            minecraft_version: instance.minecraft_version,
            loader: parts.loader.map(|(kind, version)| InstanceLoader {
                kind,
                version: version.map_or(LoaderVersion::Latest, |version| LoaderVersion::Exact {
                    version,
                }),
            }),
            modpack: instance.applied_modpack,
            // Prism keeps the parts that were changed by hand in there.
            loses_parts: parts.has_others || has_files(&folder.join("patches")),
            is_elsewhere: false,
            options: options(&config),
            last_played: last_played
                .and_then(|at| DateTime::from_timestamp_millis(at.try_into().ok()?)),
            seconds_played: number("totalTimePlayed").unwrap_or_default(),
            folder: folder.to_path_buf(),
            id: instance.id,
        })
    }

    /// The same for a folder that isn't in Prism's.
    pub fn from_elsewhere(self) -> Self {
        Self {
            is_elsewhere: true,
            ..self
        }
    }

    /// How many bytes a copy takes. `counted` hears of each file, and ends it by
    /// failing. This can take a while.
    pub fn size(&self, counted: &mut dyn FnMut(u64) -> Result<()>) -> Result<u64> {
        self.with_tree(|tree| tree.map_or(Ok(0), |tree| tree.size(counted)))
    }

    /// Hands `then` what is copied, unless the game never ran.
    fn with_tree<T>(&self, then: impl FnOnce(Option<&Tree>) -> Result<T>) -> Result<T> {
        let game_dir = GameDir::prism(&self.folder);
        // What was unpacked could have anything of the user's copied.
        if self.is_elsewhere && game_dir.root().is_symlink() {
            return Err(ErrorCode::PrismInstanceUnreadable.into());
        }
        let tree = Tree {
            root: game_dir.root(),
            // Somebody else's record says nothing of this computer's modpacks.
            skip: &|path| {
                is_about_the_past(path) || self.is_elsewhere && path == Path::new(placed::FILE)
            },
            // Prism can make instances whose files are links to another one's,
            // and a copy has to outlive both. A modpack stays applied even if
            // it is in there.
            links: if self.is_elsewhere {
                Links::Inside
            } else {
                Links::Without {
                    folder: self.folder.parent().unwrap_or(&self.folder),
                    but: self.modpack.as_ref().map(|_| Path::new("mods")),
                }
            },
            is_lenient: false,
        };
        then(tree.root.is_dir().then_some(&tree))
    }

    fn new_instance(&self) -> Result<NewInstance> {
        let name = self
            .name
            .chars()
            .filter(|character| !character.is_control());
        let name: String = name.take(MAX_NAME).collect();
        Ok(NewInstance {
            name: if name.trim().is_empty() {
                "Prism Launcher".to_string()
            } else {
                name
            },
            minecraft_version: self
                .minecraft_version
                .clone()
                .ok_or(ErrorCode::GameVersionMissing)?,
            loader: self.loader.clone(),
            options: self.options.clone(),
        })
    }
}

/// What its own options in `config` say that are safe to take over.
fn options(config: &str) -> InstanceOptions {
    let is_on = |key| ini_value(config, key).as_deref() == Some("true");
    let number = |key| -> Option<u64> { ini_value(config, key)?.parse().ok() };
    let memory = |key| {
        let megabytes = is_on("OverrideMemory").then(|| number(key)).flatten();
        megabytes.filter(|megabytes| is_memory(&Some(*megabytes)))
    };
    let side = |key| number(key)?.try_into().ok();
    let window = || {
        Some(GameWindow::Size {
            width: side("MinecraftWinWidth")?,
            height: side("MinecraftWinHeight")?,
        })
    };
    let has_size = is_on("OverrideWindow") && !is_on("LaunchMaximized");
    InstanceOptions {
        min_memory: memory("MinMemAlloc"),
        max_memory: memory("MaxMemAlloc"),
        window: has_size
            .then(window)
            .flatten()
            .filter(GameWindow::is_usable),
        ..InstanceOptions::default()
    }
}

fn has_files(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|mut files| files.next().is_some())
}

/// An instance of Prism Launcher that was in an archive. Its files are there for
/// as long as this is kept.
pub struct UnpackedGame {
    pub game: PrismGame,
    _folder: Leftover,
}

impl Instance {
    /// The folder's name of the Prism Launcher instance it is a copy of.
    pub fn prism_instance(&self) -> Option<&str> {
        self.prism_instance.as_deref()
    }
}

impl Instances {
    /// Unpacks the instance that somebody exported from Prism Launcher to
    /// `archive`. This can take a while.
    pub fn unpack_prism(
        &self,
        archive: &Path,
        mc_folder: &Path,
        give_up: &GiveUp,
    ) -> Result<UnpackedGame> {
        let folder = self.lock()?.hidden_folder()?;
        let unpacked = unpack_prism_instance(archive, &folder.folder, give_up)?;
        Ok(UnpackedGame {
            game: PrismGame::read(&unpacked, mc_folder)?.from_elsewhere(),
            _folder: folder,
        })
    }

    /// Makes an instance that is a copy of `game`, which stays as it is.
    /// `copied` hears of the size of each file that was copied, and gives the
    /// import up by failing. This can take a while.
    pub fn import(
        &self,
        game: &PrismGame,
        copied: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<Instance> {
        let mut instance = Instance::new(game.new_instance()?)?;
        instance.prism_instance = (!game.is_elsewhere).then(|| game.id.clone());
        instance.last_played = game.last_played;
        instance.seconds_played = game.seconds_played;

        let partial = self.lock()?.hidden_folder()?;
        let to = GameDir::instance(&partial.folder);
        std::fs::create_dir_all(to.root())?;
        game.with_tree(|tree| tree.map_or(Ok(()), |tree| tree.copy(to.root(), copied)))?;
        self.take_in(partial, instance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{error::user_facing, models::ModLoader};
    use serde_json::json;
    use tempfile::TempDir;

    struct Folders {
        dir: TempDir,
        instances: Instances,
    }

    impl Folders {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let instances = Instances::new(&dir.path().join("data"));
            std::fs::create_dir_all(dir.path().join("mc/modpacks/Alpha")).unwrap();
            Self { dir, instances }
        }

        fn prism(&self) -> PathBuf {
            self.dir.path().join("prism")
        }

        /// Writes the file at `path` in the folder of Prism's instances.
        fn write(&self, path: &str, text: &str) -> PathBuf {
            let path = self.prism().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        }

        fn write_instance(&self, id: &str, config: &str, components: serde_json::Value) {
            self.write(&format!("{id}/instance.cfg"), config);
            let pack = json!({"formatVersion": 1, "components": components});
            self.write(&format!("{id}/mmc-pack.json"), &pack.to_string());
        }

        fn write_vanilla(&self, id: &str) {
            let minecraft = json!([{"uid": "net.minecraft", "version": "1.21.1"}]);
            self.write_instance(id, &format!("name={id}\n"), minecraft);
        }

        fn read(&self, id: &str) -> PrismGame {
            PrismGame::read(&self.prism().join(id), &self.dir.path().join("mc")).unwrap()
        }

        /// The folder of the game after an import.
        fn import(&self, id: &str) -> PathBuf {
            let game = self.read(id);
            let mut size = 0;
            let made = self.instances.import(&game, &mut |bytes| {
                size += bytes;
                Ok(())
            });
            assert_eq!(size, measured(&game), "what was told before");
            let made = self.instances.game_dir(made.unwrap().id()).unwrap();
            made.root().to_path_buf()
        }

        fn made(&self) -> Vec<Instance> {
            self.instances.list().unwrap().instances
        }
    }

    fn measured(game: &PrismGame) -> u64 {
        game.size(&mut |_| Ok(())).unwrap()
    }

    fn text(path: PathBuf) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn a_copy_has_the_game_and_what_belongs_to_it() {
        let folders = Folders::new();
        let config = "[General]\nname=Наш світ\nlastLaunchTime=1797274603377\n\
            totalTimePlayed=255\nOverrideMemory=true\nMinMemAlloc=512\nMaxMemAlloc=6144\n\
            OverrideWindow=true\nMinecraftWinWidth=1280\nMinecraftWinHeight=720\n\
            OverrideJavaArgs=true\nJvmArgs=-javaagent:x.jar\nOverrideCommands=true\n\
            PreLaunchCommand=rm\nWrapperCommand=rm\nOverrideEnv=true\nEnv={\"A\":\"b\"}\n\
            OverrideJavaLocation=true\nJavaPath=/x/java\nJoinServerOnLaunch=true\n";
        let components = json!([
            {"uid": "org.lwjgl3", "version": "3.3.3", "dependencyOnly": true},
            {"uid": "net.minecraft", "version": "1.21.1", "important": true},
            {"uid": "net.fabricmc.intermediary", "version": "1.21.1", "dependencyOnly": true},
            {"uid": "net.fabricmc.fabric-loader", "version": "0.16.9"},
        ]);
        folders.write_instance("a", config, components);
        folders.write("a/minecraft/saves/World/level.dat", "world");
        folders.write("a/minecraft/mods/mod.jar", "a jar");
        folders.write("a/minecraft/config/logs/mod.txt", "on");
        folders.write("a/minecraft/logs/latest.log", "log");
        folders.write("a/minecraft/crash-reports/crash.txt", "why");

        let game = folders.read("a");
        assert!(!game.loses_parts);
        assert_eq!(measured(&game), 12);
        let copy = folders.import("a");

        assert_eq!(text(copy.join("saves/World/level.dat")), "world");
        assert_eq!(text(copy.join("mods/mod.jar")), "a jar");
        assert_eq!(text(copy.join("config/logs/mod.txt")), "on");
        assert!(!copy.join("logs").exists() && !copy.join("crash-reports").exists());
        assert!(
            folders
                .prism()
                .join("a/minecraft/logs/latest.log")
                .is_file()
        );
        let made = &folders.made()[0];
        assert_eq!(made.name, "Наш світ");
        assert_eq!(made.prism_instance(), Some("a"));
        assert_eq!(made.minecraft_version, "1.21.1");
        let loader = made.loader.clone().unwrap();
        assert_eq!(loader.kind, ModLoader::Fabric);
        let version = "0.16.9".to_string();
        assert_eq!(loader.version, LoaderVersion::Exact { version });
        assert_eq!(made.seconds_played, 255);
        assert_eq!(made.last_played.unwrap().timestamp(), 1_797_274_603);
        // Nothing that somebody else could have put there runs here.
        let expected = InstanceOptions {
            min_memory: Some(512),
            max_memory: Some(6144),
            window: Some(GameWindow::Size {
                width: 1280,
                height: 720,
            }),
            ..InstanceOptions::default()
        };
        assert_eq!(made.options, expected);

        let copy = folders.instances.duplicate(made.id(), "b", true).unwrap();
        assert_eq!(copy.prism_instance(), None);
    }

    #[test]
    fn options_count_only_where_prism_uses_them_and_they_can_be_used() {
        for config in [
            "MaxMemAlloc=6144\nMinecraftWinWidth=1280\nMinecraftWinHeight=720\n",
            "OverrideMemory=true\nMaxMemAlloc=1\nMinMemAlloc=x\nOverrideWindow=true\n\
             MinecraftWinWidth=0\nMinecraftWinHeight=720\n",
            "OverrideWindow=true\nLaunchMaximized=true\nMinecraftWinWidth=1280\n\
             MinecraftWinHeight=720\n",
        ] {
            assert_eq!(options(config), InstanceOptions::default(), "{config}");
        }
    }

    #[test]
    fn the_list_says_what_a_copy_would_lack() {
        let folders = Folders::new();
        let minecraft = json!({"uid": "net.minecraft", "version": "1.7.10"});
        let forge = json!({"uid": "net.minecraftforge", "version": "10.13.4.1614"});
        let off = json!({"uid": "net.minecraftforge", "version": "1", "disabled": true});
        let jar_mod = json!({"uid": "org.multimc.jarmod.1", "version": ""});
        folders.write_instance("b", "name=Jar\n", json!([minecraft, forge, jar_mod]));
        folders.write_instance("c", "name=changed\n", json!([minecraft]));
        folders.write("c/patches/net.minecraft.json", "{}");
        folders.write_instance("d", "name=off\n", json!([minecraft, off]));
        folders.write_instance("e", "name=unknown\n", json!([]));
        folders.write_instance("f", "name=Broken\n", json!({}));

        let list = PrismGame::list(&folders.prism(), folders.dir.path()).unwrap();
        let list: Vec<_> = list
            .iter()
            .map(|game| (&game.name[..], game.loader.is_some(), game.loses_parts))
            .collect();
        let expected = [
            ("changed", false, true),
            ("Jar", true, true),
            ("off", false, false),
            ("unknown", false, false),
        ];
        assert_eq!(list, expected);
        let unknown = folders.read("e");
        let refused = folders.instances.import(&unknown, &mut |_| Ok(()));
        let refused = user_facing(refused.unwrap_err()).to_string();
        assert_eq!(refused, "errorGameVersionMissing");
        assert!(folders.made().is_empty());
        let none = PrismGame::list(&folders.prism().join("gone"), folders.dir.path());
        assert!(none.unwrap().is_empty());
    }

    #[test]
    fn one_that_never_ran_has_nothing_to_copy() {
        let folders = Folders::new();
        folders.write_vanilla("a");
        assert_eq!(measured(&folders.read("a")), 0);
        assert!(folders.import("a").is_dir());
    }

    #[test]
    fn an_import_that_is_given_up_leaves_nothing() {
        let folders = Folders::new();
        folders.write_vanilla("a");
        for name in ["1", "2", "3"] {
            folders.write(&format!("a/minecraft/mods/{name}.jar"), "jar");
        }
        let mut copied = 0;
        let given_up = folders.instances.import(&folders.read("a"), &mut |_| {
            copied += 1;
            anyhow::ensure!(copied < 2, "enough");
            Ok(())
        });
        assert_eq!(given_up.unwrap_err().to_string(), "enough");
        assert_eq!(copied, 2);
        let left = std::fs::read_dir(folders.dir.path().join("data/instances"));
        let left: Vec<_> = left.unwrap().map(|entry| entry.unwrap().path()).collect();
        assert!(left.len() == 1 && left[0].ends_with(".instances.lock"));
        assert!(folders.prism().join("a/minecraft/mods/1.jar").is_file());
    }

    #[test]
    fn a_name_that_quadrant_refuses_is_made_to_fit() {
        let folders = Folders::new();
        let long = "Ж".repeat(150);
        for (name, expected) in [
            (long.as_str(), "Ж".repeat(100)),
            ("a\u{7}b", "ab".to_string()),
        ] {
            let minecraft = json!([{"uid": "net.minecraft", "version": "1.21.1"}]);
            folders.write_instance("a", &format!("name={name}\n"), minecraft);
            let game = folders.read("a");
            assert_eq!(game.new_instance().unwrap().name, expected);
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_lead_where_they_did_but_never_into_prisms_folder() {
        use std::os::unix::fs::symlink;

        let folders = Folders::new();
        let elsewhere = folders.dir.path().join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("screenshots")).unwrap();
        let pack = folders.dir.path().join("mc/modpacks/Alpha");
        folders.write_vanilla("a");
        folders.write_vanilla("b");
        folders.write("b/minecraft/saves/World/level.dat", "world");
        folders.write("b/minecraft/servers.dat", "servers");
        let game = folders.prism().join("a/minecraft");
        folders.write("a/minecraft/config/one.txt", "1");
        // To a modpack, to a shared folder, and to something that is gone.
        symlink(&pack, game.join("mods")).unwrap();
        symlink("../../../elsewhere/screenshots", game.join("screenshots")).unwrap();
        symlink("/gone", game.join("gone")).unwrap();
        // Within the game.
        symlink(game.join("config/one.txt"), game.join("config/two.txt")).unwrap();
        // Into another instance, and around.
        let other = folders.prism().join("b/minecraft");
        symlink(other.join("saves"), game.join("saves")).unwrap();
        symlink(other.join("servers.dat"), game.join("servers.dat")).unwrap();
        symlink(&other, other.join("saves/around")).unwrap();

        assert_eq!(folders.read("a").modpack.as_deref(), Some("Alpha"));
        assert_eq!(measured(&folders.read("a")), 1 + 5 + 7);
        let copy = folders.import("a");
        std::fs::remove_dir_all(folders.prism()).unwrap();

        let mc_folder = folders.dir.path().join("mc");
        let made = &folders.made()[0];
        let applied = folders.instances.game_dir(made.id()).unwrap();
        assert_eq!(applied.applied_pack(&mc_folder).as_deref(), Some("Alpha"));
        let shared = copy.join("screenshots").canonicalize().unwrap();
        assert_eq!(
            shared,
            elsewhere.join("screenshots").canonicalize().unwrap()
        );
        assert_eq!(copy.join("gone").read_link().unwrap(), Path::new("/gone"));
        assert_eq!(text(copy.join("config/two.txt")), "1");
        assert!(copy.join("config/two.txt").is_symlink());
        assert_eq!(text(copy.join("saves/World/level.dat")), "world");
        assert_eq!(text(copy.join("servers.dat")), "servers");
        assert!(!copy.join("saves").is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn links_in_what_somebody_else_packed_lead_nowhere_else() {
        use std::os::unix::fs::symlink;

        let folders = Folders::new();
        folders.write_vanilla("a");
        folders.write_vanilla("b");
        let mine = folders.write("b/minecraft/servers.dat", "mine");
        let game = folders.prism().join("a/minecraft");
        folders.write("a/minecraft/config/one.txt", "1");
        symlink("one.txt", game.join("config/two.txt")).unwrap();
        // It would have the resource packs in there taken away again.
        folders.write("a/minecraft/.quadrantContent.json", "{}");
        // To the folder beside it, and to anywhere.
        symlink(&mine, game.join("servers.dat")).unwrap();
        symlink(folders.dir.path(), game.join("screenshots")).unwrap();
        let read = |id: &str| folders.read(id).from_elsewhere();
        assert_eq!(measured(&read("a")), 1);
        let copy = folders.instances.import(&read("a"), &mut |_| Ok(()));
        let copy = folders.instances.game_dir(copy.unwrap().id()).unwrap();
        let text = std::fs::read_to_string(copy.root().join("config/two.txt"));
        assert_eq!(text.unwrap(), "1");
        for name in ["servers.dat", "screenshots", ".quadrantContent.json"] {
            assert!(!copy.root().join(name).is_symlink(), "{name}");
            assert!(!copy.root().join(name).exists(), "{name}");
        }

        std::fs::remove_dir_all(&game).unwrap();
        symlink(folders.prism().join("b/minecraft"), &game).unwrap();
        let copy = folders.instances.import(&read("a"), &mut |_| Ok(()));
        assert!(copy.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_modpack_stays_applied_wherever_minecrafts_folder_is() {
        use std::os::unix::fs::symlink;

        let folders = Folders::new();
        folders.write_vanilla("a");
        folders.write_vanilla("b");
        // Minecraft's folder is the one of another instance, or its own.
        for mc in ["b", "a"] {
            let mc_folder = folders.prism().join(mc).join("minecraft");
            let pack = mc_folder.join("modpacks/Alpha");
            std::fs::create_dir_all(&pack).unwrap();
            let mods = folders.prism().join("a/minecraft/mods");
            std::fs::create_dir_all(mods.parent().unwrap()).unwrap();
            let _ = std::fs::remove_file(&mods);
            symlink(&pack, &mods).unwrap();

            let game = PrismGame::read(&folders.prism().join("a"), &mc_folder).unwrap();
            let made = folders.instances.import(&game, &mut |_| Ok(())).unwrap();
            let copy = folders.instances.duplicate(made.id(), "c", true).unwrap();
            for id in [made.id(), copy.id()] {
                let game_dir = folders.instances.game_dir(id).unwrap();
                assert_eq!(game_dir.applied_pack(&mc_folder).as_deref(), Some("Alpha"));
            }
        }
    }
}
