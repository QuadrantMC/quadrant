//! Asking the update server for a release, downloading it and checking its
//! minisign signature, as Tauri's updater does.

use std::{ffi::OsString, time::Duration};

use anyhow::{Context as _, Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use quadrant_core::settings::Channel;
use reqwest::StatusCode;
use serde::Deserialize;

use super::{Bundle, Platform, arch, install, target};
use crate::app_paths::Launch;

/// The minisign public key releases are signed with, base64 of the
/// public key file as Tauri's signer writes it. A build can swap it
/// (`QUADRANT_UPDATER_PUBKEY`) to test against a throwaway key.
pub const PUBKEY: &str = match option_env!("QUADRANT_UPDATER_PUBKEY") {
    Some(key) => key,
    None => QUADRANT_PUBKEY,
};
const QUADRANT_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEE3MEJDMDAxMjA4NjlBQ0MKUldUTW1vWWdBY0FMcCtkS3FwaTlKSzBaMHpXaW4ramRLS1ludmVyUEZpSUY3Mmc0cm1zeGUvRGIK";

/// The server's answer: the newest release for a platform and variant.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Release {
    pub version: String,
    pub url: String,
    /// Base64 of the artifact's minisign `.sig` file.
    pub signature: String,
}

impl Release {
    pub fn parse(body: &[u8]) -> Result<Self> {
        let mut release: Release =
            serde_json::from_slice(body).context("the update server's answer isn't a release")?;
        if let Some(version) = release.version.strip_prefix('v') {
            release.version = version.to_string();
        }
        Ok(release)
    }

    /// Whether to install it: newer in its release line, or from another
    /// line, so moving from preview back to stable moves to stable's
    /// release. See [`super::is_update`].
    pub fn is_update_for(&self, current_version: &str) -> bool {
        super::is_update(current_version, &self.version)
    }

    /// The download must use TLS unless a test server serves it.
    pub fn check_url(&self, allow_http: bool) -> Result<()> {
        let url = url::Url::parse(&self.url).context("the update's download URL is invalid")?;
        match url.scheme() {
            "https" => Ok(()),
            "http" if allow_http => Ok(()),
            scheme => bail!("refusing to download an update over {scheme}"),
        }
    }
}

/// Checks `bytes` against a minisign signature, both as Tauri writes them:
/// base64 of the `.sig` file and base64 of the public key file.
pub fn verify(bytes: &[u8], signature: &str, pubkey: &str) -> Result<()> {
    let pubkey = PublicKey::decode(&decode_base64(pubkey)?).context("bad updater public key")?;
    let signature =
        Signature::decode(&decode_base64(signature)?).context("bad update signature")?;
    pubkey
        .verify(bytes, &signature, true)
        .context("the update's signature doesn't match")
}

fn decode_base64(text: &str) -> Result<String> {
    Ok(String::from_utf8(STANDARD.decode(text.trim())?)?)
}

/// What a check needs to know about the running app.
pub struct Updater {
    pub current_version: String,
    pub bundle: Bundle,
    /// The update server, without the `/api/...` path.
    pub server: String,
    /// Plain-http downloads, for a test server only.
    pub allow_http: bool,
    pub user_agent: String,
    /// The key releases must be signed with: [`PUBKEY`] outside tests.
    pub pubkey: String,
}

/// A downloaded release whose signature checked out, ready to install.
pub struct Update {
    pub version: String,
    bundle: Bundle,
    bytes: Vec<u8>,
}

impl Updater {
    /// The URLs to ask for `channel`'s release.
    pub fn urls(&self, channel: Channel) -> Vec<String> {
        super::urls(
            channel,
            &self.server,
            &Platform {
                target: target(),
                arch: arch(),
                version: &self.current_version,
                variant: self.bundle.variant(),
            },
        )
    }

    /// Finds `channel`'s release and downloads and verifies it, reporting
    /// the download's progress from 0 to 1. `None` when there is nothing to
    /// install: no release, or the running version is the channel's.
    pub async fn check(
        &self,
        channel: Channel,
        mut progress: impl FnMut(f32),
    ) -> Result<Option<Update>> {
        let client = quadrant_core::http::client_builder()
            .user_agent(&self.user_agent)
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(60))
            .build()?;
        let Some(release) = fetch(&client, &self.urls(channel)).await? else {
            log::info!("No release on {channel}");
            return Ok(None);
        };
        if !release.is_update_for(&self.current_version) {
            log::info!("Quadrant {} is up to date", self.current_version);
            return Ok(None);
        }
        release.check_url(self.allow_http)?;
        log::info!(
            "Downloading Quadrant {} from {}",
            release.version,
            release.url
        );
        let bytes = download(&client, &release.url, &mut progress).await?;
        verify(&bytes, &release.signature, &self.pubkey)?;
        log::info!(
            "Quadrant {} is downloaded and its signature checks out",
            release.version
        );
        Ok(Some(Update {
            version: release.version,
            bundle: self.bundle,
            bytes,
        }))
    }
}

