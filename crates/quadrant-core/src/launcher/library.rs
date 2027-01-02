//! The libraries of a version: their Maven names, and which of them a computer
//! needs.
//!
//! Versions before 1.19 name a natives jar per system, which has to be
//! unpacked. Later ones list a natives jar as a library of its own and unpack
//! it themselves.

use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    str::FromStr,
};

use serde::{Deserialize, Deserializer, de::Error as _};

use super::{
    files::{Download, Expected, FileJob},
    paths::{self, untrusted},
    platform::{Arch, Os, Platform},
    rules::{self, Features, Rule},
    shared::Shared,
};
use crate::{Result, error::ErrorCode};

/// `group:artifact:version`, with `:classifier` and `@extension` after it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MavenName {
    pub group: String,
    pub artifact: String,
    pub version: String,
    pub classifier: Option<String>,
    pub extension: String,
}

impl FromStr for MavenName {
    type Err = anyhow::Error;

    fn from_str(name: &str) -> Result<Self> {
        let refused = || untrusted(format!("{name:?} is no library's name"));
        let (coordinates, extension) = name.split_once('@').unwrap_or((name, "jar"));
        let parts: Vec<_> = coordinates.split(':').collect();
        let (group, artifact, version, classifier) = match parts[..] {
            [group, artifact, version] => (group, artifact, version, None),
            [group, artifact, version, classifier] => (group, artifact, version, Some(classifier)),
            _ => return Err(refused()),
        };
        let name = Self {
            group: group.to_string(),
            artifact: artifact.to_string(),
            version: version.to_string(),
            classifier: classifier.map(str::to_string),
            extension: extension.to_string(),
        };
        // Its parts become folders.
        let empty = [
            group,
            artifact,
            version,
            extension,
            classifier.unwrap_or("x"),
        ]
        .contains(&"");
        if empty || paths::relative(&name.path()).is_err() {
            return Err(refused());
        }
        Ok(name)
    }
}

impl<'de> Deserialize<'de> for MavenName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}

impl fmt::Display for MavenName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.group, self.artifact, self.version)?;
        if let Some(classifier) = &self.classifier {
            write!(f, ":{classifier}")?;
        }
        if self.extension != "jar" {
            write!(f, "@{}", self.extension)?;
        }
        Ok(())
    }
}

impl MavenName {
    /// Where it is in a Maven repository, with slashes.
    pub fn path(&self) -> String {
        let Self {
            artifact, version, ..
        } = self;
        let classifier = self
            .classifier
            .as_ref()
            .map(|classifier| format!("-{classifier}"))
            .unwrap_or_default();
        format!(
            "{}/{artifact}/{version}/{artifact}-{version}{classifier}.{}",
            self.group.replace('.', "/"),
            self.extension
        )
    }

    fn with_classifier(&self, classifier: &str) -> Self {
        Self {
            classifier: Some(classifier.to_string()),
            ..self.clone()
        }
    }

    /// What two versions of the same library have in common. Only one of them
    /// may be on the classpath.
    fn identity(&self) -> (String, String, Option<String>, String) {
        // The jar with all of ASM is another version of ASM itself. Fabric
        // refuses to start when it finds both.
        let artifact = match self.artifact.as_str() {
            "asm-all" if self.group == "org.ow2.asm" => "asm",
            artifact => artifact,
        };
        (
            self.group.clone(),
            artifact.to_string(),
            self.classifier.clone(),
            self.extension.clone(),
        )
    }

    /// The system and processor a natives jar is for, by its classifier.
    /// `natives-macos` doesn't say which processor.
    fn natives_for(&self) -> Option<(Os, Option<Arch>)> {
        let classifier = self.classifier.as_deref()?;
        let classifier = classifier.strip_prefix("natives-").unwrap_or(classifier);
        let (os, arch) = classifier.split_once('-').unwrap_or((classifier, ""));
        let os = match os {
            "linux" => Os::Linux,
            "macos" | "osx" => Os::MacOs,
            "windows" => Os::Windows,
            _ => return None,
        };
        Some((os, Arch::parse(arch)))
    }
}

