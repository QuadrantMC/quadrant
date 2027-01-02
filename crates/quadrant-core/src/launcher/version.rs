//! Version files: what one Minecraft version, or a loader on top of one, needs
//! and how it starts.

use serde::{Deserialize, Deserializer};

use super::{
    files::{self, Check, Download, Expected, FileJob},
    library::Library,
    manifest::{RELAXED, VersionKind, VersionList},
    paths::untrusted,
    platform::Platform,
    rules::{self, Features, Rule},
    shared::Shared,
};
use crate::{Result, error::ErrorCode};

#[derive(Debug, Clone, Deserialize)]
pub struct AssetIndexFile {
    pub id: String,
    #[serde(flatten)]
    pub file: Download,
}

/// The Java a version asks for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JavaRequirement {
    /// Mojang's name for the build made for it.
    pub component: Option<String>,
    #[serde(rename = "majorVersion")]
    pub major: u32,
    /// Whether what runs in it breaks on the newest builds of that version, so
    /// that Mojang's own, which is years old, comes first.
    #[serde(skip)]
    pub wants_old_builds: bool,
}

impl Default for JavaRequirement {
    /// For the version files from before they said. Those versions need Java 8.
    fn default() -> Self {
        Self {
            component: Some("jre-legacy".to_string()),
            major: 8,
            wants_old_builds: false,
        }
    }
}

impl JavaRequirement {
    /// Whether the version is known to run with this Java. What was made for
    /// Java 8 breaks on later ones, everything since takes a later one too.
    pub fn accepts(&self, major: u32) -> bool {
        if self.major <= 8 {
            major == 8
        } else {
            major >= self.major
        }
    }
}

/// How the game's log is written.
#[derive(Debug, Clone, Deserialize)]
pub struct LogConfig {
    /// The argument for Java, with `${path}` for the file.
    pub argument: String,
    pub file: LogConfigFile,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LogConfigFile {
    pub id: String,
    #[serde(flatten)]
    pub file: Download,
}

/// One argument, or several that count only under some rules.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Argument {
    Plain(String),
    Conditional {
        #[serde(default)]
        rules: Vec<Rule>,
        #[serde(deserialize_with = "one_or_many")]
        value: Vec<String>,
    },
}

fn one_or_many<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(deserializer)? {
        OneOrMany::One(value) => vec![value],
        OneOrMany::Many(values) => values,
    })
}

/// Those of `arguments` that count, with their placeholders still in them.
pub fn arguments_for<'a>(
    arguments: &'a [Argument],
    platform: &Platform,
    features: &Features,
) -> Vec<&'a str> {
    arguments
        .iter()
        .flat_map(|argument| match argument {
            Argument::Plain(value) => std::slice::from_ref(value),
            Argument::Conditional { rules, value } if rules::allow(rules, platform, features) => {
                value
            }
            Argument::Conditional { .. } => &[],
        })
        .map(String::as_str)
        .collect()
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "kebab-case", default)]
struct Arguments {
    game: Vec<Argument>,
    jvm: Vec<Argument>,
    default_user_jvm: Vec<Argument>,
}

#[derive(Debug, Clone, Deserialize)]
struct Downloads {
    client: Option<Download>,
    server: Option<Download>,
}

#[derive(Debug, Clone, Deserialize)]
struct Logging {
    client: Option<LogConfig>,
}

/// One version file as it was written.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionFile {
    pub id: String,
    pub inherits_from: Option<String>,
    #[serde(rename = "type")]
    kind: Option<VersionKind>,
    main_class: Option<String>,
    minecraft_arguments: Option<String>,
    #[serde(default)]
    arguments: Arguments,
    #[serde(default)]
    pub(super) libraries: Vec<Library>,
    asset_index: Option<AssetIndexFile>,
    downloads: Option<Downloads>,
    java_version: Option<JavaRequirement>,
    logging: Option<Logging>,
}

