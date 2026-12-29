//! Zink: Mesa's OpenGL, which draws with the graphics driver's Vulkan.
//!
//! - Linux has Mesa anyway, and variables make the game use it. They are the
//!   ones of Mesa and of libglvnd, which chooses between Mesa and NVIDIA.
//! - Windows gets a build of Mesa from the project mesa-dist-win. A program
//!   takes an `opengl32.dll` beside itself instead of the driver's, so it is
//!   put beside a copy of the Java that only games with Zink run with.
//! - macOS isn't offered: programs there can only use Apple's own OpenGL, and
//!   it has no Vulkan driver of its own either.

use std::{
    collections::HashSet,
    io::Read as _,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, anyhow};
use sha1::{Digest as _, Sha1};

use super::{
    files::{self, Check, Expected, FileJob},
    install::OnProgress,
    java::Java,
    natives::PartialFolder,
    platform::{Arch, Os, Platform},
    shared::Shared,
};
use crate::{
    Result,
    error::ErrorCode,
    models::{EnvVar, GraphicsChoice, InstallProgress, Step},
};

/// The build of Mesa for Windows. To update it, take the hash that GitHub's
/// list of releases has for `mesa3d-<version>-release-msvc.7z`.
const MESA: &str = "26.3.3";
const MESA_SHA256: &str = "13e1eac06eae95235d9fc539479e76249aae620073db2a9f3724c25a4d92f48c";
const MESA_SIZE: u64 = 66_311_245;
/// Out of the 47 files in it, what OpenGL takes. The first one is what a
/// program loads.
const MESA_FILES: [&str; 2] = ["opengl32.dll", "libgallium_wgl.dll"];

/// Why Zink can't work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZinkProblem {
    /// It isn't offered for macOS.
    System,
    /// There is no build of Mesa for Windows on ARM.
    Processor,
    /// No graphics driver with Vulkan was found.
    NoVulkan,
    /// This Linux has no Mesa.
    NoMesa,
}

/// Looks whether Zink could work for a game that runs as `platform`. It only
/// looks for files: a driver whose Vulkan is too old shows when the game
/// starts.
pub fn zink_problem(platform: &Platform) -> Option<ZinkProblem> {
    match (platform.os, platform.arch) {
        (Os::MacOs, _) => Some(ZinkProblem::System),
        (Os::Windows, Arch::Arm | Arch::Arm64) => Some(ZinkProblem::Processor),
        (Os::Windows, _) => {
            let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
            let loader = Path::new(&root).join("System32").join("vulkan-1.dll");
            (!loader.is_file()).then_some(ZinkProblem::NoVulkan)
        }
        (Os::Linux, _) => linux_problem(&vulkan_folders(), &egl_folders()),
    }
}

fn linux_problem(vulkan: &[PathBuf], egl: &[PathBuf]) -> Option<ZinkProblem> {
    let drivers = vulkan.iter().filter_map(|folder| folder.read_dir().ok());
    let has_driver = drivers.flatten().flatten().any(|driver| {
        let name = driver.file_name().to_string_lossy().into_owned();
        // Mesa's `lvp` draws with the processor. Zink on that would work, but
        // nobody wants it.
        name.ends_with(".json") && !name.starts_with("lvp_")
    });
    if !has_driver && std::env::var_os("VK_DRIVER_FILES").is_none() {
        Some(ZinkProblem::NoVulkan)
    } else if mesas_egl(egl).is_none() {
        Some(ZinkProblem::NoMesa)
    } else {
        None
    }
}

fn data_folders() -> Vec<PathBuf> {
    let listed = std::env::var_os("XDG_DATA_DIRS").unwrap_or_default();
    let mut folders: Vec<_> = std::env::split_paths(&listed)
        .filter(|folder| folder.is_absolute())
        .collect();
    folders.extend(dirs::data_dir());
    folders.extend(["/usr/local/share", "/usr/share", "/etc"].map(PathBuf::from));
    // NixOS, and the graphics drivers in a Flatpak.
    folders.push("/run/opengl-driver/share".into());
    for library in ["/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu"] {
        folders.push(Path::new(library).join("GL"));
        folders.push(Path::new(library).join("GL").join("default").join("share"));
    }
    folders
}

fn vulkan_folders() -> Vec<PathBuf> {
    let folders = data_folders().into_iter();
    folders
        .map(|folder| folder.join("vulkan").join("icd.d"))
        .collect()
}

fn egl_folders() -> Vec<PathBuf> {
    let folders = data_folders().into_iter();
    folders
        .map(|folder| folder.join("glvnd").join("egl_vendor.d"))
        .collect()
}