/// A file in the libraries as a version file lists it.
#[derive(Debug, Clone, Deserialize)]
struct Artifact {
    path: Option<String>,
    #[serde(flatten)]
    file: Download,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct LibraryDownloads {
    artifact: Option<Artifact>,
    classifiers: BTreeMap<String, Artifact>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Extract {
    exclude: Vec<String>,
}

/// One library of a version file.
#[derive(Debug, Clone, Deserialize)]
pub struct Library {
    pub name: MavenName,
    downloads: Option<LibraryDownloads>,
    /// The Maven repository that has it, where `downloads` doesn't say.
    url: Option<String>,
    sha1: Option<String>,
    size: Option<u64>,
    #[serde(default)]
    rules: Vec<Rule>,
    /// The classifier of the natives jar for each system.
    #[serde(default)]
    natives: BTreeMap<String, String>,
    #[serde(default)]
    extract: Extract,
}

/// A library that is needed, and its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryFile {
    pub name: MavenName,
    pub job: FileJob,
}

/// A jar whose files have to be unpacked for the game to find them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativesJar {
    pub file: LibraryFile,
    /// Files whose path starts with one of these stay in the jar.
    pub exclude: Vec<String>,
}

/// What a computer needs of a version's libraries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picked {
    /// In the order of the classpath, which the game's own jar follows.
    pub classpath: Vec<LibraryFile>,
    pub natives: Vec<NativesJar>,
}

impl Picked {
    pub fn jobs(&self) -> impl Iterator<Item = &FileJob> {
        let natives = self.natives.iter().map(|natives| &natives.file);
        self.classpath.iter().chain(natives).map(|file| &file.job)
    }
}

/// The platform a version with `libraries` runs on when the computer is
/// `computer`. A version without natives for a computer's ARM processor runs
/// in the system's emulation of x64, with a Java for x64. Linux has none, so
/// there it doesn't run.
pub fn platform_for(libraries: &[Library], computer: &Platform) -> Result<Platform> {
    if !matches!(computer.arch, Arch::Arm64 | Arch::Arm) {
        return Ok(computer.clone());
    }
    let is_native = libraries.iter().any(|library| {
        let native = library.name.natives_for() == Some((computer.os, Some(computer.arch)))
            // Other libraries bring natives for ARM too, but the game starts
            // only with LWJGL's.
            && library.name.group == "org.lwjgl";
        native || computer.os == Os::Linux && upstream_arm(&library.name, computer).is_some()
    });
    if is_native {
        Ok(computer.clone())
    } else if computer.emulates_x64() {
        Ok(computer.with_arch(Arch::X64))
    } else {
        Err(ErrorCode::GameVersionUnsupported.into())
    }
}

/// LWJGL's own build for ARM on Linux of a natives jar that Mojang has only
/// for x64. Mojang's own builds of LWJGL have the version they are made from
/// before `-mojang`.
fn upstream_arm(name: &MavenName, platform: &Platform) -> Option<MavenName> {
    let suffix = match (platform.os, platform.arch) {
        (Os::Linux, Arch::Arm64) => "natives-linux-arm64",
        (Os::Linux, Arch::Arm) => "natives-linux-arm32",
        _ => return None,
    };
    if name.group != "org.lwjgl" || name.classifier.as_deref() != Some("natives-linux") {
        return None;
    }
    let mut upstream = name.with_classifier(suffix);
    if let Some((version, _)) = name.version.split_once("-mojang") {
        upstream.version = version.to_string();
    }
    Some(upstream)
}