/// Everything a version needs, its own and what it inherits.
#[derive(Debug, Clone)]
pub struct Version {
    pub id: String,
    /// The Minecraft version, whose jar runs. The same as [`Self::id`] without
    /// a loader.
    pub minecraft: String,
    pub kind: VersionKind,
    pub main_class: String,
    /// The one of the Minecraft version, whatever a loader starts first.
    pub minecraft_main_class: String,
    /// The whole command line of versions before 1.13, split at spaces. A
    /// loader's replaces Minecraft's.
    pub legacy_arguments: Option<String>,
    pub game_arguments: Vec<Argument>,
    pub jvm_arguments: Vec<Argument>,
    /// What Mojang's launcher gives Java where the user has set nothing.
    pub default_jvm_arguments: Vec<Argument>,
    /// A loader's come first. Not all are for this computer, and a loader's
    /// can replace one of the game's: [`library::pick`](super::library::pick).
    pub libraries: Vec<Library>,
    pub asset_index: AssetIndexFile,
    pub client: Download,
    /// `None` for what came before Mojang published one.
    pub server: Option<Download>,
    pub java: JavaRequirement,
    pub log_config: Option<LogConfig>,
}

/// More than any loader has.
const MAX_PARENTS: usize = 8;

impl Version {
    /// Reads the version `id` with everything it inherits. Mojang's files are
    /// fetched when they are missing or newer in the list; a loader's has to
    /// be there already.
    pub async fn load(shared: &Shared, id: &str) -> Result<Self> {
        // Asked for once: without a network each try takes a while.
        let list = VersionList::load(shared, RELAXED).await;
        let mut chain = Vec::new();
        let mut next = Some(id.to_string());
        while let Some(id) = next {
            if chain.len() > MAX_PARENTS {
                return Err(untrusted(format!("the version {id:?} inherits itself")));
            }
            let Some(file) = read_or_fetch(shared, list.as_ref().ok(), &id).await? else {
                return Err(list.err().unwrap_or(ErrorCode::Network.into()));
            };
            if file.id != id {
                log::warn!("The version file of {id:?} calls itself {:?}", file.id);
            }
            next = file.inherits_from.clone();
            chain.push((id, file));
        }
        Self::merge(chain)
    }

    /// The version that `chain` describes, from the loader down to Minecraft.
    pub(super) fn merge(chain: Vec<(String, VersionFile)>) -> Result<Self> {
        let missing = |id: &str, what: &str| untrusted(format!("the version {id:?} has no {what}"));
        let mut chain = chain.into_iter().rev();
        let (minecraft, root) = chain.next().ok_or_else(|| missing("", "file"))?;
        let main_class = root
            .main_class
            .ok_or_else(|| missing(&minecraft, "main class"))?;
        let (client, server) = (root.downloads)
            .map(|downloads| (downloads.client, downloads.server))
            .unwrap_or_default();
        let mut merged = Self {
            server,
            client: client.ok_or_else(|| missing(&minecraft, "game"))?,
            asset_index: root
                .asset_index
                .ok_or_else(|| missing(&minecraft, "assets"))?,
            minecraft_main_class: main_class.clone(),
            main_class,
            id: minecraft.clone(),
            minecraft,
            kind: root.kind.unwrap_or(VersionKind::Unknown),
            legacy_arguments: root.minecraft_arguments,
            game_arguments: root.arguments.game,
            jvm_arguments: root.arguments.jvm,
            default_jvm_arguments: root.arguments.default_user_jvm,
            libraries: root.libraries,
            java: root.java_version.unwrap_or_default(),
            log_config: root.logging.and_then(|logging| logging.client),
        };
        for (id, file) in chain {
            merged.id = id;
            if let Some(main_class) = file.main_class {
                merged.main_class = main_class;
            }
            // A loader for an old version can also have all of its arguments as
            // a list, as Babric does. Most lists only add to the line.
            let has_all = file.arguments.game.iter().any(|argument| {
                matches!(argument, Argument::Plain(value) if value == "${auth_player_name}")
            });
            if file.minecraft_arguments.is_some() || has_all {
                merged.legacy_arguments = file.minecraft_arguments;
            }
            merged.game_arguments.extend(file.arguments.game);
            merged.jvm_arguments.extend(file.arguments.jvm);
            merged.libraries = [file.libraries, merged.libraries].concat();
            if let Some(java) = file.java_version {
                merged.java = java;
            }
            if let Some(index) = file.asset_index {
                merged.asset_index = index;
            }
            if let Some(log_config) = file.logging.and_then(|logging| logging.client) {
                merged.log_config = Some(log_config);
            }
        }
        Ok(merged)
    }
}

