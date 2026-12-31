//! The jars, resource packs and shaders in a modpack that no entry of its
//! manifest installs: whose they are, and what would stop their upload.

use crate::{
    Result,
    download::download_file_name,
    error::ErrorCode,
    fs::is_portable_file_name,
    jar::has_jar_extension,
    models::{FileInPack, InstalledMod, ModSource, modpack_path},
    modpacks::{
        get_modpack,
        jars::{FileThere, pack_files, unlisted},
    },
    providers::{IdentifiedJars, IdentifiedMod, UnknownJar, identify_jars},
};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Reads and hashes the pack's unknown files once, on a blocking thread, for
/// every provider to look up.
pub(crate) async fn unknown_jars(mc_folder: &Path, modpack: &str) -> Result<Vec<UnknownJar>> {
    let listed = get_modpack(mc_folder, modpack)
        .await?
        .ok_or_else(|| anyhow::Error::from(ErrorCode::ModpackMissing))?;
    let modpack_folder = modpack_path(mc_folder, modpack);
    tokio::task::spawn_blocking(move || {
        let mut jars = Vec::new();
        let files = pack_files(&modpack_folder)?;
        for FileThere { file, path, is_on } in unlisted(&modpack_folder, files, &listed.mods) {
            match UnknownJar::read(&path, file.to_string()) {
                Ok(jar) => jars.push(UnknownJar { is_on, ..jar }),
                Err(error) => log::warn!("Skipping unreadable file {}: {error}", path.display()),
            }
        }
        Ok(jars)
    })
    .await?
}

/// Looks the files up. One in the folder of resource packs or shaders is one of
/// those, whatever else its project has.
async fn identify(jars: &[UnknownJar], curseforge: bool, modrinth: bool) -> IdentifiedJars {
    let mut found = identify_jars(jars, curseforge, modrinth).await;
    for found in &mut found.mods {
        if let Some(kind) = FileInPack::read(&found.file_name).and_then(|file| file.kind) {
            found.installed_mod.mod_type = kind.mod_type().into();
        }
    }
    found
}

/// Attempts to identify local mod files in a modpack using enabled providers.
pub async fn identify_modpack(
    mc_folder: &Path,
    modpack: String,
    curseforge_enabled: bool,
    modrinth_enabled: bool,
) -> Result<Vec<IdentifiedMod>> {
    log::info!(
        "Identifying mods in modpack \"{modpack}\" (curseforge={curseforge_enabled}, modrinth={modrinth_enabled})"
    );
    let jars = unknown_jars(mc_folder, &modpack).await?;
    let found = identify(&jars, curseforge_enabled, modrinth_enabled).await;
    if let Some(error) = found.modrinth_error {
        return Err(error);
    }
    log::info!("Identified {} mod(s)", found.mods.len());
    Ok(found.mods)
}

/// A pack's unknown files, and whether the providers could be asked about them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnknownModFiles {
    pub files: Vec<UnknownModFile>,
    /// A provider lookup failed, so a jar without matches may still be
    /// published somewhere.
    pub provider_check_failed: bool,
}

/// A jar, resource pack or shader in a pack that no manifest entry installs: one
/// nothing names, or a new build saved over an uploaded file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnknownModFile {
    /// What it is called while it is on, with its folder if it isn't a mod: a
    /// [`FileInPack`] as text.
    pub file_name: String,
    /// Whether it is turned off, so that the game doesn't load it.
    #[serde(default)]
    pub is_off: bool,
    pub size: u64,
    pub sha512: String,
    pub blocker: Option<UploadBlocker>,
    /// Public provider projects that hold this exact file, ready to register. A
    /// file with any, or with `barred_on`, can't be uploaded.
    pub matches: Vec<InstalledMod>,
    /// Providers that publish this exact file too, but whose author doesn't
    /// let other apps download it, so it can't be registered from there.
    #[serde(default)]
    pub barred_on: Vec<ModSource>,
}

/// Why a jar can't be uploaded at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum UploadBlocker {
    /// The name breaks the file rules every client must be able to install.
    BadName,
    /// The file is not a jar: a resource pack, a shader, not a complete zip archive, or one with no
    /// manifest, mod loader metadata or class in it.
    NotAJar,
    /// The pack already installs this exact file under another file name.
    AlreadyInPack { name: String },
}

