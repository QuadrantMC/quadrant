//! The manifest of a CurseForge modpack.

use serde::Deserialize;

use super::{PackFile, PackFiles};
use crate::{
    Result,
    archive::{SeenFile, relative},
    error::ErrorCode,
    identify::FileKind,
    models::ModLoader,
    providers::FileRef,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Manifest {
    minecraft: Minecraft,
    manifest_version: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: Option<String>,
    files: Vec<ManifestFile>,
    #[serde(default)]
    overrides: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Minecraft {
    version: String,
    #[serde(default)]
    mod_loaders: Vec<Loader>,
    #[serde(default)]
    recommended_ram: Option<u64>,
}

#[derive(Deserialize)]
struct Loader {
    id: String,
    #[serde(default)]
    primary: bool,
}

#[derive(Deserialize)]
struct ManifestFile {
    #[serde(rename = "projectID")]
    project: u64,
    #[serde(rename = "fileID")]
    file: u64,
    #[serde(default = "yes")]
    required: bool,
}

fn yes() -> bool {
    true
}

/// A file that a CurseForge modpack names.
#[derive(Debug, Clone)]
pub(crate) struct CurseForgeFile {
    pub numbers: FileRef,
    pub is_optional: bool,
}

pub(super) fn read(manifest: Manifest, archive: SeenFile) -> Result<PackFile> {
    if manifest.manifest_version != 1 {
        return Err(ErrorCode::UnsupportedPackFile.into());
    }
    let overrides = manifest
        .overrides
        .map(|folder| folder.replace('\\', "/"))
        .map(|folder| folder.trim_matches('/').to_string())
        .filter(|folder| !folder.is_empty())
        .unwrap_or_else(|| "overrides".to_string());
    relative(&overrides)?;
    let minecraft = manifest.minecraft;
    let loaders = &minecraft.mod_loaders;
    let loader = loaders
        .iter()
        .find(|loader| loader.primary)
        .or(loaders.first());
    let (mod_loader, loader_version) = loader.map_or((ModLoader::Unknown, None), |loader| {
        read_loader(&loader.id, &minecraft.version)
    });
    Ok(PackFile {
        kind: FileKind::CurseForgePack,
        name: manifest.name,
        version: manifest.version.unwrap_or_default(),
        minecraft_version: Some(minecraft.version),
        mod_loader,
        loader_version,
        memory: minecraft.recommended_ram.filter(|memory| *memory > 0),
        server: None,
        unlisted: 0,
        files: PackFiles::CurseForge(
            manifest
                .files
                .into_iter()
                .map(|file| CurseForgeFile {
                    numbers: FileRef {
                        project: file.project,
                        file: file.file,
                    },
                    is_optional: !file.required,
                })
                .collect(),
        ),
        overrides: vec![format!("{overrides}/")],
        archive,
    })
}

/// `neoforge-21.1.90` and the like. Some have the version of Minecraft in them
/// too.
fn read_loader(id: &str, minecraft: &str) -> (ModLoader, Option<String>) {
    let Some((name, version)) = id.split_once('-') else {
        return (ModLoader::Unknown, None);
    };
    let loader = match ModLoader::from(name.to_string()) {
        loader
        @ (ModLoader::Forge | ModLoader::NeoForge | ModLoader::Fabric | ModLoader::Quilt) => loader,
        _ => return (ModLoader::Unknown, None),
    };
    let version = version
        .strip_prefix(&format!("{minecraft}-"))
        .or_else(|| version.strip_suffix(&format!("-{minecraft}")))
        .unwrap_or(version);
    let is_number = version.starts_with(|first: char| first.is_ascii_digit());
    (loader, is_number.then(|| version.to_string()))
}