/// The file that tells libglvnd where Mesa's EGL is.
fn mesas_egl(folders: &[PathBuf]) -> Option<PathBuf> {
    folders
        .iter()
        .map(|folder| folder.join("50_mesa.json"))
        .find(|file| file.is_file())
}

/// What the game needs to be drawn as chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Graphics {
    /// The Java to start, which can be a copy.
    pub java: Java,
    /// Variables for the game. The user's own ones go over them.
    pub env: Vec<EnvVar>,
}

/// Gets ready what `choice` needs. `java` is the one for the game, which runs
/// as `platform`.
pub async fn prepare(
    shared: &Shared,
    choice: GraphicsChoice,
    java: &Java,
    platform: &Platform,
    check: Check,
    report: OnProgress<'_>,
) -> Result<Graphics> {
    let mut graphics = Graphics {
        java: java.clone(),
        env: Vec::new(),
    };
    if choice == GraphicsChoice::Default {
        return Ok(graphics);
    }
    match zink_problem(platform) {
        Some(problem @ (ZinkProblem::System | ZinkProblem::Processor)) => {
            return Err(anyhow!("no Zink here: {problem:?}").context(ErrorCode::ZinkUnavailable));
        }
        // What was looked for can be in an unusual place.
        Some(problem) => log::warn!("Zink may not work: {problem:?}"),
        None => {}
    }
    if platform.os == Os::Windows {
        let mesa = install_mesa(shared, platform.arch, check, report).await?;
        let (shared, java) = (shared.clone(), java.clone());
        graphics.java =
            tokio::task::spawn_blocking(move || java_with(&shared, &java, &mesa, check)).await??;
        graphics.env = vec![variable("GALLIUM_DRIVER", "zink")];
    } else {
        graphics.env = linux_variables(mesas_egl(&egl_folders()));
    }
    Ok(graphics)
}

fn variable(name: &str, value: &str) -> EnvVar {
    EnvVar {
        name: name.to_string(),
        value: value.to_string(),
    }
}

fn linux_variables(egl: Option<PathBuf>) -> Vec<EnvVar> {
    let mut variables = vec![
        variable("MESA_LOADER_DRIVER_OVERRIDE", "zink"),
        // For where Mesa finds no device and turns to its software drivers.
        variable("GALLIUM_DRIVER", "zink"),
        // Games on X11 and Xwayland use GLX, those on Wayland EGL.
        variable("__GLX_VENDOR_LIBRARY_NAME", "mesa"),
    ];
    if let Some(egl) = egl {
        variables.push(variable(
            "__EGL_VENDOR_LIBRARY_FILENAMES",
            &egl.to_string_lossy(),
        ));
    }
    variables
}

