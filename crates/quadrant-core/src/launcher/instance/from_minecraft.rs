//! Minecraft Launcher's profiles, read for a copy.
//!
//! A profile names a version and the folder that it runs in, which is the
//! Minecraft folder unless the user chose another one. So several profiles can
//! have the same worlds and mods, and each copy gets all of them.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, de::DeserializeOwned};

use super::{
    InstanceLoader, LoaderVersion,
    other_game::{GameFiles, GameId, OtherGame},
};
use crate::{
    Result,
    config::home_dir,
    error::ErrorCode,
    fs::is_portable_file_name,
    game_dir::GameDir,
    launcher::options::{InstanceOptions, megabytes, split_arguments},
    models::{GameWindow, ModLoader},
    settings::is_memory,
};

/// The second is the one from the Microsoft Store.
const FILES: [&str; 2] = [
    "launcher_profiles.json",
    "launcher_profiles_microsoft_store.json",
];

/// What the Minecraft folder has besides the game's own files: what the
/// launcher installs and keeps, and Quadrant's modpacks.
const NOT_THE_GAMES: [&str; 8] = [
    "assets",
    "bin",
    "libraries",
    "modpacks",
    "runtime",
    "versions",
    "webcache",
    "webcache2",
];

#[derive(Deserialize)]
struct ProfilesFile {
    profiles: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "type")]
    kind: String,
    last_version_id: String,
    last_used: Option<DateTime<Utc>>,
    game_dir: Option<PathBuf>,
    java_args: Option<String>,
    resolution: Option<Resolution>,
}

#[derive(Deserialize)]
struct Resolution {
    width: u32,
    height: u32,
}

impl Profile {
    /// The one that the user chose for it.
    fn own_folder(&self) -> Option<&Path> {
        let folder = self.game_dir.as_deref();
        folder.filter(|folder| folder.is_absolute())
    }

    fn last_used(&self) -> Option<DateTime<Utc>> {
        // The launcher writes 1970 for never.
        self.last_used.filter(|at| at.timestamp() > 0)
    }

    /// Whether it is one of the two that the launcher makes itself.
    fn is_built_in(&self) -> bool {
        matches!(&self.kind[..], "latest-release" | "latest-snapshot")
    }

    fn name(&self) -> String {
        // The launcher leaves these to be translated.
        match &self.kind[..] {
            _ if !self.name.trim().is_empty() => self.name.clone(),
            "latest-release" => "Latest release".to_string(),
            "latest-snapshot" => "Latest snapshot".to_string(),
            _ => self.last_version_id.clone(),
        }
    }

    fn options(&self) -> InstanceOptions {
        let arguments = self.java_args.as_deref().unwrap_or_default();
        let arguments = split_arguments(arguments).unwrap_or_default();
        let memory = |start| {
            // Java goes by the last one.
            let mut sizes = arguments.iter().rev();
            let size = sizes.find_map(|argument| argument.strip_prefix(start));
            megabytes(size?).filter(|megabytes| is_memory(&Some(*megabytes)))
        };
        let window = self.resolution.as_ref().map(|size| GameWindow::Size {
            width: size.width,
            height: size.height,
        });
        InstanceOptions {
            min_memory: memory("-Xms"),
            max_memory: memory("-Xmx"),
            window: window.filter(GameWindow::is_usable),
            ..InstanceOptions::default()
        }
    }
}