impl Update {
    /// Whether installing it asks for an administrator's password.
    pub fn asks_for_password(&self) -> bool {
        self.bundle.asks_for_password()
    }

    /// Puts the release in place and starts it in the running app's as
    /// `launch`, with `args` except on Windows, whose setup starts it without
    /// arguments. `release` lets go of the single instance socket
    /// (`Serving::release`) just before the installed app can start and claim
    /// it, which it doesn't when that fails. Blocks; the caller quits once it returns.
    pub fn install(
        &self,
        launch: Launch,
        args: &[OsString],
        release: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        install::install(self.bundle, &self.bytes, launch, args, release)
    }

    /// A ready update without a download, for screenshots and tests. Its
    /// install fails before it touches anything.
    pub fn preview(version: &str) -> Update {
        Update {
            version: version.to_string(),
            bundle: Bundle::AppImage,
            bytes: Vec::new(),
        }
    }
}

/// The first endpoint's answer, falling back to the next on failure, as
/// Tauri's updater does. 204 and 404 mean there is nothing to install.
async fn fetch(client: &reqwest::Client, urls: &[String]) -> Result<Option<Release>> {
    let mut failure = anyhow!("no update endpoints");
    for url in urls {
        log::info!("Checking for updates at {url}");
        match client
            .get(url)
            .timeout(Duration::from_secs(30))
            .send()
            .await
        {
            Ok(response)
                if matches!(
                    response.status(),
                    StatusCode::NO_CONTENT | StatusCode::NOT_FOUND
                ) =>
            {
                return Ok(None);
            }
            Ok(response) if response.status().is_success() => {
                return Release::parse(&response.bytes().await?).map(Some);
            }
            Ok(response) => failure = anyhow!("{url} answered {}", response.status()),
            Err(error) => failure = error.into(),
        }
    }
    Err(failure)
}