/// Mesa's files for programs of the processor `arch`, unpacked once.
async fn install_mesa(
    shared: &Shared,
    arch: Arch,
    check: Check,
    report: OnProgress<'_>,
) -> Result<PathBuf> {
    let folder = shared.mesa().join(MESA);
    // The folder in the archive is called the same.
    let files = folder.join(arch.name());
    let is_there = MESA_FILES.iter().all(|file| files.join(file).is_file());
    if is_there && check == Check::Quick {
        return Ok(files);
    }
    let archive = shared.mesa().join(format!("mesa3d-{MESA}.7z"));
    let download = FileJob {
        url: Some(format!(
            "{}/{MESA}/mesa3d-{MESA}-release-msvc.7z",
            shared.sources.mesa
        )),
        path: archive.clone(),
        size: Some(MESA_SIZE),
        expected: Expected::Sha256(MESA_SHA256.to_string()),
        executable: false,
    };
    let report = |transfer| {
        report(InstallProgress {
            step: Step::Graphics,
            transfer,
        })
    };
    files::fetch_all(vec![download], Check::Full, &report).await?;
    tokio::task::spawn_blocking(move || {
        let partial = PartialFolder::beside(&folder)?;
        unpack_mesa(&archive, &partial.0)?;
        partial.repair(&folder)?;
        std::fs::remove_file(&archive)?;
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    Ok(files)
}

/// Unpacks what is needed for both processors.
fn unpack_mesa(archive: &Path, folder: &Path) -> Result<()> {
    let wanted: Vec<_> = [Arch::X64, Arch::X86]
        .iter()
        .flat_map(|arch| MESA_FILES.map(|file| (arch.name(), file)))
        .collect();
    let mut found = 0;
    let password = sevenz_rust2::Password::empty();
    let mut archive =
        sevenz_rust2::ArchiveReader::open(archive, password).context(ErrorCode::BadResponse)?;
    archive
        .for_each_entries(|entry, contents| {
            // Only these names are ever written.
            let name = entry.name().replace('\\', "/");
            let wanted = wanted
                .iter()
                .find(|(arch, file)| name == format!("{arch}/{file}"));
            if let Some((arch, file)) = wanted {
                let folder = folder.join(arch);
                std::fs::create_dir_all(&folder)?;
                let mut to = std::fs::File::create(folder.join(file))?;
                std::io::copy(contents, &mut to)?;
                found += 1;
            } else {
                // Files are packed together, so what isn't wanted has to be
                // read all the same.
                std::io::copy(&mut contents.take(u64::MAX), &mut std::io::sink())?;
            }
            Ok(true)
        })
        .context(ErrorCode::BadResponse)?;
    if found != wanted.len() {
        return Err(anyhow!("Mesa's archive lacks files").context(ErrorCode::BadResponse));
    }
    Ok(())
}

/// In a copy of a Java, the folder it is a copy of.
const COPY_OF: &str = "copy-of.txt";

/// A copy of `java` with the files of `mesa` beside its program. It takes next
/// to no room, since it shares the files with the original.
fn java_with(shared: &Shared, java: &Java, mesa: &Path, check: Check) -> Result<Java> {
    let unusable = || anyhow!("{} has no folder of its own", java.program.display());
    let home = java
        .program
        .parent()
        .and_then(Path::parent)
        .filter(|home| home.join("lib").is_dir())
        .ok_or_else(unusable)
        .context(ErrorCode::ZinkUnavailable)?;
    let of = format!("{MESA} {} {}", java.version, home.display());
    let name = format!("java-{}", &hex::encode(Sha1::digest(of))[..12]);
    let folder = shared.mesa().join(name);
    if !folder.is_dir() || check == Check::Full {
        let partial = PartialFolder::beside(&folder)?;
        link_folder(home, &partial.0)?;
        for file in MESA_FILES {
            link_file(&mesa.join(file), &partial.0.join("bin").join(file))?;
        }
        std::fs::write(partial.0.join(COPY_OF), &*home.to_string_lossy())?;
        partial.repair(&folder)?;
    }
    let program = java.program.file_name().ok_or_else(unusable)?;
    Ok(Java {
        program: folder.join("bin").join(program),
        ..java.clone()
    })
}

/// Deletes the builds of Mesa that updates have replaced, and the copies of
/// Javas that are gone or have a newer copy. Returns how many went. Don't call
/// it while a game runs.
pub fn delete_replaced(shared: &Shared) -> usize {
    let entries = std::fs::read_dir(shared.mesa()).into_iter().flatten();
    let mut folders: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort_by_cached_key(|folder| {
        let made = folder.join(COPY_OF).metadata();
        std::cmp::Reverse(made.and_then(|file| file.modified()).ok())
    });
    let mut copied = HashSet::new();
    folders.retain(
        |folder| match std::fs::read_to_string(folder.join(COPY_OF)) {
            Ok(home) => !Path::new(&home).is_dir() || !copied.insert(home),
            Err(_) => !folder.ends_with(MESA),
        },
    );
    let deleted = folders.iter().filter(|folder| {
        std::fs::remove_dir_all(folder)
            .inspect_err(|error| log::warn!("Couldn't delete {}: {error}", folder.display()))
            .is_ok()
    });
    deleted.count()
}

fn link_folder(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let to = to.join(entry.file_name());
        if entry.path().is_dir() {
            link_folder(&entry.path(), &to)?;
        } else {
            link_file(&entry.path(), &to)?;
        }
    }
    Ok(())
}

/// Copies where the disk can't have one file under two names.
fn link_file(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        std::fs::remove_file(to)?;
    }
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).with_context(|| format!("couldn't copy {}", from.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn linux_needs_a_vulkan_driver_and_mesa() {
        let dir = tempdir().unwrap();
        let (vulkan, egl) = (dir.path().join("vulkan"), dir.path().join("egl"));
        let problem = || linux_problem(std::slice::from_ref(&vulkan), std::slice::from_ref(&egl));
        write(&vulkan.join("lvp_icd.x86_64.json"), "{}");
        assert_eq!(problem(), Some(ZinkProblem::NoVulkan));
        write(&vulkan.join("radeon_icd.x86_64.json"), "{}");
        assert_eq!(problem(), Some(ZinkProblem::NoMesa));
        write(&egl.join("50_mesa.json"), "{}");
        assert_eq!(problem(), None);
        let variables = linux_variables(mesas_egl(&[egl]));
        assert!(variables[3].value.ends_with("50_mesa.json"));
        assert_eq!(linux_variables(None).len(), 3);
    }

    #[tokio::test]
    async fn only_who_wants_zink_gets_something() {
        let dir = tempdir().unwrap();
        let shared = Shared::new(dir.path());
        let java = java(Path::new("/java/bin/java"));
        let prepare = async |choice, os| {
            let platform = Platform {
                os,
                arch: Arch::X64,
                os_version: String::new(),
            };
            prepare(&shared, choice, &java, &platform, Check::Quick, &|_| {}).await
        };
        let default = prepare(GraphicsChoice::Default, Os::MacOs).await.unwrap();
        assert!(default.env.is_empty() && default.java == java);
        let zink = prepare(GraphicsChoice::Zink, Os::Linux).await.unwrap();
        assert!(zink.env.len() >= 3 && zink.java == java);
        let refused = prepare(GraphicsChoice::Zink, Os::MacOs).await.unwrap_err();
        assert_eq!(
            crate::error::user_facing(refused).to_string(),
            "errorZinkUnavailable"
        );
    }

    fn java(program: &Path) -> Java {
        Java {
            program: program.to_path_buf(),
            major: 21,
            version: "21.0.9".to_string(),
            vendor: None,
            arch: None,
            managed: true,
        }
    }

    #[test]
    fn mesa_goes_beside_a_copy_of_java() {
        let dir = tempdir().unwrap();
        let shared = Shared::new(dir.path());
        std::fs::create_dir_all(shared.mesa()).unwrap();
        let home = dir.path().join("jdk");
        for file in ["bin/java.exe", "lib/modules", "lib/server/jvm.dll"] {
            write(&home.join(file), file);
        }
        let mesa = dir.path().join("mesa");
        for file in MESA_FILES {
            write(&mesa.join(file), file);
        }
        let original = java(&home.join("bin/java.exe"));
        let with_mesa = |java: &Java, check| java_with(&shared, java, &mesa, check);
        let copy = with_mesa(&original, Check::Quick).unwrap();
        assert!(copy.program.starts_with(shared.mesa()));
        assert!(copy.program.with_file_name("opengl32.dll").is_file());
        assert!(copy.program.is_file());
        assert!(!home.join("bin/opengl32.dll").exists());
        assert_eq!(with_mesa(&original, Check::Quick).unwrap(), copy);

        // Repairing Java replaces its files, and then the copy's too.
        let module = copy.program.ancestors().nth(2).unwrap().join("lib/modules");
        std::fs::write(&module, "damaged").unwrap();
        std::fs::remove_file(home.join("lib/modules")).unwrap();
        write(&home.join("lib/modules"), "lib/modules");
        assert_eq!(with_mesa(&original, Check::Full).unwrap(), copy);
        assert_eq!(std::fs::read(&module).unwrap(), b"lib/modules");

        // The copies go with what they are of, and when there is a newer one.
        write(&shared.mesa().join("1.0/x64/opengl32.dll"), "old");
        write(&shared.mesa().join(MESA).join("x64/opengl32.dll"), "new");
        assert_eq!(delete_replaced(&shared), 1);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let updated = Java {
            version: "21.0.10".to_string(),
            ..original.clone()
        };
        let newer = with_mesa(&updated, Check::Quick).unwrap();
        assert_eq!(delete_replaced(&shared), 1);
        assert!(newer.program.is_file() && !copy.program.exists());
        std::fs::rename(&home, dir.path().join("gone")).unwrap();
        assert_eq!(delete_replaced(&shared), 1);
        assert!(!newer.program.exists() && shared.mesa().join(MESA).is_dir());
        // The one in Windows' own folder is only a stand-in.
        write(&dir.path().join("system/bin/java.exe"), "");
        let stand_in = java(&dir.path().join("system/bin/java.exe"));
        assert!(with_mesa(&stand_in, Check::Quick).is_err());
    }

    #[tokio::test]
    #[ignore = "downloads Mesa"]
    async fn the_real_archive_has_what_is_needed() {
        let folder = dirs::cache_dir()
            .unwrap()
            .join("quadrant-launcher")
            .join("install-test");
        let shared = Shared::new(&folder);
        std::fs::create_dir_all(shared.mesa()).unwrap();
        let files = install_mesa(&shared, Arch::X64, Check::Full, &|_| {})
            .await
            .unwrap();
        for file in MESA_FILES {
            let start = std::fs::read(files.join(file)).unwrap();
            assert_eq!(&start[..2], b"MZ");
            println!("{file}: {} bytes", start.len());
        }
    }
}
