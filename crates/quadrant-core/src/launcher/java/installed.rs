//! The Javas that are already on this computer. Each is known by the `release`
//! file every Java since 7 has, so none is started to find out.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use super::{Java, check::check, folders_in, major_of, program_at};
use crate::{
    Result,
    error::ErrorCode,
    launcher::platform::{Arch, Os, Platform},
};

/// Every Java found where systems, package managers and tools put them, the
/// newest first. [`check`](super::check) says whether one works.
pub fn find_installed() -> Vec<Java> {
    find_in(homes())
}

/// The Javas in a folder that the user added: it is one, or has several in
/// folders of their own. Only a Java that doesn't say in a file what it is gets
/// started.
pub async fn in_folder(folder: &Path) -> Result<Vec<Java>> {
    let mut homes = vec![folder.to_path_buf()];
    let found = tokio::task::spawn_blocking(move || {
        homes.extend(folders_in(&homes[0]));
        find_in(homes)
    })
    .await?;
    if !found.is_empty() {
        return Ok(found);
    }
    if !program_at(folder).is_file() {
        return Err(ErrorCode::NoJavaInFolder.into());
    }
    Ok(vec![check(folder).await?])
}

fn find_in(homes: Vec<PathBuf>) -> Vec<Java> {
    let mut seen = HashSet::new();
    let mut found: Vec<_> = homes
        .into_iter()
        .flat_map(|home| [home.join("Contents").join("Home"), home.join("jre"), home])
        // Distributions have several names for one, as links.
        .filter_map(|home| real_path(&home))
        .filter(|home| seen.insert(home.clone()))
        .filter_map(|home| describe(&home))
        .collect();
    found.sort_by_cached_key(|java| {
        let newest = std::cmp::Reverse(super::numbers(&java.version));
        (std::cmp::Reverse(java.major), newest, java.program.clone())
    });
    found
}

/// The real path, without the `\\?\` that Windows puts before one and Java
/// can't start from.
fn real_path(path: &Path) -> Option<PathBuf> {
    let path = path.canonicalize().ok()?;
    let plain = path
        .to_str()
        .and_then(|path| path.strip_prefix(r"\\?\"))
        .filter(|path| !path.starts_with("UNC"));
    Some(plain.map(PathBuf::from).unwrap_or(path))
}

fn describe(home: &Path) -> Option<Java> {
    let program = home.join("bin").join(Platform::current().os.java_program());
    if !program.is_file() {
        return None;
    }
    let release = std::fs::read_to_string(home.join("release")).ok()?;
    let value = |wanted: &str| {
        release.lines().find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == wanted).then(|| value.trim().trim_matches('"').to_string())
        })
    };
    let version = value("JAVA_VERSION")?;
    Some(Java {
        program,
        major: major_of(&version)?,
        version,
        vendor: value("IMPLEMENTOR"),
        arch: value("OS_ARCH").and_then(|arch| Arch::parse(&arch)),
        managed: false,
    })
}

