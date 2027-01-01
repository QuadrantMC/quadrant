//! Instances and the folder they are kept in: `<data_dir>/instances/<id>` has
//! an `instance.json`, the game's own folder `minecraft`, `setups.json`, which has
//! what its worlds were played with (see `worlds::played_with`), and `run`, where
//! the host keeps what it knows of the last start.

mod bindings;
mod deleted;
pub(super) mod folders;
mod from_minecraft;
mod from_prism;
mod given;
mod journal;
mod moving;
mod other_game;
mod place;
mod prepared;
mod stand_in;

use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::{java::WrongJava, options::InstanceOptions, worlds};
use crate::{
    Result,
    error::ErrorCode,
    export_parts::is_about_the_past,
    fs::{
        is_portable_file_name,
        tree::{Links, Tree},
    },
    game_dir::GameDir,
    models::ModLoader,
    pack_dir::{PackDir, lock_packs},
};
use folders::Leftover;
pub use moving::{MovePlan, Moved, OnCopied, Usage};
pub use other_game::{GameId, OtherGame};
pub use place::Chosen;
use place::free_id;
pub use prepared::PreparedInstance;
pub use stand_in::{ModSearch, SearchSize};

const FILE: &str = "instance.json";
const RUN: &str = "run";
/// The version of the file that this Quadrant writes. A higher one is from a
/// later Quadrant that changed what a field means, and isn't touched.
const FORMAT: u32 = 1;
const MAX_NAME: usize = 100;

/// Which version of a loader an instance runs.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum LoaderVersion {
    /// The newest one for the Minecraft version, looked for at every start.
    #[default]
    Latest,
    /// The newest one that the loader's makers recommend.
    Recommended,
    Exact {
        version: String,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstanceLoader {
    #[serde(rename = "type")]
    pub kind: ModLoader,
    #[serde(default)]
    pub version: LoaderVersion,
}

/// One instance, as its file has it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    format: u32,
    /// The name of its folder, which stays when the name changes.
    #[serde(skip)]
    id: String,
    pub name: String,
    pub minecraft_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader: Option<InstanceLoader>,
    /// The modpacks that are always played with this instance, whichever of
    /// them is applied now. See [`Instances::bind`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    bound_modpacks: Vec<String>,
    /// The address of each modpack's server that is or was in the game's list.
    /// See [`Instances::give_server`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    given_servers: BTreeMap<String, String>,
    /// The id of the Minecraft account that plays it, where that isn't the
    /// default one. It is on this computer only, and may not be connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<Uuid>,
    #[serde(default)]
    pub options: InstanceOptions,
    /// The folder's name of the Prism Launcher instance it was copied from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prism_instance: Option<String>,
    /// The key of the Minecraft Launcher profile it was copied from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    minecraft_profile: Option<String>,
    /// For a temporary one, the id of the instance that is searched in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stands_in_for: Option<String>,
    /// The Java that the user wants although it isn't the right one. Another
    /// one, or another Minecraft version, is asked about again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_java: Option<WrongJava>,
    pub created: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played: Option<DateTime<Utc>>,
    #[serde(default)]
    pub seconds_played: u64,
    /// What a later Quadrant wrote and this one doesn't know.
    #[serde(flatten)]
    others: Map<String, Value>,
}

