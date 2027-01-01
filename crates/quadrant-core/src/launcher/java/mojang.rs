//! Mojang's builds of Java: a list by platform and component, and for each a
//! list of its files.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{Java, Record, major_of};
use crate::{
    Result,
    launcher::{
        files::{self, Check, Download, FileJob, OnTransfer},
        manifest::RELAXED,
        paths::{self, untrusted},
        platform::{Arch, Os, Platform},
        shared::Shared,
        version::JavaRequirement,
    },
    models::JavaVendor,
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
    pub component: String,
    major: u32,
    listed: Listed,
}

impl Build {
    pub fn version(&self) -> &str {
        &self.listed.version.name
    }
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

/// What there is of `major`, the newest first. Mojang takes what it replaced out
/// of its list.
pub(super) async fn releases(
    shared: &Shared,
    major: u32,
    platform: &Platform,
) -> Result<Vec<Build>> {
    let mut builds = builds(shared, platform).await?;
    builds.retain(|build| build.major == major);
    builds.dedup_by(|a, b| a.version() == b.version());
    Ok(builds)
}

/// Installs `build` into a folder of its own in `parent`.
pub(super) async fn install(
    parent: &Path,
    build: &Build,
    platform: &Platform,
    check: Check,
    report: OnTransfer<'_>,
) -> Result<Java> {
    let version = &build.listed.version.name;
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
        vendor: JavaVendor::Mojang.name().to_string(),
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{
        launcher::{java, sources::Sources},
        models::JavaChoice,
    };
    use httpmock::prelude::*;
    use serde_json::{Value, json};
    use sha1::{Digest as _, Sha1};
    use tempfile::{TempDir, tempdir};

    struct Mojang {
        server: MockServer,
        dir: TempDir,
    }

    impl Mojang {
        fn new() -> Self {
            Self {
                server: MockServer::start(),
                dir: tempdir().unwrap(),
            }
        }

        fn file(&self, path: &str, body: &str) -> Value {
            self.server.mock(|when, then| {
                when.path(path);
                then.status(200).body(body);
            });
            json!({
                "url": self.server.url(path),
                "sha1": hex::encode(Sha1::digest(body)),
                "size": body.len(),
            })
        }

        /// Offers `files` as version `name` of a component for Java 21.
        fn offer(&self, name: &str, files: Value) {
            let manifest = json!({"files": files}).to_string();
            let manifest = self.file(&format!("/{name}/manifest.json"), &manifest);
            let list = json!({"linux": {
                "java-runtime-delta": [{
                    "manifest": manifest,
                    "version": {"name": name, "released": "2026-01-01T00:00:00+00:00"},
                }],
                "minecraft-java-exe": [],
            }});
            self.file("/java/all.json", &list.to_string());
        }

        fn shared(&self) -> Shared {
            Shared::with_sources(self.dir.path(), Sources::at(&self.server.base_url()))
        }

        async fn install(&self, choice: JavaChoice, major: u32) -> Result<Java> {
            let linux = Platform {
                os: Os::Linux,
                arch: Arch::X64,
                os_version: String::new(),
            };
            let wanted = JavaRequirement {
                component: Some("java-runtime-delta".to_string()),
                major,
                wants_old_builds: false,
            };
            java::install(
                &self.shared(),
                &choice,
                &wanted,
                &linux,
                Check::Quick,
                &|_| {},
            )
            .await
        }

        fn forget_lists(&self) {
            self.server.reset();
            std::fs::remove_file(self.shared().runtimes().join("mojang.json")).unwrap();
        }
    }

    #[tokio::test]
    async fn a_java_comes_with_its_links_and_an_older_one_helps_out() {
        let mojang = Mojang::new();
        let java = mojang.file("/java", "program");
        let files = json!({
            "bin": {"type": "directory"},
            "empty": {"type": "directory"},
            "bin/java": {"type": "file", "executable": true, "downloads": {"raw": java}},
            "lib/deep/java": {"type": "link", "target": "../../bin/java"},
        });
        mojang.offer("21.0.1", files.clone());
        let first = mojang.install(JavaChoice::default(), 21).await.unwrap();
        assert_eq!((first.major, first.version.as_str()), (21, "21.0.1"));
        let folder = first.program.parent().unwrap().parent().unwrap();
        assert!(folder.join("empty").is_dir());
        let link = folder.join("lib/deep/java");
        assert_eq!(std::fs::read(&link).unwrap(), b"program");
        assert!(link.is_symlink());
        let mojangs_21 = JavaChoice::Managed {
            vendor: JavaVendor::Mojang,
            major: 21,
            version: None,
        };
        let same = mojang.install(mojangs_21, 8).await;
        assert_eq!(same.unwrap(), first);

        // An update that can't be fetched leaves the one that is there.
        mojang.forget_lists();
        mojang.offer(
            "21.0.2",
            json!({
                "bin/java": {"type": "file", "downloads": {"raw": {
                    "url": mojang.server.url("/broken"), "size": 7,
                    "sha1": "da39a3ee5e6b4b0d3255bfef95601890afd80709"}}},
            }),
        );
        mojang.server.mock(|when, then| {
            when.path("/broken");
            then.status(503);
        });
        assert_eq!(
            mojang.install(JavaChoice::default(), 21).await.unwrap(),
            first
        );
        // One that can is taken.
        mojang.forget_lists();
        mojang.file("/java", "program");
        mojang.offer("21.0.3", files);
        let updated = mojang.install(JavaChoice::default(), 21).await.unwrap();
        assert_eq!(updated.version, "21.0.3");
        assert!(first.program.is_file());
    }

    #[tokio::test]
    async fn a_java_can_not_write_outside_its_folder() {
        for (name, entry) in [
            ("a", json!({"type": "link", "target": "../../../x"})),
            ("../../a", json!({"type": "directory"})),
            ("bin/java/x", json!({"type": "directory"})),
        ] {
            let mojang = Mojang::new();
            let mut files = json!({"bin/java": {"type": "link", "target": "../x"}});
            if !name.starts_with("bin") {
                let java = mojang.file("/java", "program");
                files = json!({"bin/java": {"type": "file", "downloads": {"raw": java}}});
            }
            files[name] = entry;
            mojang.offer("21.0.1", files);
            let refused = mojang.install(JavaChoice::default(), 21).await.unwrap_err();
            let refused = crate::error::user_facing(refused);
            assert_eq!(refused.to_string(), "errorBadResponse", "{name}");
        }
    }
}
