//! Mojang's builds of Java: a list by platform and component, and for each a
//! list of its files.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{Java, Record, build_folder, major_of};
use crate::{
    Result,
    launcher::{
        files::{self, Check, FileJob, OnTransfer},
        manifest::RELAXED,
        paths::{self, untrusted},
        platform::{Arch, Os, Platform},
        shared::Shared,
        version::{Download, JavaRequirement},
    },
};

type List = HashMap<String, HashMap<String, Vec<Listed>>>;

#[derive(Debug, Clone, Deserialize)]
struct Listed {
    manifest: Download,
    version: ListedVersion,
}

#[derive(Debug, Clone, Deserialize)]
struct ListedVersion {
    name: String,
    released: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
struct Manifest {
    files: HashMap<String, Entry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Entry {
    Directory,
    File {
        downloads: Downloads,
        #[serde(default)]
        executable: bool,
    },
    Link {
        target: String,
    },
}

/// There is also an `lzma`, which isn't used: it saves half of the traffic but
/// needs both hashes checked and the file unpacked.
#[derive(Debug, Clone, Deserialize)]
struct Downloads {
    raw: Download,
}

/// One build that can be installed.
pub(super) struct Build {
    component: String,
    major: u32,
    listed: Listed,
}

fn platform_key(platform: &Platform) -> Option<&'static str> {
    Some(match (platform.os, platform.arch) {
        (Os::Linux, Arch::X64) => "linux",
        (Os::Linux, Arch::X86) => "linux-i386",
        (Os::MacOs, Arch::X64) => "mac-os",
        (Os::MacOs, Arch::Arm64) => "mac-os-arm64",
        (Os::Windows, Arch::X64) => "windows-x64",
        (Os::Windows, Arch::X86) => "windows-x86",
        (Os::Windows, Arch::Arm64) => "windows-arm64",
        _ => return None,
    })
}

async fn builds(shared: &Shared, platform: &Platform) -> Result<Vec<Build>> {
    let Some(key) = platform_key(platform) else {
        return Ok(Vec::new());
    };
    let path = shared.runtimes().join("mojang.json");
    let mut list: List = files::cached_list(&shared.sources.java, &path, RELAXED).await?;
    let mut builds: Vec<_> = list
        .remove(key)
        .unwrap_or_default()
        .into_iter()
        // That one is a launcher and no Java.
        .filter(|(component, _)| component != "minecraft-java-exe")
        .filter_map(|(component, listed)| {
            let listed = listed
                .into_iter()
                .max_by_key(|build| build.version.released)?;
            Some(Build {
                major: major_of(&listed.version.name)?,
                component,
                listed,
            })
        })
        .collect();
    // Of two with the same version the one that isn't for snapshots, whose
    // name is the longer one.
    builds.sort_by_key(|build| {
        let released = std::cmp::Reverse(build.listed.version.released);
        (released, build.component.len(), build.component.clone())
    });
    Ok(builds)
}

/// The build for `wanted`: the component a version names, or else the newest
/// one of the same major version. `None` when Mojang has none for `platform`.
pub(super) async fn find(
    shared: &Shared,
    wanted: &JavaRequirement,
    platform: &Platform,
) -> Result<Option<Build>> {
    let mut builds = builds(shared, platform).await?;
    let position = builds
        .iter()
        .position(|build| Some(&build.component) == wanted.component.as_ref())
        .or_else(|| builds.iter().position(|build| build.major == wanted.major));
    Ok(position.map(|position| builds.swap_remove(position)))
}

pub(super) async fn majors(shared: &Shared, platform: &Platform) -> Result<Vec<u32>> {
    let builds = builds(shared, platform).await?;
    Ok(builds.into_iter().map(|build| build.major).collect())
}

pub(super) async fn install(
    shared: &Shared,
    build: &Build,
    platform: &Platform,
    check: Check,
    report: OnTransfer<'_>,
) -> Result<Java> {
    let version = &build.listed.version.name;
    let parent = build_folder(shared, paths::file_name(&build.component)?, platform);
    let folder = parent.join(paths::file_name(version)?);

    let list = parent.join(format!("{version}.files.json"));
    let job = build.listed.manifest.job(list.clone())?;
    // By its hash: a build can change and keep its version.
    files::fetch_all(vec![job], Check::Full, &|_| {}).await?;
    let manifest: Manifest = files::read_json(&list)?;
    let plan = Plan::new(manifest, &folder)?;

    files::fetch_all(plan.files, check, report).await?;
    for folder in plan.folders {
        std::fs::create_dir_all(folder)?;
    }
    for (link, target) in plan.links {
        make_link(&link, &target)?;
    }
    let complete = Record::read(&folder, platform);
    if let Some(java) = complete.filter(|java| &java.version == version) {
        return Ok(java);
    }
    let record = Record {
        major: build.major,
        version: version.clone(),
        vendor: "Mojang".to_string(),
        program: plan.program,
    };
    record.write(&folder)?;
    Record::read(&folder, platform)
        .ok_or_else(|| untrusted(format!("the Java {version} has no program")))
}

/// What the list of files means on this disk.
struct Plan {
    files: Vec<FileJob>,
    folders: Vec<PathBuf>,
    links: Vec<(PathBuf, String)>,
    /// The `java` program, with slashes.
    program: String,
}

impl Plan {
    fn new(manifest: Manifest, root: &Path) -> Result<Self> {
        let mut plan = Self {
            files: Vec::new(),
            folders: Vec::new(),
            links: Vec::new(),
            program: String::new(),
        };
        let links: Vec<PathBuf> = manifest
            .files
            .iter()
            .filter(|(_, entry)| matches!(entry, Entry::Link { .. }))
            .map(|(path, _)| paths::relative(path))
            .collect::<Result<_>>()?;
        for (name, entry) in manifest.files {
            let path = paths::relative(&name)?;
            // Behind a link a path would lead somewhere else than it says.
            let behind_link = links
                .iter()
                .any(|link| path != *link && path.starts_with(link));
            if behind_link {
                return Err(untrusted(format!("{name:?} is behind a link")));
            }
            let to = root.join(&path);
            match entry {
                Entry::Directory => plan.folders.push(to),
                Entry::File {
                    downloads,
                    executable,
                } => {
                    if name == "bin/java" || name.ends_with("/bin/java") || name == "bin/java.exe" {
                        plan.program = name;
                    }
                    let mut job = downloads.raw.job(to)?;
                    job.executable = executable;
                    plan.files.push(job);
                }
                Entry::Link { target } => {
                    paths::link_target(&path, &target)?;
                    plan.links.push((to, target));
                }
            }
        }
        if plan.program.is_empty() {
            return Err(untrusted("the Java has no program".to_string()));
        }
        Ok(plan)
    }
}

#[cfg(unix)]
fn make_link(link: &Path, target: &str) -> Result<()> {
    if link
        .read_link()
        .is_ok_and(|there| there == Path::new(target))
    {
        return Ok(());
    }
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = crate::download::PartialDownload(files::partial_path(link));
    std::os::unix::fs::symlink(target, &partial.0)?;
    Ok(std::fs::rename(&partial.0, link)?)
}

/// Mojang's builds for Windows have no links, which would need a privilege.
#[cfg(not(unix))]
fn make_link(link: &Path, _target: &str) -> Result<()> {
    Err(untrusted(format!("{} is a link", link.display())))
}