impl Instance {
    /// One that has no id yet.
    fn new(new: NewInstance) -> Result<Self> {
        let instance = Self {
            format: FORMAT,
            id: String::new(),
            name: new.name.trim().to_string(),
            minecraft_version: new.minecraft_version,
            loader: new.loader,
            bound_modpacks: Vec::new(),
            given_servers: BTreeMap::new(),
            account: None,
            options: new.options,
            prism_instance: None,
            minecraft_profile: None,
            stands_in_for: None,
            accepted_java: None,
            created: Utc::now(),
            last_played: None,
            seconds_played: 0,
            others: Map::new(),
        };
        instance.check()?;
        Ok(instance)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn bound_modpacks(&self) -> &[String] {
        &self.bound_modpacks
    }

    pub fn is_bound_to(&self, pack: &str) -> bool {
        self.bound_modpacks.iter().any(|bound| bound == pack)
    }

    /// Counts a game that ran from `started` for `seconds`, unless that was to
    /// find a broken mod.
    pub fn played(&mut self, started: DateTime<Utc>, seconds: u64) {
        if self.stands_in_for.is_some() {
            return;
        }
        self.last_played = Some(self.last_played.map_or(started, |last| last.max(started)));
        self.seconds_played = self.seconds_played.saturating_add(seconds);
    }

    fn check(&self) -> Result<()> {
        let length = self.name.trim().chars().count();
        if length == 0 || length > MAX_NAME || self.name.contains(char::is_control) {
            return Err(ErrorCode::InvalidInstanceName.into());
        }
        // It becomes a folder among the versions.
        if !is_portable_file_name(&self.minecraft_version) {
            return Err(ErrorCode::GameVersionMissing.into());
        }
        self.options.check()
    }
}

/// What a new instance is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewInstance {
    pub name: String,
    pub minecraft_version: String,
    pub loader: Option<InstanceLoader>,
    pub options: InstanceOptions,
}

/// All instances of a data folder.
#[derive(Clone)]
pub struct Instances {
    default: PathBuf,
    chosen: Option<Chosen>,
}

/// The instances of a folder.
#[derive(Debug, Clone, Default)]
pub struct InstanceList {
    /// By their names.
    pub instances: Vec<Instance>,
    /// The ids of those whose file can't be read.
    pub unreadable: Vec<String>,
    /// The temporary ones to find a broken mod in, which aren't shown as
    /// instances. See [`Instance::stands_in_for`].
    pub stand_ins: Vec<Instance>,
}

impl InstanceList {
    /// Every folder with a game that could run.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        let readable = self.instances.iter().chain(&self.stand_ins);
        let unreadable = self.unreadable.iter().map(String::as_str);
        readable.map(Instance::id).chain(unreadable)
    }
}

impl Instances {
    /// The folder of an instance that exists.
    pub fn folder(&self, id: &str) -> Result<PathBuf> {
        let missing = || anyhow::Error::from(ErrorCode::InstanceMissing);
        if !is_portable_file_name(id) || id.starts_with('.') {
            return Err(missing());
        }
        let folder = self.root()?.join(id);
        if !folder.join(FILE).is_file() {
            return Err(missing());
        }
        Ok(folder)
    }

    pub fn game_dir(&self, id: &str) -> Result<GameDir> {
        Ok(GameDir::instance(&self.folder(id)?))
    }

    /// Where the host keeps what is about one start of the instance. A copy of
    /// the instance goes without it.
    pub fn run_folder(&self, id: &str) -> Result<PathBuf> {
        Ok(self.folder(id)?.join(RUN))
    }

    /// The instances that the modpack `pack` of `mc_folder` is applied to.
    pub fn running_pack(&self, mc_folder: &Path, pack: &str) -> Result<Vec<String>> {
        if let Err(error) = self.root() {
            log::warn!("No instance has {pack:?}: {error:#}");
            return Ok(Vec::new());
        }
        let mut ids = self.ids()?;
        ids.retain(|id| {
            let applied = self
                .game_dir(id)
                .ok()
                .and_then(|dir| dir.applied_pack(mc_folder));
            applied.as_deref() == Some(pack)
        });
        ids.sort();
        Ok(ids)
    }

    pub fn list(&self) -> Result<InstanceList> {
        let mut list = InstanceList::default();
        for id in self.ids()? {
            match self.get(&id) {
                Ok(instance) if instance.stands_in_for.is_some() => list.stand_ins.push(instance),
                Ok(instance) => list.instances.push(instance),
                Err(error) => {
                    log::warn!("The instance {id:?} can't be read: {error:#}");
                    list.unreadable.push(id);
                }
            }
        }
        list.instances
            .sort_by_cached_key(|instance| (instance.name.to_lowercase(), instance.id.clone()));
        list.unreadable.sort();
        Ok(list)
    }

