//! Azul Zulu, which has builds for more platforms than the others.

use serde::Deserialize;

use super::archive::{Archive, Build};
use crate::{
    Result,
    launcher::{
        files,
        manifest::RELAXED,
        platform::{Arch, Os, Platform},
        shared::Shared,
    },
    models::JavaVendor,
};

#[derive(Debug, Clone, Deserialize)]
struct Package {
    name: String,
    download_url: String,
    java_version: Vec<u32>,
    #[serde(default)]
    distro_version: Vec<u32>,
    sha256_hash: String,
    size: u64,
}

/// Azul's newest build of `major`, or `None` when it has none for `platform`.
pub(super) async fn find(
    shared: &Shared,
    major: u32,
    platform: &Platform,
) -> Result<Option<Build>> {
    let builds = list(shared, major, platform, false).await?;
    Ok(builds.into_iter().next())
}

/// Every release of `major` that Azul has for `platform`, the newest first. Of
/// several builds of the same one it is the newest.
pub(super) async fn releases(
    shared: &Shared,
    major: u32,
    platform: &Platform,
) -> Result<Vec<Build>> {
    let mut builds = list(shared, major, platform, true).await?;
    builds.dedup_by(|a, b| a.version == b.version);
    Ok(builds)
}

async fn list(shared: &Shared, major: u32, platform: &Platform, every: bool) -> Result<Vec<Build>> {
    let (os, os_in_name, kind) = match platform.os {
        Os::Linux => ("linux", "linux", "tar.gz"),
        Os::MacOs => ("macos", "macosx", "tar.gz"),
        Os::Windows => ("windows", "win", "zip"),
    };
    let (arch, arch_in_name) = match platform.arch {
        Arch::X86 => ("x86", "i686"),
        Arch::X64 => ("x64", "x64"),
        Arch::Arm => ("arm", "aarch32hf"),
        Arch::Arm64 => ("aarch64", "aarch64"),
    };
    // The list also has those for musl, and for "arm" the 64-bit ones.
    let ending = format!("-{os_in_name}_{arch_in_name}.{kind}");
    // A few versions exist only with the compiler.
    for image in ["jre", "jdk"] {
        let url = format!(
            "{}/metadata/v1/zulu/packages/?java_version={major}&os={os}&arch={arch}&archive_type={kind}&java_package_type={image}&javafx_bundled=false&crac_supported=false&latest={}&release_status=ga&availability_types=CA&page=1&page_size=100&include_fields=sha256_hash,size",
            shared.sources.azul, !every
        );
        let all = if every { "-all" } else { "" };
        let path = shared
            .runtimes()
            .join(format!("zulu-{major}-{image}-{os}-{arch}{all}.json"));
        let packages = match files::cached_list::<Vec<Package>>(&url, &path, RELAXED).await {
            Err(error) if crate::error::is_not_found(&error) => Vec::new(),
            packages => packages?,
        };
        let mut packages: Vec<_> = packages
            .into_iter()
            .filter(|package| package.java_version.first() == Some(&major))
            .filter_map(|package| {
                let release = package.name.strip_suffix(&ending)?.to_string();
                Some((release, package))
            })
            .collect();
        packages.sort_by_cached_key(|(_, package)| {
            let version = (package.java_version.clone(), package.distro_version.clone());
            std::cmp::Reverse(version)
        });
        if !packages.is_empty() {
            return Ok(packages.into_iter().map(build(major)).collect());
        }
    }
    Ok(Vec::new())
}

fn build(major: u32) -> impl Fn((String, Package)) -> Build {
    move |(release, package)| {
        let version: Vec<_> = package.java_version.iter().map(u32::to_string).collect();
        Build {
            vendor: JavaVendor::Zulu,
            major,
            release,
            version: version.join("."),
            archive: Archive {
                name: package.name,
                url: package.download_url,
                size: package.size,
                sha256: package.sha256_hash,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::sources::Sources;
    use httpmock::prelude::*;
    use serde_json::json;

    #[tokio::test]
    async fn the_newest_build_for_the_platform_is_taken() {
        let server = MockServer::start();
        let package = |name: &str, version: [u32; 3]| {
            json!({"name": name, "download_url": server.url(format!("/{name}")),
                "java_version": version, "sha256_hash": "00", "size": 1})
        };
        let packages = json!([
            package("zulu21.50-ca-jre21.0.9-linux_x64.tar.gz", [21, 0, 9]),
            package("zulu21.54-ca-jre21.0.13-linux_musl_x64.tar.gz", [21, 0, 13]),
            package("zulu21.54-ca-jre21.0.13-linux_aarch64.tar.gz", [21, 0, 13]),
            package("zulu21.52-ca-jre21.0.11-linux_x64.tar.gz", [21, 0, 11]),
        ]);
        server.mock(|when, then| {
            when.path("/azul/metadata/v1/zulu/packages/")
                .query_param("java_version", "21")
                .query_param("java_package_type", "jre");
            then.status(200).body(packages.to_string());
        });
        let dir = tempfile::tempdir().unwrap();
        let shared = Shared::with_sources(dir.path(), Sources::at(&server.base_url()));
        let on = |arch| Platform {
            os: Os::Linux,
            arch,
            os_version: String::new(),
        };
        let build = find(&shared, 21, &on(Arch::X64)).await.unwrap().unwrap();
        assert_eq!(build.release, "zulu21.52-ca-jre21.0.11");
        assert_eq!(build.version, "21.0.11");
        for (major, arch) in [(21, Arch::X86), (17, Arch::X64)] {
            assert!(find(&shared, major, &on(arch)).await.unwrap().is_none());
        }
    }
}
