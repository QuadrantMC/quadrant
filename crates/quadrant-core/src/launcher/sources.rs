//! The servers the launcher asks, and the only ones it takes files from.

use std::time::Duration;

use once_cell::sync::Lazy;
use reqwest::{Url, redirect::Policy};

use super::paths::untrusted;
use crate::{
    Result,
    error::ErrorCode,
    http::{check_status, get_user_agent, shared_client_builder},
};

/// Where everything starts from. The addresses of single files come out of
/// what these answer, and have to pass [`trusted`].
#[derive(Debug, Clone)]
pub struct Sources {
    pub version_list: String,
    /// Mojang's Java for every system.
    pub java: String,
    /// Eclipse Temurin.
    pub adoptium: String,
    /// IBM Semeru.
    pub semeru: String,
    /// Azul Zulu.
    pub azul: String,
    /// The game's sounds, languages and other assets by their hash.
    pub assets: String,
    /// Mojang's own files by their hash.
    pub objects: String,
    /// The Maven repository of the libraries whose file names no address.
    pub libraries: String,
    /// Has LWJGL's own builds, which Mojang doesn't offer for ARM on Linux.
    pub maven_central: String,
    /// The lists and version files of the loaders that work like Fabric.
    pub fabric: String,
    pub quilt: String,
    pub legacy_fabric: String,
    pub ornithe: String,
    pub babric: String,
    /// The Maven repository with Forge's versions and installers.
    pub forge: String,
    /// Which versions of Forge are recommended.
    pub forge_marks: String,
    /// The Maven repository with NeoForge's versions and installers.
    pub neoforge: String,
    /// The releases of Mesa's OpenGL for Windows.
    pub mesa: String,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            version_list: "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json".into(),
            java: "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json".into(),
            adoptium: "https://api.adoptium.net".into(),
            semeru: "https://api.adoptopenjdk.net".into(),
            azul: "https://api.azul.com".into(),
            assets: "https://resources.download.minecraft.net".into(),
            objects: "https://launcher.mojang.com/v1/objects".into(),
            libraries: "https://libraries.minecraft.net".into(),
            maven_central: "https://repo1.maven.org/maven2".into(),
            fabric: "https://meta.fabricmc.net/v2".into(),
            quilt: "https://meta.quiltmc.org/v3".into(),
            legacy_fabric: "https://meta.legacyfabric.net/v2".into(),
            ornithe: "https://meta.ornithemc.net/v3".into(),
            babric: "https://meta.babric.glass-launcher.net/v2".into(),
            forge: "https://maven.minecraftforge.net".into(),
            forge_marks: "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json".into(),
            neoforge: "https://maven.neoforged.net".into(),
            mesa: "https://github.com/pal1000/mesa-dist-win/releases/download".into(),
        }
    }
}

impl Sources {
    /// A stand-in at `base` for all of them.
    #[cfg(any(test, feature = "test-support"))]
    pub fn at(base: &str) -> Self {
        Self {
            version_list: format!("{base}/version_manifest_v2.json"),
            java: format!("{base}/java/all.json"),
            adoptium: format!("{base}/adoptium"),
            semeru: format!("{base}/semeru"),
            azul: format!("{base}/azul"),
            assets: format!("{base}/assets"),
            objects: format!("{base}/objects"),
            libraries: format!("{base}/libraries"),
            maven_central: format!("{base}/central"),
            fabric: format!("{base}/fabric"),
            quilt: format!("{base}/quilt"),
            legacy_fabric: format!("{base}/legacy-fabric"),
            ornithe: format!("{base}/ornithe"),
            babric: format!("{base}/babric"),
            forge: format!("{base}/forge"),
            forge_marks: format!("{base}/forge-marks.json"),
            neoforge: format!("{base}/neoforge"),
            mesa: format!("{base}/mesa"),
        }
    }
}

