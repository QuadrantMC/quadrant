//! Version files: what one Minecraft version, or a loader on top of one, needs
//! and how it starts.

use std::path::PathBuf;

use serde::{Deserialize, Deserializer};

use super::{
    files::{self, Check, Expected, FileJob},
    library::Library,
    manifest::{RELAXED, VersionKind, VersionList},
    paths::untrusted,
    platform::Platform,
    rules::{self, Features, Rule},
    shared::Shared,
};
use crate::{Result, error::ErrorCode};

/// A file as a version file lists it.
#[derive(Debug, Clone, Deserialize)]
pub struct Download {
    pub sha1: String,
    pub size: Option<u64>,
    pub url: String,
}

impl Download {
    pub(super) fn job(&self, path: PathBuf) -> Result<FileJob> {
        Ok(FileJob {
            url: Some(self.url.clone()),
            path,
            size: self.size,
            expected: Expected::sha1(&self.sha1)?,
            executable: false,
        })
    }
}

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
}

impl Default for JavaRequirement {
    /// For the version files from before they said. Those versions need Java 8.
    fn default() -> Self {
        Self {
            component: Some("jre-legacy".to_string()),
            major: 8,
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
    libraries: Vec<Library>,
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
        let mut chain = Vec::new();
        let mut next = Some(id.to_string());
        while let Some(id) = next {
            if chain.len() > MAX_PARENTS {
                return Err(untrusted(format!("the version {id:?} inherits itself")));
            }
            let file = read_or_fetch(shared, &id).await?;
            if file.id != id {
                log::warn!("The version file of {id:?} calls itself {:?}", file.id);
            }
            next = file.inherits_from.clone();
            chain.push((id, file));
        }
        Self::merge(chain)
    }

    /// The version that `chain` describes, from the loader down to Minecraft.
    fn merge(chain: Vec<(String, VersionFile)>) -> Result<Self> {
        let missing = |id: &str, what: &str| untrusted(format!("the version {id:?} has no {what}"));
        let mut chain = chain.into_iter().rev();
        let (minecraft, root) = chain.next().ok_or_else(|| missing("", "file"))?;
        let mut merged = Self {
            client: root
                .downloads
                .and_then(|downloads| downloads.client)
                .ok_or_else(|| missing(&minecraft, "game"))?,
            asset_index: root
                .asset_index
                .ok_or_else(|| missing(&minecraft, "assets"))?,
            main_class: root
                .main_class
                .ok_or_else(|| missing(&minecraft, "main class"))?,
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
            if file.minecraft_arguments.is_some() {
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

async fn read_or_fetch(shared: &Shared, id: &str) -> Result<VersionFile> {
    let path = shared.version_file(id)?;
    let list = VersionList::load(shared, RELAXED).await;
    let listed = match &list {
        Ok(list) => list.find(id).map_err(|error| Some(error)),
        Err(_) => Err(None),
    };
    match listed {
        Ok(listed) => {
            let job = FileJob {
                url: Some(listed.url.clone()),
                path: path.clone(),
                size: None,
                expected: Expected::sha1(&listed.sha1)?,
                executable: false,
            };
            if let Err(error) = files::fetch_all(vec![job], Check::Quick, &|_| {}).await {
                if !path.is_file() {
                    return Err(error);
                }
                log::warn!("Using the last version file of {id:?}: {error:#}");
            }
        }
        // A loader's, or there is no list yet.
        Err(_) if path.is_file() => {}
        Err(Some(error)) => return Err(error),
        Err(None) => return Err(list.err().unwrap_or(ErrorCode::Network.into())),
    }
    files::read_json(&path)
}