async fn download(
    client: &reqwest::Client,
    url: &str,
    progress: &mut impl FnMut(f32),
) -> Result<Vec<u8>> {
    let mut response = client.get(url).send().await?.error_for_status()?;
    let total = response.content_length().filter(|total| *total > 0);
    let mut bytes = Vec::with_capacity(total.unwrap_or_default() as usize);
    progress(0.);
    while let Some(chunk) = response.chunk().await? {
        bytes.extend_from_slice(&chunk);
        if let Some(total) = total {
            progress(bytes.len() as f32 / total as f32);
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    // A throwaway key pair made with `tauri signer generate` for these tests.
    const TEST_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEUxRjhGMjBFMDQzNUJDNDEKUldSQnZEVUVEdkw0NFg3Y3dOaThZK0FzNzg3L05VcFZETERJcVZwcEs5UTVmck5WM1NBdm0rSGcK";
    const FIXTURE: &[u8] = b"quadrant-native update fixture\n";
    // `tauri signer sign` of FIXTURE with that key, and with a different key.
    const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSQnZEVUVEdkw0NFVUTzJxU1orMnErZ1ZXUmYvL1FiMTlXNnlGR3VYMUhXcE11U2oxUk9wM1M3K09WM0hXUnVUWGpHcnpJWG9uYXlCTkV3RWV5bGVHbDBYSHN3bG1tU3djPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzkyMzIxOTMxCWZpbGU6Zml4dHVyZS5iaW4KMkkyR2VHVmJDKzhZMkk2dlJ2VmNNenUwK3Z3Q3AyWVNkN2N3dDJnY2FhZ1pzL1FaRFY5T1ZjZC9Vdk5kTDVoMWtta0tpRExxdzFkTHlYRk9WT3VOQVE9PQo=";
    const OTHER_KEY_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSdW9QQzNTdzlDb1N5MkpkRU5zK0dIUDF4VnZzcnJVUENwS281SzlFVk1VYWh0cUdPK0EzMDRKU09lZnJkTWtlblc2NjJ3UDMzeUV0MVRmL0lrczZZRFhDaWVhdGNTY0FFPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzkyMzIxOTMyCWZpbGU6Zml4dHVyZS5iaW4KSkZlNmFuaTBsOFBYQldHcU51RXdONzg1Z3BvTnhybmpGRXJCUjgxUUVJNmIwOGNDZFE5WDRrVzlOVTdDWEk4c21KakRKVHpLOHU3VXZPNlhsOEwzQnc9PQo=";

    #[test]
    fn accepts_the_signed_bytes_only() {
        verify(FIXTURE, SIGNATURE, TEST_PUBKEY).unwrap();
        let mut tampered = FIXTURE.to_vec();
        tampered[0] ^= 1;
        assert!(verify(&tampered, SIGNATURE, TEST_PUBKEY).is_err());
        assert!(verify(FIXTURE, OTHER_KEY_SIGNATURE, TEST_PUBKEY).is_err());
        assert!(verify(FIXTURE, "not base64", TEST_PUBKEY).is_err());
    }

    #[test]
    fn quadrants_key_is_the_default_and_decodes() {
        if option_env!("QUADRANT_UPDATER_PUBKEY").is_none() {
            assert_eq!(PUBKEY, QUADRANT_PUBKEY);
        }
        PublicKey::decode(&decode_base64(QUADRANT_PUBKEY).unwrap()).unwrap();
        assert!(verify(FIXTURE, SIGNATURE, QUADRANT_PUBKEY).is_err());
    }

    #[test]
    fn reads_the_servers_row() {
        let body = br#"{
            "product": "quadrant", "version": "v26.10.1-preview.1",
            "pub_date": "2026-10-20T10:00:00+00:00", "arch": "x86_64",
            "signature": "c2ln", "platform": "windows",
            "url": "https://github.com/a/b/releases/download/v26.10.1-preview.1/setup.exe",
            "branch": "preview", "public": true, "version_id": "x",
            "platform_variation": "nsis"
        }"#;
        let release = Release::parse(body).unwrap();
        assert_eq!(release.version, "26.10.1-preview.1");
        assert_eq!(release.signature, "c2ln");
        assert!(release.is_update_for("26.10.0-preview.1"));
        assert!(!release.is_update_for("26.10.1-preview.1"));
        assert!(release.check_url(false).is_ok());
        assert!(Release::parse(b"No supported versions").is_err());
    }

    #[test]
    fn plain_http_downloads_need_the_test_server() {
        let release = Release {
            version: "1.0.0".into(),
            url: "http://127.0.0.1:8000/setup.exe".into(),
            signature: String::new(),
        };
        assert!(release.check_url(false).is_err());
        assert!(release.check_url(true).is_ok());
    }

    fn updater() -> Updater {
        Updater {
            current_version: "26.11.0-stable".into(),
            bundle: Bundle::AppImage,
            server: "https://api.test".into(),
            allow_http: false,
            user_agent: "test".into(),
            pubkey: TEST_PUBKEY.into(),
        }
    }

    /// A server with `channel`'s release: FIXTURE, signed as given.
    fn serve(channel: &str, version: &str, signature: &str) -> httpmock::MockServer {
        let server = httpmock::MockServer::start();
        let url = server.url("/files/setup.exe");
        server.mock(|when, then| {
            when.path_includes(format!("/api/any/quadrant/updates/{channel}/"));
            then.status(200).json_body(serde_json::json!({
                "version": format!("v{version}"),
                "url": url,
                "signature": signature,
            }));
        });
        server.mock(|when, then| {
            when.path("/files/setup.exe");
            then.status(200).body(FIXTURE);
        });
        server
    }

    fn against(server: &httpmock::MockServer) -> Updater {
        Updater {
            server: server.base_url(),
            allow_http: true,
            ..updater()
        }
    }

    #[tokio::test]
    async fn an_update_is_downloaded_and_verified() {
        let server = serve("preview", "27.1.0-preview.8", SIGNATURE);
        let mut progress = Vec::new();
        let update = against(&server)
            .check(Channel::Preview, |done| progress.push(done))
            .await
            .unwrap()
            .expect("a release to install");
        assert_eq!(update.version, "27.1.0-preview.8");
        assert_eq!(update.bytes, FIXTURE);
        assert_eq!(progress.first(), Some(&0.));
        assert_eq!(progress.last(), Some(&1.));
    }

    #[tokio::test]
    async fn the_running_version_is_no_update() {
        let server = serve("stable", "26.11.0-stable", SIGNATURE);
        let update = against(&server).check(Channel::Stable, |_| {}).await;
        assert!(update.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_release_signed_with_another_key_is_refused() {
        let server = serve("stable", "27.1.0-stable", OTHER_KEY_SIGNATURE);
        let error = against(&server)
            .check(Channel::Stable, |_| {})
            .await
            .err()
            .expect("a refusal");
        assert!(
            format!("{error:#}").contains("signature doesn't match"),
            "{error:#}"
        );
    }

    #[tokio::test]
    async fn no_release_on_the_channel_is_nothing_to_install() {
        let server = httpmock::MockServer::start();
        server.mock(|_, then| {
            then.status(404);
        });
        let update = against(&server).check(Channel::Preview, |_| {}).await;
        assert!(update.unwrap().is_none());
    }
}