/// Lists the pack's unknown jars, each with what would stop its upload and
/// the provider projects that publish it. Every jar is read and hashed once.
pub async fn list_unknown_mods(
    mc_folder: &Path,
    modpack: &str,
    curseforge_enabled: bool,
    modrinth_enabled: bool,
) -> Result<UnknownModFiles> {
    let jars = unknown_jars(mc_folder, modpack).await?;
    let in_pack = get_modpack(mc_folder, modpack)
        .await?
        .map(|listed| listed.mods)
        .unwrap_or_default();
    let found = identify(&jars, curseforge_enabled, modrinth_enabled).await;
    if let Some(error) = &found.modrinth_error {
        log::warn!("Modrinth could not identify the unknown mods: {error:#}");
    }
    let files = jars
        .into_iter()
        .map(|jar| {
            let matches: Vec<InstalledMod> = found
                .mods
                .iter()
                .filter(|found: &&IdentifiedMod| found.file_name == jar.file_name)
                .map(|found| found.installed_mod.clone())
                .collect();
            let barred_on = if found.barred_on_curseforge.contains(&jar.file_name) {
                vec![ModSource::CurseForge]
            } else {
                Vec::new()
            };
            UnknownModFile {
                blocker: name_in_pack(&in_pack, &jar.sha512)
                    .map(|name| UploadBlocker::AlreadyInPack { name })
                    .or_else(|| upload_blocker(&jar.file_name, jar.is_jar)),
                matches,
                barred_on,
                is_off: !jar.is_on,
                file_name: jar.file_name,
                size: jar.size,
                sha512: jar.sha512,
            }
        })
        .collect();
    Ok(UnknownModFiles {
        files,
        provider_check_failed: found.curseforge_failed || found.modrinth_error.is_some(),
    })
}

/// Whether `file_name` may be uploaded: a portable name that ends in `.jar`,
/// as the server's `ModFileName` has it. A file named only `.jar` counts.
pub(crate) fn is_uploadable_name(file_name: &str) -> bool {
    is_portable_file_name(file_name) && has_jar_extension(file_name)
}

pub(crate) fn upload_blocker(file_name: &str, is_jar: bool) -> Option<UploadBlocker> {
    if FileInPack::read(file_name).is_some_and(|file| file.kind.is_some()) {
        Some(UploadBlocker::NotAJar)
    } else if !is_uploadable_name(file_name) {
        Some(UploadBlocker::BadName)
    } else if !is_jar {
        Some(UploadBlocker::NotAJar)
    } else {
        None
    }
}

/// The entry of `mods` that already installs a jar hashing to `sha512`,
/// named the way the user knows it. A provider entry added from an
/// identified jar records that jar's hash, so it is found too.
pub(crate) fn name_in_pack(mods: &[InstalledMod], sha512: &str) -> Option<String> {
    let entry = mods
        .iter()
        .find(|entry| entry.id == sha512 || entry.sha512.as_deref() == Some(sha512))?;
    Some(if !entry.name.is_empty() {
        entry.name.clone()
    } else {
        download_file_name(&entry.download_url).unwrap_or_else(|| entry.id.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fs::sha512_hex,
        models::ModLoader,
        modpacks::edit::create_modpack,
        test_support::{jar_bytes, setup_mc_folder},
    };

    #[tokio::test]
    async fn listed_unknown_jars_name_what_blocks_their_upload() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        let folder = modpack_path(&mc_folder, "alpha");
        std::fs::write(folder.join("My Mod ç.jar"), jar_bytes()).unwrap();
        std::fs::write(folder.join("readme.jar"), b"not a zip").unwrap();
        std::fs::write(folder.join("NUL.jar"), jar_bytes()).unwrap();

        let mut listed = list_unknown_mods(&mc_folder, "alpha", false, false)
            .await
            .unwrap();
        listed.files.sort_by(|a, b| a.file_name.cmp(&b.file_name));

        let blockers: Vec<_> = listed
            .files
            .iter()
            .map(|file| (file.file_name.as_str(), file.blocker.as_ref()))
            .collect();
        assert_eq!(
            blockers,
            [
                ("My Mod ç.jar", None),
                ("NUL.jar", Some(&UploadBlocker::BadName)),
                ("readme.jar", Some(&UploadBlocker::NotAJar)),
            ]
        );
        assert_eq!(listed.files[0].size, jar_bytes().len() as u64);
        assert_eq!(listed.files[0].sha512, sha512_hex(&jar_bytes()));
        assert!(!listed.provider_check_failed);
        assert!(upload_blocker("CON.jar", true) == Some(UploadBlocker::BadName));
        assert!(upload_blocker("mod.zip", true) == Some(UploadBlocker::BadName));
        assert!(upload_blocker("Mod.JAR", true).is_none());
    }

    #[test]
    fn a_name_ending_inside_a_character_is_not_uploadable() {
        assert!(!is_uploadable_name("a€€"));
        assert!(!is_uploadable_name("€.jar€"));
        assert!(is_uploadable_name("€.jar"));
        assert!(is_uploadable_name(".jar"));
        assert!(!is_uploadable_name("jar"));
    }

    #[test]
    fn a_jar_added_from_its_provider_is_in_the_pack_but_another_version_is_not() {
        let added = InstalledMod {
            sha512: Some(sha512_hex(&jar_bytes())),
            ..InstalledMod::minimal(
                "AANobbMI".to_string(),
                ModSource::Modrinth,
                "https://cdn.modrinth.com/data/AANobbMI/versions/x/sodium-0.6.jar".to_string(),
            )
        };
        let other_version = InstalledMod {
            sha512: Some("f".repeat(128)),
            ..added.clone()
        };

        assert_eq!(
            name_in_pack(&[added], &sha512_hex(&jar_bytes())).as_deref(),
            Some("sodium-0.6.jar")
        );
        assert_eq!(
            name_in_pack(&[other_version], &sha512_hex(&jar_bytes())),
            None
        );
    }
}