impl OtherGame {
    /// Every profile of the launcher whose folder is `mc_folder`, by their
    /// names. One that the launcher made itself is only there once it was
    /// played. `instances` is the folder of Quadrant's own, which no copy has.
    pub fn all_of_minecraft(mc_folder: &Path, instances: &Path) -> Result<Vec<Self>> {
        let mut profiles: Vec<_> = profiles(mc_folder)?.into_iter().collect();
        profiles.retain(|(_, profile)| !profile.is_built_in() || profile.last_used().is_some());
        profiles.sort_by_key(|(_, profile)| std::cmp::Reverse(profile.last_used()));
        let places = Places {
            mc_folder: real(mc_folder),
            instances: real(instances),
            profiles: profiles
                .iter()
                .filter_map(|(_, profile)| profile.own_folder())
                .map(real)
                .collect(),
        };

        let versions = Versions::of(mc_folder);
        let mut played_in: HashMap<PathBuf, String> = HashMap::new();
        let games = profiles.into_iter().map(|(key, profile)| {
            let root = profile.own_folder().unwrap_or(mc_folder);
            let game = versions.read(&profile.last_version_id);
            let name = profile.name();
            let folder = real(root);
            let was_played = profile.last_used().is_some();
            let refused = if places.is_too_wide(&folder) {
                Some(ErrorCode::GameFolderTooWide)
            } else {
                // Before the first time it isn't there yet.
                (was_played && !folder.is_dir()).then_some(ErrorCode::GameFolderMissing)
            };
            let mut game = Self {
                source: Some(GameId::Minecraft(key)),
                name,
                minecraft_version: game.minecraft,
                loader: game.loader,
                modpack: GameDir::minecraft(root).applied_pack(mc_folder),
                loses_parts: game.has_others,
                sharing_with: None,
                files: GameFiles {
                    left_out: places.left_out(&folder),
                    never: places.never(&folder),
                    without: root.to_path_buf(),
                    root: root.to_path_buf(),
                    refused,
                },
                options: profile.options(),
                last_played: profile.last_used(),
                seconds_played: 0,
            };
            // The worlds of one that can't be copied come with another.
            if game.obstacle().is_none() {
                game.sharing_with = played_in.get(&folder).cloned();
                played_in.entry(folder).or_insert_with(|| game.name.clone());
            }
            game
        });
        let mut games: Vec<_> = games.collect();
        games.sort_by_cached_key(|game| game.name.to_lowercase());
        Ok(games)
    }
}

/// `folder` without links in it, as the same one can be named in many ways.
fn real(folder: &Path) -> PathBuf {
    let real = folder.canonicalize();
    real.unwrap_or_else(|_| folder.to_path_buf())
}

/// The folders that a profile's can be around, each without links in it.
struct Places {
    mc_folder: PathBuf,
    /// Quadrant's own, which no copy has.
    instances: PathBuf,
    /// Those that the user chose for profiles.
    profiles: Vec<PathBuf>,
}

impl Places {
    /// Whether `root` is no game's own folder, but one around others. A copy
    /// would have the user's files, and who is signed in.
    fn is_too_wide(&self, root: &Path) -> bool {
        let home = home_dir().map(|home| real(&home));
        root.parent().is_none()
            || home.is_some_and(|home| home.starts_with(root))
            || root != self.mc_folder
                && [&self.mc_folder, &self.instances]
                    .iter()
                    .any(|folder| folder.starts_with(root))
            || root == self.instances
    }

    /// What of `root` a copy goes without.
    fn left_out(&self, root: &Path) -> Vec<PathBuf> {
        let others = self.profiles.iter().chain([&self.instances]);
        let inside = others.filter_map(|other| {
            let path = other.strip_prefix(root).ok()?;
            (!path.as_os_str().is_empty()).then(|| path.to_path_buf())
        });
        let mut left_out: Vec<_> = inside.collect();
        // There can be another one's than the one whose profiles these are.
        if root == self.mc_folder || FILES.iter().any(|name| root.join(name).exists()) {
            left_out.extend(NOT_THE_GAMES.map(PathBuf::from));
        }
        left_out
    }

    /// What no copy of `root` has, wherever it is.
    fn never(&self, root: &Path) -> Vec<PathBuf> {
        let mut never = launchers_own(&self.mc_folder);
        never.extend(launchers_own(root));
        // A profile can also play in one of them.
        if !root.starts_with(&self.instances) {
            never.push(self.instances.clone());
        }
        never
    }
}