/// Which of `libraries` the `platform` needs, and where their files are. The
/// first of several versions of one library is taken, which is the loader's.
pub fn pick(shared: &Shared, libraries: &[Library], platform: &Platform) -> Result<Picked> {
    let none = Features::new();
    let needed: Vec<_> = libraries
        .iter()
        .filter(|library| rules::allow(&library.rules, platform, &none))
        .collect();
    let mut picked = Picked::default();
    let mut on_classpath = HashSet::new();
    let mut unpacked = HashSet::new();
    for library in &needed {
        if let Some(classifier) = library.natives.get(platform.os.name()) {
            let classifier = classifier.replace("${arch}", platform.arch.bits());
            let name = library.name.with_classifier(&classifier);
            match library.file(shared, name)? {
                Some(file) if unpacked.insert(file.name.identity()) => {
                    picked.natives.push(NativesJar {
                        file,
                        exclude: library.extract.exclude.clone(),
                    });
                }
                Some(_) => {}
                None => log::warn!("{} has no {classifier}", library.name),
            }
        }
        if is_for_another(&library.name, &needed, platform) {
            continue;
        }
        let file = match upstream_arm(&library.name, platform) {
            Some(name) => Some(from_maven(shared, name, &shared.sources.maven_central)?),
            // One with natives and no list of files has only the natives.
            None if library.downloads.is_none() && !library.natives.is_empty() => None,
            None => library.file(shared, library.name.clone())?,
        };
        if let Some(file) = file
            && on_classpath.insert(file.name.identity())
        {
            picked.classpath.push(file);
        }
    }
    Ok(picked)
}

/// The own file of each of `libraries`, whatever version of one another has.
/// These are for an installer, whose tools don't share a classpath.
pub(super) fn files_of(
    shared: &Shared,
    libraries: &[Library],
    platform: &Platform,
) -> Result<Vec<LibraryFile>> {
    let none = Features::new();
    let needed = libraries
        .iter()
        .filter(|library| rules::allow(&library.rules, platform, &none));
    let files = needed.map(|library| library.file(shared, library.name.clone()));
    files.filter_map(Result::transpose).collect()
}

/// Whether `name` is a natives jar for another system or processor. The rules
/// of a version file know only the system.
fn is_for_another(name: &MavenName, needed: &[&Library], platform: &Platform) -> bool {
    let Some((os, arch)) = name.natives_for() else {
        return false;
    };
    match arch {
        _ if os != platform.os => true,
        Some(arch) => arch != platform.arch,
        // Says nothing, so it is the one for x64, or for every processor when
        // there is none for this one.
        None if platform.arch == Arch::X64 => false,
        None if name
            .classifier
            .as_deref()
            .is_some_and(|name| name.ends_with("-patch")) =>
        {
            false
        }
        None => needed.iter().any(|other| {
            other.name.group == name.group
                && other.name.artifact == name.artifact
                && other.name.natives_for() == Some((os, Some(platform.arch)))
        }),
    }
}

fn from_maven(shared: &Shared, name: MavenName, repository: &str) -> Result<LibraryFile> {
    let path = name.path();
    Ok(LibraryFile {
        job: FileJob {
            url: Some(format!("{}/{path}", repository.trim_end_matches('/'))),
            also_at: Vec::new(),
            path: shared.libraries().join(paths::relative(&path)?),
            size: None,
            expected: Expected::Sidecar,
            executable: false,
        },
        name,
    })
}

/// Where Maven Central may have a file of Forge's repository, which has lost
/// some for a while that are not its own.
fn elsewhere(shared: &Shared, job: &FileJob) -> Vec<String> {
    let Some(path) = job.url.as_deref().and_then(|url| {
        let path = url.strip_prefix(shared.sources.forge.as_str())?;
        path.strip_prefix('/')
    }) else {
        return Vec::new();
    };
    let central = &shared.sources.maven_central;
    let mut addresses = vec![format!("{central}/{path}")];
    // Forge has Scala's modules under the group of Scala itself.
    if let Some(module) = path.strip_prefix("org/scala-lang/") {
        addresses.push(format!("{central}/org/scala-lang/modules/{module}"));
    }
    addresses
}