    fn ids(&self) -> Result<Vec<String>> {
        let root = self.root()?;
        if journal::is_moving(&root) {
            drop(self.lock()?);
        }
        let entries = match std::fs::read_dir(self.root()?) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let names = entries
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok());
        Ok(names.filter(|name| self.folder(name).is_ok()).collect())
    }

    pub fn get(&self, id: &str) -> Result<Instance> {
        let text = std::fs::read(self.folder(id)?.join(FILE))?;
        let mut instance: Instance =
            serde_json::from_slice(&text).context(ErrorCode::InstanceUnreadable)?;
        if instance.format > FORMAT {
            return Err(ErrorCode::InstanceUnreadable.into());
        }
        instance.id = id.to_string();
        Ok(instance)
    }

    pub fn create(&self, new: NewInstance) -> Result<Instance> {
        let lock = self.lock()?;
        let mut instance = Instance::new(new)?;
        instance.id = free_id(&lock.root, &instance.name)?;
        let folder = lock.root.join(&instance.id);
        std::fs::create_dir_all(GameDir::instance(&folder).root())?;
        lock.write(&instance)?;
        log::info!("Created the instance {:?}", instance.id);
        Ok(instance)
    }

    /// Makes `change` in the instance as it is on the disk now.
    pub fn edit(&self, id: &str, change: impl FnOnce(&mut Instance)) -> Result<Instance> {
        let lock = self.lock()?;
        let mut instance = self.get(id)?;
        change(&mut instance);
        instance.name = instance.name.trim().to_string();
        instance.check()?;
        lock.write(&instance)?;
        Ok(instance)
    }

    /// A copy called `name` with the same mods and options, and `with_worlds`
    /// the same worlds. A modpack that is applied is applied to the copy too,
    /// but those bound to it stay with the original. This can take a while.
    pub fn duplicate(&self, id: &str, name: &str, with_worlds: bool) -> Result<Instance> {
        let from = self.folder(id)?;
        let mut copy = self.get(id)?;
        copy.name = name.trim().to_string();
        copy.created = Utc::now();
        copy.last_played = None;
        copy.seconds_played = 0;
        copy.bound_modpacks.clear();
        copy.set_copy_of(None);
        copy.check()?;

        // Copied under a name that is no instance yet, and without the lock,
        // so that others can change theirs meanwhile.
        let partial = self.lock()?.hidden_folder()?;
        let tree = Tree {
            root: &from,
            skip: &|path| {
                path == Path::new(FILE)
                    || path == Path::new(RUN)
                    || path.strip_prefix("minecraft").is_ok_and(|path| {
                        let is_worlds = ["saves", "backups"].map(Path::new).contains(&path);
                        // Those of the worlds that the copy is made from stay there.
                        let is_automatic = path == worlds::backups::automatic_folder();
                        is_about_the_past(path) || is_automatic || is_worlds && !with_worlds
                    })
            },
            links: Links::Same,
            never: &[],
            is_lenient: false,
        };
        tree.copy(&partial.folder, &mut |_| Ok(()))?;
        self.take_in(partial, copy)
    }

    /// Makes the folder `partial` the instance `new`, which gets its id here.
    fn take_in(&self, partial: Leftover, mut new: Instance) -> Result<Instance> {
        let lock = self.lock()?;
        let wanted = match new.stands_in_for {
            Some(_) => stand_in::NAME,
            None => &new.name,
        };
        new.id = free_id(&lock.root, wanted)?;
        std::fs::write(partial.folder.join(FILE), serde_json::to_vec_pretty(&new)?)?;
        std::fs::rename(&partial.folder, lock.root.join(&new.id))?;
        Ok(new)
    }

    /// Deletes what a copy or a deletion that was cut short has left, which is
    /// also what another program had open. This can take a while.
    pub fn delete_leftovers(&self) -> Result<()> {
        if !self.root()?.is_dir() {
            return Ok(());
        }
        let lock = self.lock()?;
        // One whose lock is taken is in use.
        let leftovers = self.leftovers(&lock.root)?.into_iter();
        let leftovers: Vec<_> = leftovers.flatten().collect();
        // Nobody has to wait for the rest.
        drop(lock);
        drop(leftovers);
        Ok(())
    }

    /// What was cut short in `root`, whose lock is held, and errors for what
    /// somebody still works on.
    fn leftovers(&self, root: &Path) -> Result<Vec<std::io::Result<Leftover>>> {
        let entries = std::fs::read_dir(root)?.flatten();
        let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
        let names: BTreeSet<_> = names
            .filter_map(|name| {
                let name = name.strip_prefix('.')?;
                let name = name.strip_suffix(".lock").unwrap_or(name);
                uuid::Uuid::try_parse(name).ok()?;
                Some(name.to_string())
            })
            .collect();
        let names = names.iter();
        Ok(names.map(|name| Leftover::take(root, name)).collect())
    }

    /// Makes the instance run the modpack `pack` of `mc_folder`. Its own mods
    /// are set aside until [`Self::detach_modpack`].
    pub fn apply_modpack(&self, id: &str, mc_folder: &Path, pack: &str) -> Result<()> {
        let game_dir = self.game_dir(id)?;
        let pack = PackDir::open(mc_folder, pack)?;
        game_dir.link(&pack.lock()?, &pack)
    }

    /// Has the instance find its modpack, which is called `pack` now. That is safe
    /// while its game runs, as nothing else changes.
    pub fn follow_modpack(&self, id: &str, mc_folder: &Path, pack: &str) -> Result<()> {
        let game_dir = self.game_dir(id)?;
        let pack = PackDir::open(mc_folder, pack)?;
        game_dir.link_mods(&pack.lock_as_it_is()?, &pack)
    }

    /// Gives the instance its own `mods` folder back.
    pub fn detach_modpack(&self, id: &str, mc_folder: &Path) -> Result<()> {
        let game_dir = self.game_dir(id)?;
        let lock = lock_packs(mc_folder)?;
        game_dir.unlink(&lock)?;
        std::fs::create_dir_all(game_dir.root())?;
        game_dir.restore_mods(&lock)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::user_facing;
    use serde_json::json;
    use tempfile::{TempDir, tempdir};

    fn new(name: &str) -> NewInstance {
        NewInstance {
            name: name.to_string(),
            minecraft_version: "1.21.1".to_string(),
            loader: Some(InstanceLoader {
                kind: ModLoader::Fabric,
                version: LoaderVersion::Latest,
            }),
            options: InstanceOptions::default(),
        }
    }

    fn instances() -> (TempDir, Instances) {
        let dir = tempdir().unwrap();
        let instances = Instances::new(dir.path());
        (dir, instances)
    }

    fn code<T: std::fmt::Debug>(result: Result<T>) -> String {
        user_facing(result.unwrap_err()).to_string()
    }

    #[test]
    fn a_folder_is_named_after_the_instance_and_stays() {
        let (_dir, instances) = instances();
        assert!(instances.list().unwrap().instances.is_empty());
        for (name, id) in [
            ("My World 1.21", "My-World-1.21"),
            ("my world 1.21", "my-world-1.21-2"),
            ("Виживання", "instance"),
            ("../..", "instance-2"),
            ("CON", "instance-3"),
            ("a / b", "a-b"),
        ] {
            assert_eq!(instances.create(new(name)).unwrap().id(), id);
            assert!(instances.game_dir(id).unwrap().root().is_dir());
        }
        for name in ["", "  ", "a\nb", &"a".repeat(101)] {
            assert_eq!(
                code(instances.create(new(name))),
                "errorInvalidInstanceName"
            );
        }
        let renamed = instances.edit("a-b", |instance| instance.name = " Other ".into());
        assert_eq!(renamed.unwrap().id(), "a-b");
        assert_eq!(instances.get("a-b").unwrap().name, "Other");
        let list = instances.list().unwrap();
        let names: Vec<_> = list
            .instances
            .iter()
            .map(|instance| &instance.name[..])
            .collect();
        assert_eq!(names[..2], ["../..", "CON"]);
        assert_eq!(names.len(), 6);
    }

    #[test]
    fn what_a_later_quadrant_wrote_is_kept_or_left_alone() {
        let (dir, instances) = instances();
        let id = instances.create(new("a")).unwrap().id;
        let path = dir.path().join("instances").join(&id).join(FILE);
        let read = || serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap();
        let mut file = read();
        file["icon"] = json!("cat");
        std::fs::write(&path, file.to_string()).unwrap();
        let started = Utc::now();
        instances
            .edit(&id, |instance| instance.played(started, 90))
            .unwrap();
        assert_eq!(read()["icon"], "cat");
        assert_eq!(read()["secondsPlayed"], 90);
        assert_eq!(
            read()["loader"],
            json!({"type": "Fabric", "version": {"kind": "latest"}})
        );

        file["format"] = json!(2);
        for text in [file.to_string(), "{".to_string()] {
            std::fs::write(&path, &text).unwrap();
            assert_eq!(code(instances.edit(&id, |_| {})), "errorInstanceUnreadable");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            assert_eq!(instances.list().unwrap().unreadable, ["a"]);
        }
    }

    #[test]
    fn its_minecraft_account_is_named_only_when_one_was_chosen() {
        let (dir, instances) = instances();
        let id = instances.create(new("a")).unwrap().id;
        let path = dir.path().join("instances").join(&id).join(FILE);
        let read = || serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(read().get("account"), None);
        let notch: Uuid = "069a79f4-44e9-4726-a5be-fca90e38aaf5".parse().unwrap();
        instances
            .edit(&id, |instance| instance.account = Some(notch))
            .unwrap();
        assert_eq!(read()["account"], notch.to_string());
        let copy = instances.duplicate(&id, "b", true).unwrap();
        assert_eq!(instances.get(copy.id()).unwrap().account, Some(notch));
    }

    #[test]
    fn automatic_backups_stay_with_the_worlds_they_are_of() {
        let (dir, instances) = instances();
        let id = instances.create(new("a")).unwrap().id;
        let backups = |id: &str| {
            dir.path()
                .join("instances")
                .join(id)
                .join("minecraft/backups")
        };
        std::fs::create_dir_all(backups(&id).join("automatic")).unwrap();
        for name in ["own.zip", "automatic/a.zip"] {
            std::fs::write(backups(&id).join(name), "").unwrap();
        }
        let copy = instances.duplicate(&id, "b", true).unwrap();
        assert!(backups(copy.id()).join("own.zip").is_file());
        assert!(!backups(copy.id()).join("automatic").exists());
    }

    #[test]
    fn an_id_can_not_lead_elsewhere() {
        let (dir, instances) = instances();
        instances.create(new("a")).unwrap();
        std::fs::write(dir.path().join(FILE), "{}").unwrap();
        for id in ["..", "", "b", "a/../a", "."] {
            assert_eq!(code(instances.get(id)), "errorInstanceMissing", "{id:?}");
            assert_eq!(code(instances.delete(id)), "errorInstanceMissing", "{id:?}");
        }
    }

    #[test]
    fn what_was_cut_short_is_deleted_later() {
        let (dir, instances) = instances();
        instances.delete_leftovers().unwrap();
        instances.create(new("a")).unwrap();
        let folder = dir.path().join("instances");
        let in_use = instances.lock().unwrap().hidden_folder().unwrap();
        let left = folder.join(".0123456789abcdef0123456789abcdef");
        for hidden in [&in_use.folder, &left] {
            std::fs::create_dir_all(hidden.join("minecraft/saves")).unwrap();
        }
        std::fs::create_dir(folder.join(".mine")).unwrap();
        instances.delete_leftovers().unwrap();
        assert!(in_use.folder.is_dir() && !left.exists());
        assert!(folder.join(".mine").is_dir() && instances.get("a").is_ok());
        drop(in_use);
        // `.mine`, the instance and the lock.
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_modpack_is_applied_and_survives_its_instance() {
        let (dir, instances) = instances();
        let mc_folder = dir.path().join(".minecraft");
        let pack = crate::models::modpack_path(&mc_folder, "alpha");
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(pack.join("mod.jar"), "jar").unwrap();
        let id = instances.create(new("a")).unwrap().id;
        let game = instances.game_dir(&id).unwrap().root().to_path_buf();
        std::fs::create_dir_all(game.join("mods")).unwrap();
        std::fs::write(game.join("mods/own.jar"), "own").unwrap();
        std::fs::create_dir_all(game.join("saves/World")).unwrap();
        std::fs::write(game.join("saves/World/level.dat"), "world").unwrap();
        std::fs::create_dir_all(game.join("logs")).unwrap();

        instances.apply_modpack(&id, &mc_folder, "alpha").unwrap();
        let running = |pack| instances.running_pack(&mc_folder, pack).unwrap();
        assert_eq!(running("alpha"), ["a"]);
        assert!(running("beta").is_empty());
        std::fs::create_dir_all(instances.run_folder(&id).unwrap()).unwrap();
        let applied = |id: &str| instances.game_dir(id).unwrap().applied_pack(&mc_folder);
        assert_eq!(applied(&id).as_deref(), Some("alpha"));
        assert_eq!(
            code(instances.apply_modpack(&id, &mc_folder, "beta")),
            "errorModpackMissing"
        );

        let copy = instances.duplicate(&id, "Copy", true).unwrap();
        assert_eq!(applied(copy.id()).as_deref(), Some("alpha"));
        let copied = instances.game_dir(copy.id()).unwrap().root().to_path_buf();
        assert_eq!(
            std::fs::read(copied.join("saves/World/level.dat")).unwrap(),
            b"world"
        );
        assert!(!copied.join("logs").exists());
        assert!(!instances.run_folder(copy.id()).unwrap().exists());
        instances.bind("alpha", Some(copy.id())).unwrap();
        let deleted = instances.delete(copy.id()).unwrap();
        assert_eq!(deleted.name, "Copy");
        assert!(pack.join("mod.jar").is_file());
        assert_eq!(code(instances.get(copy.id())), "errorInstanceMissing");
        instances.delete_leftovers().unwrap();
        // What was deleted keeps its id, and what is bound now stays so.
        assert_eq!(instances.create(new("Copy")).unwrap().id(), "Copy-2");
        instances.bind("alpha", Some("Copy-2")).unwrap();
        assert_eq!(instances.restore(&deleted.id).unwrap(), "Copy");
        assert_eq!(applied("Copy").as_deref(), Some("alpha"));
        assert!(copied.join("saves/World/level.dat").is_file());
        assert!(instances.get("Copy").unwrap().bound_modpacks().is_empty());
        instances.erase("Copy").unwrap();
        instances.erase("Copy-2").unwrap();
        assert!(instances.recently_deleted().unwrap().list().is_empty());

        instances.detach_modpack(&id, &mc_folder).unwrap();
        assert_eq!(applied(&id), None);
        assert!(game.join("mods/own.jar").is_file());
        let left = std::fs::read_dir(dir.path().join("instances"))
            .unwrap()
            .count();
        assert_eq!(left, 3, "the instance, the lock and what was deleted");
    }
}