/// The files in `folder` that the launcher keeps for itself. Who is signed in
/// is in some of them.
pub(super) fn launchers_own(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(real(folder)).into_iter().flatten();
    let entries = entries.flatten().filter(|entry| {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        name.starts_with("launcher_") || name == "clientid.txt"
    });
    entries.map(|entry| entry.path()).collect()
}

/// By their keys. A profile that can't be read doesn't hide the others.
fn profiles(mc_folder: &Path) -> Result<BTreeMap<String, Profile>> {
    let mut all: BTreeMap<String, Profile> = BTreeMap::new();
    for path in FILES.map(|name| mc_folder.join(name)) {
        if !path.is_file() {
            continue;
        }
        let file: ProfilesFile = serde_json::from_slice(&std::fs::read(&path)?)?;
        for (key, profile) in file.profiles {
            let profile = match serde_json::from_value::<Profile>(profile) {
                Ok(profile) => profile,
                Err(error) => {
                    log::warn!("Skipping the profile {key:?}: {error}");
                    continue;
                }
            };
            let known = all.get(&key);
            if known.is_none_or(|known| known.last_used() < profile.last_used()) {
                all.insert(key, profile);
            }
        }
    }
    Ok(all)
}

/// What a version of the launcher is made of.
#[derive(Default, Debug, PartialEq)]
struct Game {
    minecraft: Option<String>,
    loader: Option<InstanceLoader>,
    /// Whether there is more, such as OptiFine.
    has_others: bool,
}

/// The versions that the launcher has installed or knows of.
struct Versions {
    folder: PathBuf,
    /// Mojang's list as the launcher got it last.
    list: Option<VersionList>,
}

#[derive(Deserialize)]
struct VersionList {
    latest: HashMap<String, String>,
    versions: Vec<ListedVersion>,
}

#[derive(Deserialize)]
struct ListedVersion {
    id: String,
}

/// The part of a version file that says what it is.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct VersionFile {
    inherits_from: Option<String>,
    libraries: Vec<Library>,
    arguments: Arguments,
}

#[derive(Deserialize)]
struct Library {
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Arguments {
    game: Vec<serde_json::Value>,
}

impl Versions {
    fn of(mc_folder: &Path) -> Self {
        let folder = mc_folder.join("versions");
        Self {
            list: read(&folder.join("version_manifest_v2.json")),
            folder,
        }
    }

    fn is_minecraft(&self, id: &str) -> bool {
        match &self.list {
            Some(list) => list.versions.iter().any(|version| version.id == id),
            // A release, which is only numbers.
            None => id.split('.').all(|part| part.parse::<u32>().is_ok()),
        }
    }

    fn read(&self, id: &str) -> Game {
        let id = match id.strip_prefix("latest-") {
            Some(kind) => match self.list.as_ref().and_then(|list| list.latest.get(kind)) {
                Some(latest) => latest,
                None => return Game::default(),
            },
            None => id,
        };
        if self.is_minecraft(id) {
            return Game {
                minecraft: Some(id.to_string()),
                ..Game::default()
            };
        }
        let file = self.file(id).unwrap_or_default();
        let found = loader(id, &file);
        let has_others = found.is_none()
            || file.libraries.iter().any(|library| {
                let name = library.name.to_lowercase();
                name.starts_with("optifine:") || name.starts_with("com.mumfrey:liteloader")
            });
        let (loader, stated) = found.unzip();
        // Installers of the past wrote a file that stands by itself.
        let base = file.inherits_from.or(stated.flatten());
        Game {
            minecraft: base.filter(|base| self.is_minecraft(base)),
            loader,
            has_others,
        }
    }