/// The version file of `id`, or `None` when it isn't there and there is no
/// `list` to get it from.
async fn read_or_fetch(
    shared: &Shared,
    list: Option<&VersionList>,
    id: &str,
) -> Result<Option<VersionFile>> {
    let path = shared.version_file(id)?;
    let is_there = path.is_file();
    let Some(list) = list else {
        return is_there.then(|| files::read_json(&path)).transpose();
    };
    match list.find(id) {
        Ok(listed) => {
            let job = FileJob {
                url: Some(listed.url.clone()),
                also_at: Vec::new(),
                path: path.clone(),
                size: None,
                expected: Expected::sha1(&listed.sha1)?,
                executable: false,
            };
            match files::fetch_all(vec![job], Check::Quick, &|_| {}).await {
                Err(error) if is_there => {
                    log::warn!("Using the last version file of {id:?}: {error:#}");
                }
                result => result?,
            }
        }
        // A loader's.
        Err(_) if is_there => {}
        Err(error) => return Err(error),
    }
    files::read_json(&path).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::{
        platform::{Arch, Os},
        rules::Feature,
        sources::Sources,
    };
    use httpmock::prelude::*;
    use serde_json::{Value, json};
    use sha1::{Digest as _, Sha1};
    use tempfile::tempdir;

    fn minecraft() -> Value {
        let file = json!({"id": "1.12", "sha1": "da39a3ee5e6b4b0d3255bfef95601890afd80709", "size": 0, "url": "https://piston-meta.mojang.com/x"});
        json!({
            "id": "1.12.2",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "minecraftArguments": "--username ${auth_player_name}",
            "arguments": {
                "game": ["--a", {"rules": [{"action": "allow", "features": {"is_demo_user": true}}], "value": "--demo"}],
                "jvm": [{"rules": [{"action": "allow", "os": {"name": "linux"}}], "value": ["-Da", "-Db"]}],
                "default-user-jvm": ["-Xmx2G"],
            },
            "libraries": [{"name": "org.ow2.asm:asm:9.3"}],
            "assetIndex": file,
            "downloads": {"client": file},
            "logging": {"client": {"argument": "-Dlog=${path}", "file": file, "type": "log4j2-xml"}},
        })
    }

    fn merge(files: &[Value]) -> Result<Version> {
        let chain = files.iter().map(|file| {
            let file: VersionFile = serde_json::from_value(file.clone()).unwrap();
            (file.id.clone(), file)
        });
        Version::merge(chain.collect())
    }

    #[test]
    fn a_loader_adds_to_the_version_it_is_on() {
        let loader = json!({
            "id": "forge-14",
            "inheritsFrom": "1.12.2",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "minecraftArguments": "--tweakClass forge",
            "arguments": {"game": ["--b"]},
            "libraries": [{"name": "org.ow2.asm:asm:9.9"}],
        });
        let version = merge(&[loader, minecraft()]).unwrap();
        assert_eq!(
            (version.id.as_str(), version.minecraft.as_str()),
            ("forge-14", "1.12.2")
        );
        assert_eq!(version.main_class, "net.minecraft.launchwrapper.Launch");
        assert_eq!(
            version.legacy_arguments.as_deref(),
            Some("--tweakClass forge")
        );
        let libraries: Vec<_> = version
            .libraries
            .iter()
            .map(|library| library.name.to_string())
            .collect();
        assert_eq!(libraries, ["org.ow2.asm:asm:9.9", "org.ow2.asm:asm:9.3"]);
        // It says nothing of Java, as the files of old versions don't.
        assert_eq!(version.java, JavaRequirement::default());
        assert!(version.log_config.is_some());

        let linux = Platform {
            os: Os::Linux,
            arch: Arch::X64,
            os_version: String::new(),
        };
        let arguments = |arguments, features: &[Feature]| {
            arguments_for(arguments, &linux, &features.iter().copied().collect()).join(" ")
        };
        assert_eq!(arguments(&version.game_arguments, &[]), "--a --b");
        assert_eq!(
            arguments(&version.game_arguments, &[Feature::Demo]),
            "--a --demo --b"
        );
        assert_eq!(arguments(&version.jvm_arguments, &[]), "-Da -Db");
        assert_eq!(arguments(&version.default_jvm_arguments, &[]), "-Xmx2G");
    }

    #[test]
    fn a_loaders_list_of_all_arguments_replaces_the_line() {
        let babric = json!({
            "id": "babric",
            "inheritsFrom": "1.12.2",
            "arguments": {"game": ["${auth_player_name}", "${auth_session}"]},
        });
        let version = merge(&[babric, minecraft()]).unwrap();
        assert_eq!(version.legacy_arguments, None);
        let ornithe = json!({"id": "ornithe", "inheritsFrom": "1.12.2", "arguments": {"game": [], "jvm": ["-Dx=1"]}});
        let version = merge(&[ornithe, minecraft()]).unwrap();
        assert!(version.legacy_arguments.is_some());
    }

    #[test]
    fn a_version_without_a_game_is_refused() {
        for part in ["downloads", "assetIndex", "mainClass"] {
            let mut file = minecraft();
            file.as_object_mut().unwrap().remove(part);
            assert!(merge(&[file]).is_err(), "{part}");
        }
    }

    #[tokio::test]
    async fn a_version_file_follows_the_list_and_survives_without_it() {
        let server = MockServer::start();
        let dir = tempdir().unwrap();
        let shared = Shared::with_sources(dir.path(), Sources::at(&server.base_url()));
        let write = |id: &str, file: &Value| {
            let path = shared.version_file(id).unwrap();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, file.to_string()).unwrap();
        };
        let code = async |id: &str| {
            let error = Version::load(&shared, id).await.unwrap_err();
            crate::error::user_facing(error).to_string()
        };
        // Nothing was ever fetched, and nobody answers.
        assert_eq!(code("1.12.2").await, "errorNotFound");

        let text = minecraft().to_string();
        let list = json!({
            "latest": {"release": "1.12.2", "snapshot": "1.12.2"},
            "versions": [
                {"id": "odd"},
                {"id": "1.12.2", "type": "release", "releaseTime": "2017-09-18T08:39:46+00:00",
                 "url": server.url("/1.12.2.json"), "sha1": hex::encode(Sha1::digest(&text))},
            ],
        });
        let mut listed = server.mock(|when, then| {
            when.path("/version_manifest_v2.json");
            then.status(200).body(list.to_string());
        });
        let mut served = server.mock(|when, then| {
            when.path("/1.12.2.json");
            then.status(200).body(&text);
        });
        // An older one is replaced.
        write("1.12.2", &json!({"id": "1.12.2"}));
        assert_eq!(Version::load(&shared, "1.12.2").await.unwrap().id, "1.12.2");
        served.assert_calls(1);
        assert_eq!(code("1.99").await, "errorGameVersionMissing");
        assert_eq!(code("../1.12.2").await, "errorBadResponse");

        listed.delete();
        served.delete();
        std::fs::remove_file(shared.version_list()).unwrap();
        write("loader", &json!({"id": "loader", "inheritsFrom": "1.12.2"}));
        let version = Version::load(&shared, "loader").await.unwrap();
        assert_eq!(version.minecraft, "1.12.2");
        write("circle", &json!({"id": "circle", "inheritsFrom": "circle"}));
        assert_eq!(code("circle").await, "errorBadResponse");
    }
}
