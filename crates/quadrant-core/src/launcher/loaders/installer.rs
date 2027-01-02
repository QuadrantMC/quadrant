//! What an installer of Forge or NeoForge does, without its window. There are
//! two kinds: since Minecraft 1.12.2 it lists [`processors`] that make the
//! patched game, and before that it only holds the loader's jar.

use std::{collections::HashSet, path::Path};

use anyhow::Context as _;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    archive::{extract, open, read_entry, without_signature},
    processors::{self, Profile},
    record::OwnFile,
};
use crate::{
    Result,
    error::ErrorCode,
    launcher::{
        files::{self, Check, Expected, FileJob, OnTransfer},
        library::{self, Library, LibraryFile, MavenName},
        paths::{self, untrusted},
        shared::Shared,
        version::{Version, VersionFile},
    },
    models::JavaVendor,
};

/// What an installer left.
pub(super) struct Made {
    pub version_file: Value,
    pub files: Vec<OwnFile>,
}

/// What is being installed.
pub(super) struct Job<'a> {
    pub shared: &'a Shared,
    pub minecraft: &'a str,
    /// The id the version file gets.
    pub id: &'a str,
    /// Whose Java the installer runs with where they have one.
    pub vendor: Option<JavaVendor>,
    /// Hears of downloads and of the processors that ran.
    pub report: OnTransfer<'a>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum AnyProfile {
    Old(Box<OldProfile>),
    Current(Box<Profile>),
}

/// Up to 1.12.2.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OldProfile {
    install: OldInstall,
    version_info: Value,
}

