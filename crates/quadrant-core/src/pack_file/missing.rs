//! The files of a modpack that the player has to get: its author lets no app
//! download them, or the pack doesn't say where they are.

use serde::{Deserialize, Serialize};

use crate::{
    Result,
    models::ModType,
    providers::{FileRef, NamedFile, curseforge_files},
};

/// How a pack remembers one: by what tells it apart, and never by what
/// CurseForge says of it, which is asked for again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "from"
)]
pub(crate) enum Missing {
    CurseForge {
        #[serde(flatten)]
        numbers: FileRef,
        is_optional: bool,
    },
    Elsewhere {
        path: String,
        sha1: String,
        size: u64,
        is_optional: bool,
    },
}

/// A file that a modpack needs and Quadrant can't download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingFile {
    /// Tells it apart from the others that the pack misses.
    pub key: String,
    /// The project's name, or else the file's.
    pub name: String,
    /// What the file is called there. Empty when nobody says.
    pub file_name: String,
    /// The page to get it from. Not an address to download from.
    pub page: Option<String>,
    pub size: u64,
    /// What it has to hash to. Without one no file can be taken for it.
    pub sha1: Option<String>,
    pub mod_type: ModType,
    /// Whether the pack works without it.
    pub is_optional: bool,
    /// The folder of the game it goes to.
    #[serde(skip)]
    pub(crate) folder: Option<String>,
}

impl MissingFile {
    /// Whether a file can be recognized as this one and Quadrant knows where
    /// it goes. A world, for one, is up to the player.
    pub fn can_be_taken(&self) -> bool {
        self.sha1.is_some() && self.folder.is_some()
    }
}

impl Missing {
    pub fn key(&self) -> String {
        match self {
            Self::CurseForge { numbers, .. } => {
                format!("curseforge:{}:{}", numbers.project, numbers.file)
            }
            Self::Elsewhere { path, .. } => path.clone(),
        }
    }

    /// It as it is shown, with nothing but what the pack remembers.
    pub fn unnamed(&self) -> MissingFile {
        let nothing = NamedFile {
            project: None,
            file: None,
        };
        self.named(&nothing)
    }

    /// It as it is shown, with what CurseForge says of it.
    pub fn named(&self, named: &NamedFile) -> MissingFile {
        match self {
            Self::CurseForge {
                numbers,
                is_optional,
            } => {
                let project = named.project.as_ref();
                let file = named.file.as_ref();
                let file_name = file.map(|file| file.file_name.clone()).unwrap_or_default();
                let mod_type = project.map_or(ModType::Unknown, |project| project.mod_type);
                MissingFile {
                    key: self.key(),
                    name: project
                        .map(|project| project.name.clone())
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| format!("CurseForge {}", numbers.project)),
                    file_name,
                    page: Some(page(project.map(|project| project.url.as_str()), *numbers)),
                    size: file.map_or(0, |file| file.size),
                    sha1: file
                        .map(|file| file.sha1.to_ascii_lowercase())
                        .filter(|sha1| !sha1.is_empty()),
                    mod_type,
                    is_optional: *is_optional,
                    folder: folder_of(mod_type).map(ToString::to_string),
                }
            }
            Self::Elsewhere {
                path,
                sha1,
                size,
                is_optional,
            } => {
                let (folder, file_name) = path.rsplit_once('/').unwrap_or(("", path));
                MissingFile {
                    key: self.key(),
                    name: file_name.to_string(),
                    file_name: file_name.to_string(),
                    page: None,
                    size: *size,
                    sha1: Some(sha1.clone()),
                    mod_type: match folder {
                        "mods" => ModType::Mod,
                        "resourcepacks" => ModType::ResourcePack,
                        "shaderpacks" => ModType::ShaderPack,
                        _ => ModType::Unknown,
                    },
                    is_optional: *is_optional,
                    folder: Some(folder.to_string()),
                }
            }
        }
    }
}

/// The folder in the game's own that something of this type goes to. `None`
/// for what Quadrant doesn't know where to put, such as a world.
pub(super) fn folder_of(mod_type: ModType) -> Option<&'static str> {
    match mod_type {
        ModType::Mod => Some("mods"),
        ModType::ResourcePack => Some("resourcepacks"),
        ModType::ShaderPack => Some("shaderpacks"),
        ModType::DataPack => Some("datapacks"),
        ModType::Modpack | ModType::Unknown => None,
    }
}

/// The page of the file. The address of the project comes from CurseForge and
/// is opened in the browser, so it has to be one of its own.
fn page(project: Option<&str>, numbers: FileRef) -> String {
    let own = project.filter(|url| {
        reqwest::Url::parse(url).is_ok_and(|url| {
            url.scheme() == "https"
                && matches!(
                    url.host_str(),
                    Some("curseforge.com" | "www.curseforge.com")
                )
        })
    });
    match own {
        Some(url) => format!("{}/files/{}", url.trim_end_matches('/'), numbers.file),
        None => format!("https://www.curseforge.com/projects/{}", numbers.project),
    }
}

/// `missing` as they are shown, in their order.
pub(crate) async fn describe(missing: &[Missing]) -> Result<Vec<MissingFile>> {
    let numbers: Vec<_> = missing
        .iter()
        .filter_map(|missing| match missing {
            Missing::CurseForge { numbers, .. } => Some(*numbers),
            Missing::Elsewhere { .. } => None,
        })
        .collect();
    let mut named = if numbers.is_empty() {
        Vec::new()
    } else {
        curseforge_files(&numbers).await?
    }
    .into_iter();
    let described = missing.iter().map(|missing| match missing {
        Missing::CurseForge { .. } => match named.next() {
            Some(named) => missing.named(&named),
            None => missing.unnamed(),
        },
        Missing::Elsewhere { .. } => missing.unnamed(),
    });
    Ok(described.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_always_one_of_curseforge() {
        let numbers = FileRef {
            project: 1,
            file: 2,
        };
        assert_eq!(
            page(
                Some("https://www.curseforge.com/minecraft/mc-mods/jei"),
                numbers
            ),
            "https://www.curseforge.com/minecraft/mc-mods/jei/files/2"
        );
        for other in [
            "https://evil.example/jei",
            "http://www.curseforge.com/jei",
            "file:///etc/passwd",
            "",
        ] {
            assert_eq!(
                page(Some(other), numbers),
                "https://www.curseforge.com/projects/1"
            );
        }
    }

    #[test]
    fn nothing_of_what_curseforge_says_is_kept() {
        let missing = Missing::CurseForge {
            numbers: FileRef {
                project: 1,
                file: 2,
            },
            is_optional: true,
        };
        let kept = serde_json::to_value(&missing).unwrap();
        assert_eq!(
            kept,
            serde_json::json!({"from": "curseForge", "project": 1, "file": 2, "isOptional": true})
        );
        assert_eq!(serde_json::from_value::<Missing>(kept).unwrap(), missing);
    }
}
