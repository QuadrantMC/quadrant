//! The dedicated server of a loader in a folder that runs it.
//!
//! Fabric and Quilt say which libraries one needs, and a small jar that names
//! them starts it. Forge and NeoForge have an installer for it that patches
//! Minecraft's server. The jars that the installer would fetch are fetched before
//! it runs, with the hashes it lists or those of their repositories. By itself it
//! only gets texts, over HTTPS and without a hash: the list of Forge's mirrors,
//! and since Minecraft 1.17 Mojang's names for the game's classes.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context as _, anyhow};
use reqwest::Url;
use zip::write::SimpleFileOptions;

use super::{
    AT_START, LoaderVersion, PinnedLoader, archive, choose, fabric_like, forge,
    installer::AnyProfile, versions,
};
use crate::{
    Result,
    error::ErrorCode,
    launcher::{
        files::{self, Check, Expected, FileJob, OnTransfer},
        java,
        library::{self, LibraryFile},
        paths,
        platform::Platform,
        shared::Shared,
        version::{Version, VersionFile},
    },
    models::{JavaChoice, ModLoader},
    proxy,
};

/// The loaders whose server this can set up.
pub const WITH_SERVER: [ModLoader; 4] = [
    ModLoader::Fabric,
    ModLoader::Quilt,
    ModLoader::Forge,
    ModLoader::NeoForge,
];

/// Patching the game can take a while on an old computer.
const PATIENCE: Duration = Duration::from_secs(30 * 60);
const INSTALLER: &str = "loader-installer.jar";
/// Where the servers of these loaders and everybody's installers look for it.
const GAME: &str = "server.jar";

/// What starts a server in its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerStart {
    /// This jar.
    Jar(String),
    /// Java with the arguments in one of these files, with `/` in their paths.
    Arguments { unix: String, windows: String },
}

/// Puts the server of the Minecraft version `game` with `loader` into `folder`,
/// which is empty. To cancel it, drop the future.
pub async fn put_server(
    shared: &Shared,
    game: &Version,
    loader: &PinnedLoader,
    folder: &Path,
    report: OnTransfer<'_>,
) -> Result<ServerStart> {
    if !WITH_SERVER.contains(&loader.kind) {
        return Err(ErrorCode::ServerLoaderUnsupported.into());
    }
    let target = Target {
        shared,
        game,
        folder,
        platform: library::platform_for(&game.libraries, Platform::current())?,
        report,
    };
    match loader.kind {
        ModLoader::Fabric | ModLoader::Quilt => target.like_fabric(loader).await,
        _ => target.like_forge(loader).await,
    }
}

struct Target<'a> {
    shared: &'a Shared,
    game: &'a Version,
    folder: &'a Path,
    platform: Platform,
    report: OnTransfer<'a>,
}