impl Library {
    /// The file of this library that is called `name`, which differs from its
    /// own name by the classifier. `None` when the library lists its files and
    /// that isn't one of them.
    fn file(&self, shared: &Shared, name: MavenName) -> Result<Option<LibraryFile>> {
        let is_natives = name != self.name;
        let Some(downloads) = &self.downloads else {
            let repository = self.url.as_deref().unwrap_or(&shared.sources.libraries);
            let mut file = from_maven(shared, name, repository)?;
            if let Some(sha1) = self.sha1.as_ref().filter(|_| !is_natives) {
                file.job.expected = Expected::sha1(sha1)?;
                file.job.size = self.size;
                file.job.also_at = elsewhere(shared, &file.job);
            }
            return Ok(Some(file));
        };
        let artifact = if is_natives {
            name.classifier
                .as_ref()
                .and_then(|classifier| downloads.classifiers.get(classifier))
        } else {
            downloads.artifact.as_ref()
        };
        let Some(artifact) = artifact else {
            return Ok(None);
        };
        let path = match &artifact.path {
            Some(path) => paths::relative(path)?,
            None => paths::relative(&name.path())?,
        };
        let mut job = artifact.file.job(shared.libraries().join(path))?;
        // Forge names no address for what its installer brings along.
        job.url = job.url.filter(|url| !url.is_empty());
        job.also_at = elsewhere(shared, &job);
        Ok(Some(LibraryFile { name, job }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::path::Path;

    const SHA1: &str = "da39a3ee5e6b4b0d3255bfef95601890afd80709";

    fn platform(os: Os, arch: Arch) -> Platform {
        Platform {
            os,
            arch,
            os_version: "10.0.26100".to_string(),
        }
    }

    fn modern(name: &str, os: &str) -> Value {
        let name: MavenName = name.parse().unwrap();
        json!({
            "name": name.to_string(),
            "downloads": {"artifact": {
                "path": name.path(), "sha1": SHA1, "size": 1,
                "url": format!("https://libraries.minecraft.net/{}", name.path()),
            }},
            "rules": [{"action": "allow", "os": {"name": os}}],
        })
    }

    fn libraries(value: Value) -> Vec<Library> {
        serde_json::from_value(value).unwrap()
    }

    fn names(libraries: &[Library], platform: &Platform) -> (Vec<String>, Vec<String>) {
        let picked = pick(&Shared::new(Path::new("data")), libraries, platform).unwrap();
        (
            picked
                .classpath
                .iter()
                .map(|file| file.name.to_string())
                .collect(),
            picked
                .natives
                .iter()
                .map(|natives| natives.file.name.to_string())
                .collect(),
        )
    }

    #[test]
    fn a_name_says_where_the_file_is() {
        for (name, path) in [
            (
                "org.lwjgl:lwjgl:3.3.3",
                "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar",
            ),
            (
                "org.lwjgl:lwjgl:3.3.3:natives-linux",
                "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-linux.jar",
            ),
            (
                "de.oceanlabs.mcp:mcp_config:1.20.1@zip",
                "de/oceanlabs/mcp/mcp_config/1.20.1/mcp_config-1.20.1.zip",
            ),
        ] {
            let parsed: MavenName = name.parse().unwrap();
            assert_eq!(parsed.path(), path);
            assert_eq!(parsed.to_string(), name);
        }
        for name in [
            "",
            "a:b",
            "a:b:c:d:e",
            "a:..:c",
            "a/../..:b:c",
            "a:b:../../c",
            "a::c",
            "a:b:c:",
            "a:b:c@",
            "a..b:c:d",
        ] {
            assert!(name.parse::<MavenName>().is_err(), "{name:?}");
        }
    }

    #[test]
    fn a_natives_jar_is_picked_for_the_system_and_processor() {
        let libraries = libraries(json!([
            modern("org.lwjgl:lwjgl:3.3.3:natives-linux", "linux"),
            modern("org.lwjgl:lwjgl:3.3.3:natives-macos", "osx"),
            modern("org.lwjgl:lwjgl:3.3.3:natives-macos-arm64", "osx"),
            modern("org.lwjgl:lwjgl:3.3.3:natives-windows", "windows"),
            modern("org.lwjgl:lwjgl:3.3.3:natives-windows-arm64", "windows"),
            modern("org.lwjgl:lwjgl:3.3.3:natives-windows-x86", "windows"),
            modern("com.mojang:jtracy:1.0:natives-macos", "osx"),
            modern("io.netty:netty-epoll:4.1:linux-x86_64", "linux"),
            modern("io.netty:netty-epoll:4.1:linux-aarch_64", "linux"),
            modern("it.unimi:fastutil:8:unsafe", "linux"),
        ]));
        for (os, arch, expected) in [
            (
                Os::Linux,
                Arch::X64,
                vec![
                    "org.lwjgl:lwjgl:3.3.3:natives-linux",
                    "io.netty:netty-epoll:4.1:linux-x86_64",
                    "it.unimi:fastutil:8:unsafe",
                ],
            ),
            (
                Os::Linux,
                Arch::Arm64,
                vec![
                    "org.lwjgl:lwjgl:3.3.3:natives-linux-arm64",
                    "io.netty:netty-epoll:4.1:linux-aarch_64",
                    "it.unimi:fastutil:8:unsafe",
                ],
            ),
            (
                Os::MacOs,
                Arch::Arm64,
                vec![
                    "org.lwjgl:lwjgl:3.3.3:natives-macos-arm64",
                    "com.mojang:jtracy:1.0:natives-macos",
                ],
            ),
            (
                Os::MacOs,
                Arch::X64,
                vec![
                    "org.lwjgl:lwjgl:3.3.3:natives-macos",
                    "com.mojang:jtracy:1.0:natives-macos",
                ],
            ),
            (
                Os::Windows,
                Arch::X86,
                vec!["org.lwjgl:lwjgl:3.3.3:natives-windows-x86"],
            ),
        ] {
            let platform = platform(os, arch);
            assert_eq!(platform_for(&libraries, &platform).unwrap(), platform);
            assert_eq!(names(&libraries, &platform).0, expected, "{platform:?}");
        }
    }

    #[test]
    fn arm_on_linux_takes_the_build_mojangs_is_made_from() {
        let libraries = libraries(json!([modern(
            "org.lwjgl:lwjgl-freetype:3.4.3-mojang-2.15.0:natives-linux",
            "linux"
        )]));
        let shared = Shared::new(Path::new("data"));
        let picked = pick(&shared, &libraries, &platform(Os::Linux, Arch::Arm64)).unwrap();
        assert_eq!(
            picked.classpath[0].job.url.as_deref(),
            Some(
                "https://repo1.maven.org/maven2/org/lwjgl/lwjgl-freetype/3.4.3/lwjgl-freetype-3.4.3-natives-linux-arm64.jar"
            )
        );
        assert_eq!(picked.classpath[0].job.expected, Expected::Sidecar);
    }

    #[test]
    fn old_versions_have_their_natives_unpacked_and_may_need_emulation() {
        let natives = |classifier: &str| json!({"path": format!("x/{classifier}.jar"), "sha1": SHA1, "size": 1, "url": "https://libraries.minecraft.net/x"});
        let libraries = libraries(json!([{
            "name": "org.lwjgl.lwjgl:lwjgl-platform:2.9.4",
            "natives": {"linux": "natives-linux", "osx": "natives-osx", "windows": "natives-windows-${arch}"},
            "extract": {"exclude": ["META-INF/"]},
            "downloads": {"classifiers": {
                "natives-linux": natives("natives-linux"),
                "natives-windows-64": natives("natives-windows-64"),
            }},
        }]));
        let linux = platform(Os::Linux, Arch::X64);
        let (classpath, natives) = names(&libraries, &linux);
        assert!(classpath.is_empty());
        assert_eq!(
            natives,
            ["org.lwjgl.lwjgl:lwjgl-platform:2.9.4:natives-linux"]
        );
        let windows = names(&libraries, &platform(Os::Windows, Arch::X64)).1;
        assert_eq!(
            windows,
            ["org.lwjgl.lwjgl:lwjgl-platform:2.9.4:natives-windows-64"]
        );

        for os in [Os::MacOs, Os::Windows] {
            let runs_as = platform_for(&libraries, &platform(os, Arch::Arm64)).unwrap();
            assert_eq!(runs_as.arch, Arch::X64);
        }
        let refused = platform_for(&libraries, &platform(Os::Linux, Arch::Arm64)).unwrap_err();
        assert_eq!(refused.to_string(), "errorGameVersionUnsupported");
    }

    #[test]
    fn a_loaders_library_replaces_the_games() {
        let libraries = libraries(json!([
            {"name": "org.ow2.asm:asm:9.9", "url": "https://maven.fabricmc.net/", "sha1": SHA1, "size": 5},
            {"name": "net.fabricmc:intermediary:1.21", "url": "https://maven.fabricmc.net"},
            {"name": "org.ow2.asm:asm:9.3"},
            {"name": "org.ow2.asm:asm-tree:9.3"},
            {"name": "net.minecraftforge:forge:1.20", "downloads": {"artifact": {
                "path": "net/minecraftforge/forge/1.20/forge.jar", "sha1": SHA1, "size": 1, "url": ""}}},
        ]));
        let shared = Shared::new(Path::new("data"));
        let picked = pick(&shared, &libraries, &platform(Os::Linux, Arch::X64)).unwrap();
        let jobs: Vec<_> = picked
            .jobs()
            .map(|job| (job.url.as_deref(), job.size, job.expected.clone()))
            .collect();
        let sha1 = Expected::Sha1(SHA1.to_string());
        assert_eq!(
            jobs,
            [
                (
                    Some("https://maven.fabricmc.net/org/ow2/asm/asm/9.9/asm-9.9.jar"),
                    Some(5),
                    sha1.clone()
                ),
                (
                    Some(
                        "https://maven.fabricmc.net/net/fabricmc/intermediary/1.21/intermediary-1.21.jar"
                    ),
                    None,
                    Expected::Sidecar
                ),
                (
                    Some(
                        "https://libraries.minecraft.net/org/ow2/asm/asm-tree/9.3/asm-tree-9.3.jar"
                    ),
                    None,
                    Expected::Sidecar
                ),
                (None, Some(1), sha1),
            ]
        );
    }

    #[test]
    fn all_of_asm_does_not_join_a_loaders_asm() {
        let libraries = libraries(json!([
            {"name": "org.ow2.asm:asm:9.9"},
            {"name": "org.ow2.asm:asm-tree:9.9"},
            {"name": "org.ow2.asm:asm-all:4.1"},
        ]));
        let (classpath, _) = names(&libraries, &platform(Os::Linux, Arch::X64));
        assert_eq!(
            classpath,
            ["org.ow2.asm:asm:9.9", "org.ow2.asm:asm-tree:9.9"]
        );
    }

    #[test]
    fn a_path_out_of_the_libraries_is_refused() {
        let libraries = libraries(json!([{"name": "a:b:1", "downloads": {"artifact": {
            "path": "../../evil.jar", "sha1": SHA1, "size": 1, "url": "https://libraries.minecraft.net/x"}}}]));
        let shared = Shared::new(Path::new("data"));
        assert!(pick(&shared, &libraries, &platform(Os::Linux, Arch::X64)).is_err());
    }
}