fn homes() -> Vec<PathBuf> {
    let mut homes = Vec::new();
    homes.extend(std::env::var_os("JAVA_HOME").map(PathBuf::from));
    let os = Platform::current().os;
    let path = std::env::var_os("PATH").unwrap_or_default();
    for folder in std::env::split_paths(&path) {
        // macOS has a program there that asks to install Java.
        if folder.is_absolute() && !(os == Os::MacOs && folder == Path::new("/usr/bin")) {
            let program = folder.join(os.java_program()).canonicalize();
            let home = program
                .ok()
                .and_then(|program| Some(program.parent()?.parent()?.into()));
            homes.extend::<Option<PathBuf>>(home);
        }
    }
    let mut parents: Vec<PathBuf> = Vec::new();
    if let Some(home) = dirs::home_dir() {
        parents.push(home.join(".jdks"));
        parents.push(home.join(".gradle").join("jdks"));
        parents.push(home.join(".sdkman").join("candidates").join("java"));
        parents.push(home.join(".local/share/mise/installs/java"));
        if os == Os::MacOs {
            parents.push(home.join("Library/Java/JavaVirtualMachines"));
        }
    }
    match os {
        Os::Linux => {
            for parent in [
                "/usr/lib/jvm",
                "/usr/lib64/jvm",
                "/usr/java",
                "/opt/jdk",
                "/opt",
            ] {
                parents.push(parent.into());
            }
        }
        Os::MacOs => {
            parents.push("/Library/Java/JavaVirtualMachines".into());
            for brew in ["/opt/homebrew/opt", "/usr/local/opt"] {
                homes.extend(
                    folders_in(Path::new(brew))
                        .into_iter()
                        .map(|formula| formula.join("libexec/openjdk.jdk")),
                );
            }
        }
        Os::Windows => {
            let programs = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"];
            for programs in programs.into_iter().filter_map(std::env::var_os) {
                let programs = PathBuf::from(programs);
                for programs in [programs.join("Programs"), programs] {
                    for vendor in [
                        "Java",
                        "Eclipse Adoptium",
                        "AdoptOpenJDK",
                        "Microsoft",
                        "Zulu",
                        "Amazon Corretto",
                        "BellSoft",
                        "Semeru",
                        "GraalVM",
                    ] {
                        parents.push(programs.join(vendor));
                    }
                }
            }
        }
    }
    homes.extend(parents.iter().flat_map(|parent| folders_in(parent)));
    homes
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[cfg(unix)]
    #[tokio::test]
    async fn a_folder_is_a_java_or_has_several() {
        let dir = tempdir().unwrap();
        let make = |name: &str, release: Option<&str>| {
            let home = dir.path().join(name);
            std::fs::create_dir_all(home.join("bin")).unwrap();
            let program = home.join("bin/java");
            std::fs::write(&program, "#!/bin/sh\necho ' java.version = 9.0.4' >&2\n").unwrap();
            crate::launcher::files::make_executable(&program).unwrap();
            if let Some(version) = release {
                let release = format!("JAVA_VERSION=\"{version}\"\n");
                std::fs::write(home.join("release"), release).unwrap();
            }
            home
        };
        let empty = in_folder(dir.path()).await.unwrap_err();
        assert_eq!(empty.to_string(), "errorNoJavaInFolder");
        let one = make("one", Some("17.0.2"));
        make("two", Some("21.0.5"));
        let silent = make("silent", None);
        let majors = async |folder: &Path| {
            let found = in_folder(folder).await.unwrap();
            found.iter().map(|java| java.major).collect::<Vec<_>>()
        };
        assert_eq!(majors(dir.path()).await, [21, 17]);
        assert_eq!(majors(&one).await, [17]);
        assert_eq!(majors(&silent).await, [9]);
    }

    #[test]
    fn a_java_is_known_by_its_release_file() {
        let dir = tempdir().unwrap();
        let make = |name: &str, release: Option<&str>| {
            let home = dir.path().join(name);
            std::fs::create_dir_all(home.join("bin")).unwrap();
            let program = Platform::current().os.java_program();
            std::fs::write(home.join("bin").join(program), "").unwrap();
            if let Some(release) = release {
                std::fs::write(home.join("release"), release).unwrap();
            }
            home
        };
        let homes = vec![
            make(
                "old",
                Some("JAVA_VERSION=\"1.8.0_442\"\nOS_ARCH=\"amd64\"\n"),
            ),
            make(
                "new",
                Some("IMPLEMENTOR=\"Arch Linux\"\nJAVA_VERSION=\"21.0.5\"\nOS_ARCH=\"aarch64\"\n"),
            ),
            make("new", None),
            make("unknown", None),
            dir.path().join("missing"),
        ];
        let found: Vec<_> = find_in(homes)
            .into_iter()
            .map(|java| (java.major, java.vendor, java.arch))
            .collect();
        assert_eq!(
            found,
            [
                (21, Some("Arch Linux".to_string()), Some(Arch::Arm64)),
                (8, None, Some(Arch::X64)),
            ]
        );
    }
}