impl Target<'_> {
    /// What it takes to have Minecraft's server at `path` in the folder.
    fn game_at(&self, path: &Path) -> Result<FileJob> {
        let server = self.game.server.as_ref();
        let server = server.ok_or(ErrorCode::ServerUnavailable)?;
        server.job(self.folder.join(path))
    }

    /// Fetches `jobs` and puts `libraries` into the folder. The launcher keeps
    /// those, since the game with the loader has most of them too. Returns their
    /// paths in the folder.
    async fn fetch(
        &self,
        mut jobs: Vec<FileJob>,
        libraries: Vec<LibraryFile>,
    ) -> Result<Vec<String>> {
        jobs.extend(libraries.iter().map(|library| library.job.clone()));
        files::fetch_all(jobs, Check::Quick, self.report).await?;
        let (kept, folder) = (self.shared.libraries(), self.folder.to_path_buf());
        let copy = move || {
            let copied = libraries.iter().map(|library| {
                let path = library.job.path.strip_prefix(&kept)?;
                let names = path.iter().map(|name| name.to_string_lossy());
                let path = format!("libraries/{}", names.collect::<Vec<_>>().join("/"));
                let to = folder.join(&path);
                std::fs::create_dir_all(to.parent().context("a library has a folder")?)?;
                std::fs::copy(&library.job.path, to)?;
                Ok(path)
            });
            copied.collect()
        };
        tokio::task::spawn_blocking(copy).await?
    }

    async fn like_fabric(&self, loader: &PinnedLoader) -> Result<ServerStart> {
        let (kind, minecraft) = (loader.kind, self.game.minecraft.as_str());
        let about = fabric_like::server_file(self.shared, kind, minecraft, &loader.version).await?;
        let libraries = library::files_of(self.shared, &about.libraries, &self.platform)?;
        let libraries = self
            .fetch(vec![self.game_at(Path::new(GAME))?], libraries)
            .await?;
        let name = match kind {
            ModLoader::Quilt => "quilt-server-launch.jar",
            _ => "fabric-server-launch.jar",
        };
        let folder = self.folder.to_path_buf();
        let write = move || {
            let starter = match about.launcher_main_class {
                Some(class) => class,
                None => fabrics_starter(&folder, &libraries)?,
            };
            write_starter(&folder.join(name), &starter, &about.main_class, &libraries)
        };
        tokio::task::spawn_blocking(write).await??;
        Ok(ServerStart::Jar(name.to_string()))
    }

    async fn like_forge(&self, loader: &PinnedLoader) -> Result<ServerStart> {
        let (kind, minecraft) = (loader.kind, self.game.minecraft.as_str());
        let exactly = LoaderVersion::Exact {
            version: loader.version.clone(),
        };
        let listed = versions(self.shared, kind, minecraft, AT_START).await?;
        let listed = choose(&listed, &exactly).ok_or(ErrorCode::LoaderUnavailable)?;
        let address = forge::installer(self.shared, kind, minecraft, listed);
        let installer = self.folder.join(INSTALLER);
        let download = FileJob {
            url: Some(address.clone()),
            path: installer.clone(),
            size: None,
            expected: Expected::Sidecar,
            executable: false,
        };
        files::fetch_all(vec![download], Check::Quick, self.report).await?;
        let path = installer.clone();
        let needed = tokio::task::spawn_blocking(move || Needed::read(&path)).await??;
        let game = self.game_at(&needed.game_path(minecraft)?)?;
        let mut libraries = library::files_of(self.shared, &needed.libraries, &self.platform)?;
        // The others are in the installer, or it makes them.
        libraries.retain(|library| library.job.url.is_some());
        self.fetch(vec![game], libraries).await?;
        self.run_installer(&installer, &address).await?;
        let folder = self.folder.to_path_buf();
        tokio::task::spawn_blocking(move || {
            for left in [
                INSTALLER,
                "loader-installer.jar.sha1",
                "loader-installer.jar.log",
                "installer.log",
                "run.sh",
                "run.bat",
                "user_jvm_args.txt",
                "README.txt",
            ] {
                let _ = std::fs::remove_file(folder.join(left));
            }
            find_start(&folder)
        })
        .await?
    }

    async fn run_installer(&self, installer: &Path, address: &str) -> Result<()> {
        let failed = |what: String| {
            anyhow!("the installer of the server {what}").context(ErrorCode::LoaderInstallFailed)
        };
        let java = java::install(
            self.shared,
            &JavaChoice::Automatic { vendor: None },
            &self.game.java,
            &self.platform,
            Check::Quick,
            self.report,
        )
        .await?;
        log::info!("Running the installer of a server from {address}");
        let mut command = tokio::process::Command::new(&java.program);
        java::forget_leftovers(command.as_std_mut());
        command
            .args(proxy::for_java(&Url::parse(address)?))
            .arg("-Djava.awt.headless=true")
            .arg("-jar")
            .arg(installer)
            .arg("--installServer")
            .current_dir(self.folder)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let output = tokio::time::timeout(PATIENCE, command.output())
            .await
            .map_err(|_| failed("takes too long".to_string()))??;
        if output.status.success() {
            return Ok(());
        }
        let printed = [output.stdout, output.stderr].concat();
        let printed = String::from_utf8_lossy(&printed);
        let lines: Vec<_> = printed.lines().collect();
        let last = lines[lines.len().saturating_sub(30)..].join("\n");
        Err(failed(format!("ended with {}:\n{last}", output.status)))
    }
}

/// What an installer wants to have.
struct Needed {
    libraries: Vec<library::Library>,
    game: Option<String>,
}

