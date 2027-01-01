//! The index of a `.mrpack`.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::{PackFile, PackFiles};
use crate::{
    Result,
    archive::{SeenFile, relative},
    download::safe_download_file_name,
    error::ErrorCode,
    identify::FileKind,
    models::{ModLoader, ModSource},
};

/// The only sites a pack may download from, by the rules of the format.
const SITES: [&str; 4] = [
    MODRINTH_CDN,
    "github.com",
    "raw.githubusercontent.com",
    "gitlab.com",
];
const MODRINTH_CDN: &str = "cdn.modrinth.com";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Index {
    format_version: u32,
    game: String,
    #[serde(default)]
    version_id: String,
    #[serde(default)]
    name: String,
    files: Vec<IndexFile>,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexFile {
    path: String,
    hashes: IndexHashes,
    #[serde(default)]
    env: Option<Env>,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default)]
    file_size: u64,
}

#[derive(Deserialize)]
struct IndexHashes {
    sha1: String,
    sha512: String,
}

#[derive(Deserialize)]
struct Env {
    #[serde(default)]
    client: String,
}

/// A file that a `.mrpack` names.
#[derive(Debug, Clone)]
pub(crate) struct ModrinthFile {
    /// Where it goes in the game's folder.
    pub path: String,
    pub sha1: String,
    pub sha512: String,
    pub size: u64,
    pub is_optional: bool,
    /// `None` when it is on no site a pack may download from.
    pub download: Option<Download>,
}

#[derive(Debug, Clone)]
pub(crate) struct Download {
    pub url: String,
    /// The project it belongs to, if it is Modrinth's.
    pub project: Option<String>,
}

pub(super) fn read(index: Index, archive: SeenFile) -> Result<PackFile> {
    if index.format_version != 1 || index.game != "minecraft" {
        return Err(ErrorCode::UnsupportedPackFile.into());
    }
    let mut files = Vec::new();
    for file in index.files {
        let client = file.env.map(|env| env.client).unwrap_or_default();
        if client == "unsupported" {
            continue;
        }
        let path = file.path.replace('\\', "/");
        relative(&path)?;
        files.push(ModrinthFile {
            path,
            sha1: file.hashes.sha1.to_ascii_lowercase(),
            sha512: file.hashes.sha512.to_ascii_lowercase(),
            size: file.file_size,
            is_optional: client == "optional",
            download: file.downloads.iter().find_map(|url| download(url)),
        });
    }
    let loader = [
        ("fabric-loader", ModLoader::Fabric),
        ("quilt-loader", ModLoader::Quilt),
        ("forge", ModLoader::Forge),
        ("neoforge", ModLoader::NeoForge),
    ]
    .into_iter()
    .find_map(|(key, loader)| Some((loader, index.dependencies.get(key)?.clone())));
    Ok(PackFile {
        kind: FileKind::ModrinthPack,
        name: index.name,
        version: index.version_id,
        minecraft_version: index.dependencies.get("minecraft").cloned(),
        mod_loader: loader
            .as_ref()
            .map_or(ModLoader::Unknown, |(loader, _)| *loader),
        loader_version: loader.map(|(_, version)| version),
        memory: None,
        server: None,
        unlisted: 0,
        files: PackFiles::Modrinth(files),
        overrides: vec!["overrides/".to_string(), "client-overrides/".to_string()],
        archive,
    })
}

/// `url`, if a pack may download from there.
pub(crate) fn download(url: &str) -> Option<Download> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    if parsed.scheme() != "https" || !SITES.contains(&host) {
        return None;
    }
    // `/data/<project>/versions/<version>/<file>`
    let parts: Vec<_> = parsed.path_segments()?.collect();
    let project = match parts[..] {
        ["data", project, "versions", ..] if host == MODRINTH_CDN => Some(project.to_string()),
        _ => None,
    };
    let source = match project {
        Some(_) => ModSource::Modrinth,
        None => ModSource::Online,
    };
    safe_download_file_name(url, &source).ok()?;
    Some(Download {
        url: url.to_string(),
        project,
    })
}