    fn file(&self, id: &str) -> Option<VersionFile> {
        if !is_portable_file_name(id) {
            return None;
        }
        read(&self.folder.join(id).join(format!("{id}.json")))
    }
}

/// The loader of the version `id`, and the Minecraft version that its name has.
fn loader(id: &str, file: &VersionFile) -> Option<(InstanceLoader, Option<String>)> {
    let exact = |kind, version: &str, minecraft: Option<&str>| {
        let version = LoaderVersion::Exact {
            version: version.to_string(),
        };
        Some((
            InstanceLoader { kind, version },
            minecraft.map(ToOwned::to_owned),
        ))
    };
    let names = || file.libraries.iter().map(|library| &library.name[..]);
    let has = |start: &str| names().any(|name| name.starts_with(start));
    let version_of = |start: &str| names().find_map(|name| name.strip_prefix(start));
    if let Some(version) = version_of("org.quiltmc:quilt-loader:") {
        return exact(ModLoader::Quilt, version, None);
    }
    if let Some(version) = version_of("net.fabricmc:fabric-loader:") {
        // They all run Fabric's loader, on names of their own for the game.
        let kind = if has("net.legacyfabric") {
            ModLoader::LegacyFabric
        } else if has("net.ornithemc") {
            ModLoader::Ornithe
        } else if has("babric") {
            ModLoader::Babric
        } else {
            ModLoader::Fabric
        };
        return exact(kind, version, None);
    }

    let arguments: Vec<_> = file.arguments.game.iter().collect();
    let argument = |name: &str| {
        let place = arguments.iter().position(|argument| *argument == name)?;
        arguments.get(place + 1)?.as_str()
    };
    let neoforge = argument("--fml.neoForgeVersion");
    if let Some(version) = neoforge.or_else(|| id.strip_prefix("neoforge-")) {
        return exact(ModLoader::NeoForge, version, None);
    }
    if let Some(version) = argument("--fml.forgeVersion") {
        let kind = match argument("--fml.forgeGroup") {
            Some("net.neoforged") => ModLoader::NeoForge,
            _ => ModLoader::Forge,
        };
        return exact(kind, version, None);
    }
    let forge = [
        "net.minecraftforge:forge:",
        "net.minecraftforge:fmlloader:",
        "net.minecraftforge:minecraftforge:",
    ];
    let version = forge.into_iter().find_map(version_of)?;
    // `1.7.10-10.13.4.1614-1.7.10:universal`, or only the middle.
    let version = version.split(':').next().unwrap_or(version);
    let mut parts = version.split('-');
    match (parts.next(), parts.next()) {
        (Some(minecraft), Some(version)) => exact(ModLoader::Forge, version, Some(minecraft)),
        _ => exact(ModLoader::Forge, version, None),
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read(path).ok()?;
    serde_json::from_slice(&text)
        .inspect_err(|error| log::warn!("Can't read {}: {error}", path.display()))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::instance::Instances;
    use serde_json::{Value, json};
    use tempfile::TempDir;

    struct Folders {
        dir: TempDir,
        instances: Instances,
    }

    impl Folders {
        fn new(profiles: Value) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let instances = Instances::new(&dir.path().join("data"));
            let folders = Self { dir, instances };
            folders.write(FILES[0], &json!({"profiles": profiles}).to_string());
            let versions = ["26.1", "1.21.1", "1.20.1", "1.7.10", "26.2-snapshot-1"];
            let list = json!({
                "latest": {"release": "26.1", "snapshot": "26.2-snapshot-1"},
                "versions": versions.map(|id| json!({"id": id})),
            });
            folders.write("versions/version_manifest_v2.json", &list.to_string());
            folders
        }

        fn mc(&self) -> PathBuf {
            self.dir.path().join("mc")
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.mc().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn write_version(&self, id: &str, file: Value) {
            self.write(&format!("versions/{id}/{id}.json"), &file.to_string());
        }

        fn list(&self) -> Vec<OtherGame> {
            let instances = self.dir.path().join("data/instances");
            OtherGame::all_of_minecraft(&self.mc(), &instances).unwrap()
        }

        /// The names in the folder of a copy of `game`.
        fn copy(&self, game: &OtherGame) -> (super::super::Instance, Vec<String>) {
            let made = self.instances.import(game, &mut |_| Ok(())).unwrap();
            let folder = self.instances.game_dir(made.id()).unwrap();
            let names = std::fs::read_dir(folder.root()).unwrap();
            let names = names.map(|entry| entry.unwrap().file_name().into_string().unwrap());
            let mut names: Vec<_> = names.collect();
            names.sort();
            (made, names)
        }
    }

    fn profile(name: &str, version: &str, last_used: &str) -> Value {
        json!({
            "name": name, "type": "custom", "lastVersionId": version,
            "lastUsed": format!("{last_used}T10:00:00.000Z"),
        })
    }

    #[test]
    fn a_copy_has_the_game_but_nothing_of_the_launcher() {
        let mut mine = profile("Mine", "1.21.1", "2026-05-01");
        mine["javaArgs"] = json!("-Xmx2G -Xmx4G -Xms512M -javaagent:x.jar");
        mine["resolution"] = json!({"width": 1280, "height": 720});
        let folders = Folders::new(json!({"a": mine}));
        for name in [
            "saves/World/level.dat",
            "mods/mod.jar",
            "options.txt",
            "logs/latest.log",
            "modpacks/Alpha/mod.jar",
            "libraries/a.jar",
            "assets/index.json",
            "launcher_accounts.json",
            "launcher_msa_credentials.bin",
        ] {
            folders.write(name, "x");
        }
        let games = folders.list();
        let [game] = &games[..] else {
            panic!("{games:?}")
        };
        assert_eq!(game.size(&mut |_| Ok(())).unwrap(), 3);
        let (made, names) = folders.copy(game);
        assert_eq!(names, ["mods", "options.txt", "saves"]);
        assert_eq!(made.name, "Mine");
        assert_eq!(made.minecraft_version, "1.21.1");
        assert_eq!(made.copy_of(), Some(GameId::Minecraft("a".into())));
        assert_eq!(made.last_played, game.last_played);
        let expected = InstanceOptions {
            min_memory: Some(512),
            max_memory: Some(4096),
            window: Some(GameWindow::Size {
                width: 1280,
                height: 720,
            }),
            ..InstanceOptions::default()
        };
        assert_eq!(made.options, expected);
        assert!(folders.mc().join("saves/World/level.dat").is_file());
        let copy = folders.instances.duplicate(made.id(), "b", true).unwrap();
        assert_eq!(copy.copy_of(), None);
    }

    #[test]
    fn the_launchers_own_profiles_are_there_once_they_were_played() {
        let built_in = |kind: &str, last_used: &str| {
            json!({
                "name": "", "type": kind, "lastVersionId": kind,
                "lastUsed": format!("{last_used}T00:00:00.000Z"),
            })
        };
        let folders = Folders::new(json!({
            "a": built_in("latest-release", "2026-05-01"),
            "b": built_in("latest-snapshot", "1970-01-01"),
            "c": {"lastVersionId": 1},
        }));
        let games = folders.list();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Latest release");
        assert_eq!(games[0].minecraft_version.as_deref(), Some("26.1"));
    }

    #[test]
    fn who_shares_a_folder_is_told_and_folders_within_stay_apart() {
        let folders = Folders::new(json!({
            "a": profile("Older", "1.20.1", "2026-01-01"),
            "b": profile("Newer", "1.21.1", "2026-05-01"),
            "c": profile("Own", "1.21.1", "2026-03-01"),
        }));
        let own = folders.mc().join("profiles/own");
        let path = folders.mc().join(FILES[0]);
        let mut file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        file["profiles"]["c"]["gameDir"] = json!(own);
        std::fs::write(&path, file.to_string()).unwrap();
        folders.write("profiles/own/saves/Mine/level.dat", "own");
        folders.write("saves/World/level.dat", "x");

        let games = folders.list();
        let shared: Vec<_> = games
            .iter()
            .map(|game| (&game.name[..], game.sharing_with.as_deref()))
            .collect();
        let expected = [("Newer", None), ("Older", Some("Newer")), ("Own", None)];
        assert_eq!(shared, expected);
        let sizes = games.iter().map(|game| game.size(&mut |_| Ok(())).unwrap());
        assert_eq!(sizes.collect::<Vec<_>>(), [1, 1, 3]);
    }

    #[test]
    fn a_folder_around_others_is_never_copied() {
        let folders = Folders::new(json!({}));
        folders.write("launcher_accounts.json", "secret");
        let dir = folders.dir.path();
        let instances = dir.join("data/instances");
        std::fs::create_dir_all(&instances).unwrap();
        let drive = dir.ancestors().last().unwrap();
        for folder in [dir, &dir.join("data"), &instances, drive] {
            let mut wide = profile("Wide", "1.21.1", "2026-05-01");
            wide["gameDir"] = json!(folder);
            folders.write(FILES[0], &json!({"profiles": {"a": wide}}).to_string());
            let game = &folders.list()[0];
            let refused = Some(ErrorCode::GameFolderTooWide);
            assert_eq!(game.obstacle(), refused, "{}", folder.display());
            assert!(game.size(&mut |_| Ok(())).is_err());
            assert!(folders.instances.import(game, &mut |_| Ok(())).is_err());
        }
    }

    #[test]
    fn one_whose_folder_is_gone_waits_for_it() {
        let folders = Folders::new(json!({}));
        let drive = folders.dir.path().join("drive");
        let mut mine = profile("Mine", "1.21.1", "2026-05-01");
        mine["gameDir"] = json!(drive);
        folders.write(FILES[0], &json!({"profiles": {"a": mine}}).to_string());
        let gone = Some(ErrorCode::GameFolderMissing);
        assert_eq!(folders.list()[0].obstacle(), gone);
        std::fs::create_dir(drive).unwrap();
        assert_eq!(folders.list()[0].obstacle(), None);
    }

    #[test]
    fn one_that_cant_be_copied_doesnt_stand_for_its_folder() {
        let folders = Folders::new(json!({
            "a": profile("Older", "1.20.1", "2026-01-01"),
            "b": profile("Newer", "gone", "2026-05-01"),
        }));
        let games = folders.list();
        assert!(games.iter().all(|game| game.sharing_with.is_none()));
    }

    #[cfg(unix)]
    #[test]
    fn links_change_nothing_about_what_is_left_out() {
        use std::os::unix::fs::symlink;
        let folders = Folders::new(json!({}));
        let alias = folders.dir.path().join("alias");
        symlink(folders.mc(), &alias).unwrap();
        let own = folders.mc().join("profiles/own");
        let mut mine = profile("Mine", "1.21.1", "2026-05-01");
        mine["gameDir"] = json!(alias);
        let mut other = profile("Own", "1.21.1", "2026-03-01");
        other["gameDir"] = json!(own);
        let profiles = json!({"profiles": {"a": mine, "b": other}});
        folders.write(FILES[0], &profiles.to_string());
        folders.write("launcher_accounts.json", "secret");
        folders.write("libraries/a.jar", "x");
        folders.write("profiles/own/saves/World/level.dat", "world");
        symlink(own.join("saves"), folders.mc().join("saves")).unwrap();
        let accounts = folders.mc().join("launcher_accounts.json");
        symlink(accounts, folders.mc().join("accounts.json")).unwrap();

        let games = folders.list();
        let mine = games.iter().find(|game| game.name == "Mine").unwrap();
        let (made, names) = folders.copy(mine);
        assert_eq!(names, ["profiles", "saves"]);
        let copy = folders.instances.game_dir(made.id()).unwrap();
        // The worlds are in the copy, which would else miss them.
        assert!(!copy.root().join("saves").is_symlink());
        assert!(copy.root().join("saves/World/level.dat").is_file());
        assert!(!copy.root().join("profiles/own").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_never_has_itself() {
        use std::os::unix::fs::symlink;
        let folders = Folders::new(json!({
            "a": profile("Mine", "1.21.1", "2026-05-01"),
        }));
        folders.write("options.txt", "x");
        let instances = folders.mc().join("instances");
        std::fs::create_dir_all(&instances).unwrap();
        std::fs::create_dir_all(folders.dir.path().join("data")).unwrap();
        symlink(&instances, folders.dir.path().join("data/instances")).unwrap();
        symlink(&instances, folders.mc().join("around")).unwrap();
        let (_, names) = folders.copy(&folders.list()[0]);
        assert!(names.contains(&"options.txt".to_string()), "{names:?}");
        for name in ["instances", "around"] {
            assert!(!names.contains(&name.to_string()), "{names:?}");
        }
    }

    #[test]
    fn loaders_are_known_by_what_they_install() {
        let folders = Folders::new(json!({}));
        let libraries =
            |names: &[&str]| -> Value { names.iter().map(|name| json!({"name": name})).collect() };
        let on = |minecraft: &str, names: &[&str], game: &[&str]| {
            json!({
                "inheritsFrom": minecraft, "libraries": libraries(names),
                "arguments": {"game": game},
            })
        };
        let forge_group = ["--fml.forgeVersion", "47.1.99", "--fml.forgeGroup"];
        let neoforged = [&forge_group[..], &["net.neoforged"]].concat();
        let cases = [
            (
                on("1.21.1", &["net.fabricmc:fabric-loader:0.16.9"], &[]),
                Some((ModLoader::Fabric, "0.16.9")),
                false,
            ),
            (
                on("1.21.1", &["org.quiltmc:quilt-loader:0.27.0"], &[]),
                Some((ModLoader::Quilt, "0.27.0")),
                false,
            ),
            (
                on(
                    "1.7.10",
                    &[
                        "net.fabricmc:fabric-loader:0.16.9",
                        "net.legacyfabric:intermediary:1.7.10",
                    ],
                    &[],
                ),
                Some((ModLoader::LegacyFabric, "0.16.9")),
                false,
            ),
            (
                on("1.21.1", &[], &["--fml.neoForgeVersion", "21.1.90"]),
                Some((ModLoader::NeoForge, "21.1.90")),
                false,
            ),
            (
                on("1.20.1", &[], &neoforged),
                Some((ModLoader::NeoForge, "47.1.99")),
                false,
            ),
            (
                on(
                    "1.20.1",
                    &["net.minecraftforge:forge:1.20.1-47.2.0:client"],
                    &[],
                ),
                Some((ModLoader::Forge, "47.2.0")),
                false,
            ),
            // An old one, which stands by itself.
            (
                json!({"libraries": libraries(&[
                    "net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10",
                    "optifine:OptiFine:1.7.10_HD_U_E7",
                ])}),
                Some((ModLoader::Forge, "10.13.4.1614")),
                true,
            ),
            (on("1.21.1", &["optifine:OptiFine:1"], &[]), None, true),
        ];
        for (file, loader, has_others) in cases {
            folders.write_version("custom", file.clone());
            let game = Versions::of(&folders.mc()).read("custom");
            let expected = loader.map(|(kind, version)| InstanceLoader {
                kind,
                version: LoaderVersion::Exact {
                    version: version.to_string(),
                },
            });
            assert_eq!(game.loader, expected, "{file}");
            assert_eq!(game.has_others, has_others, "{file}");
            assert!(game.minecraft.is_some(), "{file}");
        }
        for unknown in ["gone", "../custom"] {
            let game = Versions::of(&folders.mc()).read(unknown);
            assert_eq!((game.minecraft, game.loader), (None, None));
        }
    }

    #[test]
    fn without_the_launcher_there_are_no_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let none = OtherGame::all_of_minecraft(dir.path(), dir.path());
        assert!(none.unwrap().is_empty());
    }
}