impl OldProfile {
    /// What the server needs besides the loader's jar, which the installer has.
    pub(super) fn server_libraries(&self) -> Result<Vec<Library>> {
        let libraries = self.version_info["libraries"].as_array();
        let needed = libraries
            .into_iter()
            .flatten()
            .filter(|library| library["serverreq"] == true)
            .map(|library| {
                let mut library = library.clone();
                // The first is that of the jar, a second one that of the jar
                // unpacked and packed again.
                if let Some(sha1) = library["checksums"].get(0).cloned() {
                    library["sha1"] = sha1;
                }
                serde_json::from_value(library)
            });
        needed
            .collect::<std::result::Result<_, _>>()
            .context(ErrorCode::BadResponse)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldInstall {
    /// The loader's jar as a library.
    path: MavenName,
    /// The same in the installer.
    file_path: String,
    minecraft: String,
    /// Whether the game's jar must lose its signature, since the loader
    /// changes its classes.
    #[serde(default)]
    strip_meta: bool,
}

/// Runs the installer at `address`. One at a time for a Minecraft version, see
/// [`record::lock_installs`](super::record::lock_installs).
pub(super) async fn install(job: &Job<'_>, address: String) -> Result<Made> {
    let folder = job.shared.loaders().join("installers");
    let installer = folder.join(format!("{}.jar", paths::file_name(job.id)?));
    let download = FileJob {
        url: Some(address),
        also_at: Vec::new(),
        path: installer.clone(),
        size: None,
        expected: Expected::Sidecar,
        executable: false,
    };
    files::fetch_all(vec![download], Check::Quick, job.report).await?;
    let made = async {
        let path = installer.clone();
        let profile = tokio::task::spawn_blocking(move || {
            read_entry::<AnyProfile>(&mut open(&path)?, "install_profile.json")
        });
        match profile.await?? {
            AnyProfile::Old(profile) => install_old(job, &installer, *profile).await,
            AnyProfile::Current(profile) => install_current(job, &installer, &profile).await,
        }
    }
    .await;
    // It has several MB, and nothing needs it again.
    let _ = std::fs::remove_file(files::kept_sidecar(&installer));
    let _ = std::fs::remove_file(&installer);
    made
}

async fn install_old(job: &Job<'_>, installer: &Path, profile: OldProfile) -> Result<Made> {
    let OldProfile {
        install,
        version_info,
    } = profile;
    check_minecraft(job, &install.minecraft)?;
    if install.strip_meta {
        let version = Version::load(job.shared, job.minecraft).await?;
        let game = job.shared.client_jar(job.minecraft)?;
        let download = version.client.job(game.clone())?;
        files::fetch_all(vec![download], Check::Quick, job.report).await?;
        let own = job.shared.client_jar(job.id)?;
        tokio::task::spawn_blocking(move || without_signature(&game, &own)).await??;
    }
    let (shared, installer) = (job.shared.clone(), installer.to_path_buf());
    tokio::task::spawn_blocking(move || {
        let path = install.path.path();
        let to = shared.libraries().join(paths::relative(&path)?);
        extract(&mut open(&installer)?, &install.file_path, &to)?;
        let jar = OwnFile::of(&shared, &path, true)?;
        Ok(Made {
            version_file: old_version_file(version_info, &install.path, &jar)?,
            files: vec![jar],
        })
    })
    .await?
}

/// The version file of an old installer, where the loader's `jar` can be
/// found and what only a server needs is gone.
fn old_version_file(mut file: Value, name: &MavenName, jar: &OwnFile) -> Result<Value> {
    let libraries = file
        .get_mut("libraries")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| untrusted("the installer lists no libraries".to_string()))?;
    libraries.retain(|library| library["clientreq"] != false);
    for library in libraries {
        if library["name"] == name.to_string() {
            library["downloads"] = json!({
                "artifact": {"path": jar.path, "sha1": jar.stamp.sha1, "size": jar.stamp.size, "url": ""},
            });
        }
    }
    Ok(file)
}

async fn install_current(job: &Job<'_>, installer: &Path, profile: &Profile) -> Result<Made> {
    let shared = job.shared;
    check_minecraft(job, &profile.minecraft)?;
    if profile.spec > 1 {
        return Err(untrusted(format!(
            "an installer of kind {} is not known",
            profile.spec
        )));
    }
    let version = Version::load(shared, job.minecraft).await?;
    let computer = crate::launcher::platform::Platform::current();
    let platform = library::platform_for(&version.libraries, computer)?;

    let mut archive = open(installer)?;
    let version_file: Value = read_entry(&mut archive, profile.json.trim_start_matches('/'))?;
    let readable = VersionFile::deserialize(&version_file).context(ErrorCode::BadResponse)?;
    let tools = library::files_of(shared, &profile.libraries, &platform)?;
    let libraries = library::files_of(shared, &readable.libraries, &platform)?;

    let game = shared.client_jar(job.minecraft)?;
    let mut jobs = vec![version.client.job(game.clone())?];
    let mut brought = Vec::new();
    let mut to_be_made = Vec::new();
    for LibraryFile { job, .. } in tools.iter().chain(&libraries) {
        let path = library_path(shared, &job.path)?;
        if archive.index_for_name(&format!("maven/{path}")).is_some() {
            brought.push((path, job.clone()));
        } else if job.url.is_some() {
            jobs.push(job.clone());
        } else {
            to_be_made.push(job.clone());
        }
    }
    let brought = tokio::task::spawn_blocking(move || {
        for (path, job) in &brought {
            extract(&mut archive, &format!("maven/{path}"), &job.path)?;
        }
        Ok::<_, anyhow::Error>(brought)
    })
    .await??;
    // This checks what was brought, too.
    jobs.extend(brought.iter().map(|(_, job)| job.clone()));
    let fetched = files::fetch_all(jobs, Check::Full, job.report).await;
    fetched.map_err(super::lacking::file_not_found)?;

    let mut listed = HashSet::new();
    for tool in &tools {
        listed.insert(library_path(shared, &tool.job.path)?);
    }
    let made = processors::run(&processors::Work {
        shared,
        profile,
        installer,
        game: &game,
        java: (&version.java, &platform),
        vendor: job.vendor,
        listed: &listed,
        report: job.report,
    })
    .await?;
    files::fetch_all(to_be_made, Check::Quick, &|_| {}).await?;

    let shared = shared.clone();
    tokio::task::spawn_blocking(move || {
        let made: HashSet<String> = brought
            .into_iter()
            .map(|(path, _)| path)
            .chain(made)
            .collect();
        let own = made.iter().map(|path| OwnFile::of(&shared, path, true));
        // The game finds these by itself, so the version file doesn't always
        // name them.
        let named = listed.difference(&made);
        let files = own.chain(named.map(|path| OwnFile::of(&shared, path, false)));
        Ok(Made {
            version_file,
            files: files.collect::<Result<_>>()?,
        })
    })
    .await?
}

fn check_minecraft(job: &Job<'_>, installs: &str) -> Result<()> {
    if installs != job.minecraft {
        return Err(untrusted(format!(
            "the installer of {} is for Minecraft {installs:?}",
            job.id
        )));
    }
    Ok(())
}

/// Where in the libraries `path` is, with slashes.
fn library_path(shared: &Shared, path: &Path) -> Result<String> {
    let path = path.strip_prefix(shared.libraries())?;
    let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
    Ok(parts.join("/"))
}

#[cfg(test)]
mod tests;