impl Needed {
    fn read(installer: &Path) -> Result<Self> {
        let mut archive = archive::open(installer)?;
        let profile = match archive::read_entry(&mut archive, "install_profile.json")? {
            AnyProfile::Current(profile) => profile,
            AnyProfile::Old(profile) => {
                return Ok(Self {
                    libraries: profile.server_libraries()?,
                    game: None,
                });
            }
        };
        let name = profile.json.trim_start_matches('/');
        let version: VersionFile = archive::read_entry(&mut archive, name)?;
        Ok(Self {
            libraries: [profile.libraries, version.libraries].concat(),
            game: profile.server_jar,
        })
    }

    /// Where the installer looks for Minecraft's server.
    fn game_path(&self, minecraft: &str) -> Result<PathBuf> {
        let Some(path) = &self.game else {
            return Ok(format!("minecraft_server.{minecraft}.jar").into());
        };
        let path = path
            .replace("{LIBRARY_DIR}", "libraries")
            .replace("{MINECRAFT_VERSION}", minecraft)
            .replace("{ROOT}/", "");
        paths::relative(&path)
    }
}

/// What the installer made to start the server with.
fn find_start(folder: &Path) -> Result<ServerStart> {
    for made in [
        "net/neoforged/neoforge",
        "net/neoforged/forge",
        "net/minecraftforge/forge",
    ] {
        let versions = format!("libraries/{made}");
        for version in std::fs::read_dir(folder.join(&versions))
            .into_iter()
            .flatten()
        {
            let version = version?.file_name().to_string_lossy().into_owned();
            let [unix, windows] =
                ["unix", "win"].map(|os| format!("{versions}/{version}/{os}_args.txt"));
            if is_plain(&unix) && folder.join(&unix).is_file() && folder.join(&windows).is_file() {
                return Ok(ServerStart::Arguments { unix, windows });
            }
        }
    }
    for entry in std::fs::read_dir(folder)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.ends_with(".jar") && name.contains("forge") && is_plain(&name) {
            return Ok(ServerStart::Jar(name));
        }
    }
    Err(anyhow!("the installer left nothing that starts").context(ErrorCode::LoaderInstallFailed))
}

/// Whether `path` means the same in a script of any system.
fn is_plain(path: &str) -> bool {
    path.chars()
        .all(|it| it.is_ascii_alphanumeric() || "._+-/".contains(it))
}

/// What starts Fabric's server, which moved with its version 0.12.
fn fabrics_starter(folder: &Path, libraries: &[String]) -> Result<String> {
    const NOW: &str = "net.fabricmc.loader.impl.launch.server.FabricServerLauncher";
    const BEFORE: &str = "net.fabricmc.loader.launch.server.FabricServerLauncher";
    let entry = format!("{}.class", NOW.replace('.', "/"));
    for library in libraries.iter().filter(|it| it.contains("/fabric-loader/")) {
        if archive::open(&folder.join(library))?
            .index_for_name(&entry)
            .is_some()
        {
            return Ok(NOW.to_string());
        }
    }
    Ok(BEFORE.to_string())
}

/// Writes a jar with nothing of its own in it. It tells Java what to start with
/// which `libraries`.
fn write_starter(path: &Path, starter: &str, main_class: &str, libraries: &[String]) -> Result<()> {
    if [starter, main_class]
        .iter()
        .any(|it| it.contains(char::is_whitespace))
    {
        return Err(paths::untrusted(format!(
            "{starter:?} or {main_class:?} is no class"
        )));
    }
    let mut jar = zip::ZipWriter::new(std::fs::File::create(path)?);
    let options = SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
    jar.start_file("META-INF/MANIFEST.MF", options)?;
    for line in [
        "Manifest-Version: 1.0".to_string(),
        format!("Main-Class: {starter}"),
        format!("Class-Path: {}", libraries.join(" ")),
    ] {
        jar.write_all(folded(&line).as_bytes())?;
    }
    jar.start_file("fabric-server-launch.properties", options)?;
    writeln!(jar, "launch.mainClass={main_class}")?;
    jar.finish()?;
    Ok(())
}

/// A line of a manifest has at most 72 bytes, and goes on in the next one after
/// a space.
fn folded(line: &str) -> String {
    let mut folded = String::new();
    let mut length = 0;
    for character in line.chars() {
        if length + character.len_utf8() > 72 {
            folded.push_str("\r\n ");
            length = 1;
        }
        folded.push(character);
        length += character.len_utf8();
    }
    folded.push_str("\r\n");
    folded
}

#[cfg(test)]
mod tests;