/// The hosts files and lists may come from, with the start of the path where
/// the host also has files of anybody else.
const HOSTS: &[(&str, &str)] = &[
    ("piston-meta.mojang.com", "/"),
    ("piston-data.mojang.com", "/"),
    ("launchermeta.mojang.com", "/"),
    ("launcher.mojang.com", "/"),
    ("libraries.minecraft.net", "/"),
    ("resources.download.minecraft.net", "/"),
    ("repo1.maven.org", "/maven2/"),
    ("api.adoptium.net", "/"),
    ("github.com", "/adoptium/"),
    ("api.adoptopenjdk.net", "/"),
    // Semeru, by its major version: `semeru21-binaries`.
    ("github.com", "/AdoptOpenJDK/semeru"),
    ("github.com", "/ibmruntimes/semeru"),
    ("api.azul.com", "/metadata/"),
    ("cdn.azul.com", "/zulu/"),
    ("github.com", "/pal1000/mesa-dist-win/"),
    ("meta.fabricmc.net", "/"),
    ("maven.fabricmc.net", "/"),
    ("meta.quiltmc.org", "/"),
    ("maven.quiltmc.org", "/"),
    ("meta.legacyfabric.net", "/"),
    ("maven.legacyfabric.net", "/"),
    ("repo.legacyfabric.net", "/"),
    ("meta.ornithemc.net", "/"),
    ("maven.ornithemc.net", "/"),
    ("meta.babric.glass-launcher.net", "/"),
    ("maven.glass-launcher.net", "/"),
    ("maven.minecraftforge.net", "/"),
    ("files.minecraftforge.net", "/"),
    ("maven.neoforged.net", "/"),
    // Where GitHub sends whoever asks for a release's file.
    (
        "objects.githubusercontent.com",
        "/github-production-release-asset",
    ),
    (
        "release-assets.githubusercontent.com",
        "/github-production-release-asset",
    ),
];

fn is_trusted(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    if cfg!(any(test, feature = "test-support")) && host == "127.0.0.1" {
        return true;
    }
    url.scheme() == "https"
        && url.port().is_none()
        && HOSTS
            .iter()
            .any(|(known, path)| host == *known && url.path().starts_with(path))
}

/// `address`, if files may come from there. Old version files still say
/// `http`, which every known host also answers over HTTPS.
pub(super) fn trusted(address: &str) -> Result<Url> {
    let mut url = Url::parse(address)
        .map_err(|error| untrusted(format!("the address {address:?} can't be read: {error}")))?;
    if !is_trusted(&url) && url.scheme() == "http" {
        // Fails only for schemes that aren't alike.
        let _ = url.set_scheme("https");
    }
    if !is_trusted(&url) {
        return Err(
            anyhow::anyhow!("{address:?} is not a known source").context(ErrorCode::UnsafeDownload)
        );
    }
    Ok(url)
}

static CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    shared_client_builder()
        .user_agent(get_user_agent())
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() > 5 || !is_trusted(attempt.url()) {
                attempt.error("a redirect to an unknown source")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .expect("failed to build the launcher's HTTP client")
});

/// The client for every request of the launcher. It follows no redirect to a
/// host that isn't known.
pub(super) fn client() -> &'static reqwest::Client {
    &CLIENT
}

/// The longest list there is has 2 MB.
const MAX_ANSWER: usize = 64 * 1024 * 1024;

/// Reads the answer of `address` into memory.
pub(super) async fn get(address: &str) -> Result<Vec<u8>> {
    let request = client()
        .get(trusted(address)?)
        .timeout(Duration::from_secs(60));
    let mut response = check_status(request.send().await?, ErrorCode::DownloadRefused)?;
    let mut answer = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if answer.len() + chunk.len() > MAX_ANSWER {
            return Err(untrusted(format!("the answer of {address:?} is too long")));
        }
        answer.extend_from_slice(&chunk);
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_come_only_from_known_hosts() {
        for address in [
            "https://piston-data.mojang.com/v1/objects/x/client.jar",
            "https://github.com/adoptium/temurin21-binaries/releases/download/x/y.tar.gz",
        ] {
            assert_eq!(trusted(address).unwrap().as_str(), address);
        }
        assert_eq!(
            trusted("http://libraries.minecraft.net/a.jar")
                .unwrap()
                .as_str(),
            "https://libraries.minecraft.net/a.jar"
        );
        for address in [
            "https://example.com/client.jar",
            "https://github.com/someone/temurin/x.tar.gz",
            "https://github.com/adoptium/../someone/x.tar.gz",
            "https://piston-data.mojang.com.example.com/x",
            "https://piston-data.mojang.com@example.com/x",
            "https://piston-data.mojang.com:8443/x",
            "http://127.0.0.2/x",
            "file:///etc/passwd",
            "x.jar",
        ] {
            assert!(trusted(address).is_err(), "{address}");
        }
    }

    #[test]
    fn every_source_is_a_known_host() {
        let sources = Sources::default();
        for address in [
            &sources.version_list,
            &sources.java,
            &sources.adoptium,
            &sources.semeru,
            &format!("{}/metadata/v1/x", sources.azul),
            &sources.assets,
            &format!("{}/x/log.xml", sources.objects),
            &sources.libraries,
            &format!("{}/x.jar", sources.maven_central),
            &sources.fabric,
            &sources.quilt,
            &sources.legacy_fabric,
            &sources.ornithe,
            &sources.babric,
            &sources.forge,
            &sources.forge_marks,
            &sources.neoforge,
            &format!("{}/x.7z", sources.mesa),
        ] {
            assert!(trusted(address).is_ok(), "{address}");
        }
    }
}
