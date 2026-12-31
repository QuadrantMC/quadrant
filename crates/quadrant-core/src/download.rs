//! What may be downloaded, under which name, and getting it onto the disk with
//! the hashes of the bytes written.

use crate::{
    Result, cache,
    error::{ErrorCode, is_temporary},
    events::Progress,
    fs::{Digests, Hasher, Hashes, hash_file, is_portable_file_name},
    http::{check_status, provider_http_client},
    models::{ModSource, UniversalModFile},
};
use futures::StreamExt;
use std::{
    path::{Component, Path, PathBuf},
    time::Duration,
};
use tokio::io::AsyncWriteExt;

/// Whether a manifest entry from `source` may download from `url`. Provider
/// entries come only from that provider's CDN over HTTPS, and uploaded files
/// only from the files route of the Quadrant API this build talks to, so a
/// shared or synced pack can not dress up another server as one of them.
fn is_trusted_download_url(source: &ModSource, url: &reqwest::Url) -> bool {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let test_server = cfg!(any(test, feature = "test-support")) && host == "127.0.0.1";
    let host_trusted = match source {
        ModSource::Modrinth => host == "cdn.modrinth.com",
        ModSource::CurseForge => {
            matches!(
                host.as_str(),
                "edge.forgecdn.net" | "mediafilez.forgecdn.net"
            )
        }
        // Online mods are links the user added, so any HTTPS host is theirs to
        // pick. Frontends name the host before such a pack is installed.
        ModSource::Online => true,
        ModSource::Quadrant => return is_upload_file_url(url),
    };
    (url.scheme() == "https" || test_server && url.scheme() == "http")
        && (host_trusted || test_server)
}

/// Whether `url` is under the configured API's `/quadrant/uploads/files/`,
/// on its scheme, host and port. The API base already only allows plain HTTP
/// to this machine, so a development API works here exactly when the app
/// talks to one.
fn is_upload_file_url(url: &reqwest::Url) -> bool {
    let Ok(base) = reqwest::Url::parse(&crate::http::backend_base_url()) else {
        return false;
    };
    let files = format!(
        "{}/quadrant/uploads/files/",
        base.path().trim_end_matches('/')
    );
    url.scheme() == base.scheme()
        && url.host() == base.host()
        && url.port_or_known_default() == base.port_or_known_default()
        && url.path().starts_with(&files)
}

pub(crate) fn safe_download_file_name(download_url: &str, source: &ModSource) -> Result<String> {
    let url = reqwest::Url::parse(download_url)?;
    if !is_trusted_download_url(source, &url) {
        return Err(anyhow::Error::from(ErrorCode::UnsafeDownload));
    }

    let encoded = url
        .path_segments()
        .and_then(|mut segments| segments.rfind(|part| !part.is_empty()))
        .ok_or_else(|| anyhow::Error::from(ErrorCode::UnsafeDownload))?;
    let decoded = urlencoding::decode(encoded)?.into_owned();
    if !is_portable_file_name(&decoded) {
        return Err(anyhow::Error::from(ErrorCode::UnsafeDownload));
    }
    Ok(decoded)
}

/// Resolves the file name a download URL installs as.
///
/// Lenient on purpose, unlike [`safe_download_file_name`]: an entry written
/// under an older URL policy must still resolve to the jar it created, so it
/// can be removed.
pub fn download_file_name(download_url: &str) -> Option<String> {
    reqwest::Url::parse(download_url)
        .ok()
        .and_then(|url| url.path_segments()?.next_back().map(ToOwned::to_owned))
        .and_then(|name| {
            urlencoding::decode(&name)
                .ok()
                .map(|name| name.into_owned())
        })
        .filter(|name| {
            let mut components = Path::new(name).components();
            matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
        })
}

/// Downloads a file, or finds it in the shared cache, and returns where it is.
pub(crate) async fn get_file(
    file: UniversalModFile,
    downloading: impl Fn(Progress),
) -> Result<PathBuf> {
    if file.sha1.is_empty() && file.sha512.is_none() {
        return Err(anyhow::Error::from(ErrorCode::Checksum));
    }

    if let Some(cached_file) = cache::get_cache_index(file.sha1.clone()).await? {
        log::info!("Cache hit for {} (sha1={})", file.file_name, file.sha1);
        let cached_path = PathBuf::from(&cached_file.file_name);
        let hashed = {
            let cached_path = cached_path.clone();
            tokio::task::spawn_blocking(move || hash_file(&cached_path)).await?
        };
        match hashed {
            Ok(hashes) if file.matches_hashes(&hashes) => {
                // The entry can lose its file, or point at another one, between
                // the hash and the refresh. Only the file just hashed is used.
                match cache::refresh_cache_entry(file.file_name.clone(), hashes.sha1).await {
                    Ok(file_path) if file_path == cached_path => {
                        downloading(Progress::DONE);
                        return Ok(file_path);
                    }
                    Ok(_) => log::warn!(
                        "Cache entry for sha1={} moved while it was read; re-downloading",
                        file.sha1
                    ),
                    Err(error) => log::warn!(
                        "Cache entry for sha1={} went away ({error}); re-downloading",
                        file.sha1
                    ),
                }
            }
            Ok(_) => {
                log::warn!("Discarding corrupt cache entry for sha1={}", file.sha1);
                let _ = std::fs::remove_file(&cached_path);
            }
            Err(error) => {
                // Not fatal: the download below writes the file again under
                // the same entry.
                log::warn!(
                    "Cached file for sha1={} is unreadable ({error}); re-downloading",
                    file.sha1
                );
                let _ = std::fs::remove_file(&cached_path);
            }
        }
    }

    log::info!("Cache miss, downloading from {}", file.download_url);
    let download = PartialDownload(cache::download_path()?);
    let hashes = fetch(&file.download_url, &download.0, |received| {
        downloading(Progress::of(received, file.size).unfinished());
    })
    .await?;
    if !file.matches_hashes(&hashes) {
        return Err(anyhow::Error::from(ErrorCode::Checksum));
    }
    let file_path = cache::add_cache_file(file.file_name, &download.0, hashes.sha1).await?;
    downloading(Progress::DONE);
    Ok(file_path)
}

/// A download that is not in its place yet, removed if the download fails or
/// its future is dropped.
pub(crate) struct PartialDownload(pub PathBuf);

impl Drop for PartialDownload {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The waits before the further attempts at a download.
const RETRY_DELAYS: [Duration; 2] = if cfg!(any(test, feature = "test-support")) {
    [Duration::from_millis(1); 2]
} else {
    [Duration::from_secs(1), Duration::from_secs(4)]
};

/// Streams `url` into the file `to` and calls `on_bytes` with how much has
/// arrived. What may go away by itself is tried again from the start, so
/// `on_bytes` can go back to a smaller number. A server that refuses the file
/// is [`ErrorCode::DownloadRefused`].
pub(crate) async fn fetch(url: &str, to: &Path, on_bytes: impl FnMut(u64)) -> Result<Hashes> {
    fetch_with::<Hasher>(provider_http_client(), url, to, on_bytes).await
}

/// [`fetch`] through a client of the caller's, with the hashes it wants.
pub(crate) async fn fetch_with<D: Digests>(
    client: &reqwest::Client,
    url: &str,
    to: &Path,
    mut on_bytes: impl FnMut(u64),
) -> Result<D::Hashes> {
    for delay in RETRY_DELAYS {
        match fetch_once::<D>(client, url, to, &mut on_bytes).await {
            Err(error) if is_temporary(&error) => {
                log::warn!("A download failed and is tried again: {error:#}");
                tokio::time::sleep(delay).await;
            }
            result => return result,
        }
    }
    fetch_once::<D>(client, url, to, &mut on_bytes).await
}

async fn fetch_once<D: Digests>(
    client: &reqwest::Client,
    url: &str,
    to: &Path,
    on_bytes: &mut impl FnMut(u64),
) -> Result<D::Hashes> {
    let response = client.get(url).send().await?;
    let mut body = check_status(response, ErrorCode::DownloadRefused)?.bytes_stream();
    let mut file = tokio::fs::File::create(to).await?;
    let mut hasher = D::default();
    let mut received = 0;
    while let Some(chunk) = body.next().await {
        // reqwest calls a body that stops halfway one it can't decode.
        let chunk = chunk.map_err(|error| {
            let code = if error.is_timeout() {
                ErrorCode::Timeout
            } else {
                ErrorCode::Network
            };
            anyhow::Error::from(error).context(code)
        })?;
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        received += chunk.len() as u64;
        on_bytes(received);
    }
    // `sync_all` alone doesn't report a last write that failed.
    file.flush().await?;
    file.sync_all().await?;
    Ok(hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cache::{add_cache_index, file_hash},
        error::user_facing,
        fs::sha512_hex,
        models::{ModSource, UniversalModFile},
        test_support::{ApiBase, set_cache_dir},
    };
    use httpmock::prelude::*;
    use std::io::{Read as _, Write as _};
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn fetch_into(dir: &tempfile::TempDir, url: String) -> (Result<Hashes>, Vec<u64>) {
        let mut received = Vec::new();
        let result = fetch(&url, &dir.path().join("mod.jar"), |bytes| {
            received.push(bytes)
        })
        .await;
        (result, received)
    }

    #[tokio::test]
    async fn a_failure_that_may_pass_is_tried_again() {
        let server = MockServer::start();
        let asked = AtomicUsize::new(0);
        server.mock(|when, then| {
            when.method(GET).path("/mod.jar");
            then.respond_with(move |_| {
                let response = HttpMockResponse::builder();
                match asked.fetch_add(1, Ordering::Relaxed) {
                    0 => response.status(503).build(),
                    1 => response.status(429).build(),
                    _ => response.status(200).body("jar").build(),
                }
            });
        });
        let dir = tempfile::tempdir().unwrap();

        let (result, received) = fetch_into(&dir, server.url("/mod.jar")).await;

        let (hashes, expected) = (result.unwrap(), Hashes::of(b"jar"));
        assert_eq!(hashes.sha1, expected.sha1);
        assert_eq!(hashes.sha512, expected.sha512);
        assert_eq!(received, [3]);
        assert_eq!(std::fs::read(dir.path().join("mod.jar")).unwrap(), b"jar");
    }

    #[tokio::test]
    async fn a_download_that_stops_halfway_starts_over() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mod.jar", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for body in ["first", "the whole jar"] {
                let (mut connection, _) = listener.accept().unwrap();
                let mut request = [0; 1024];
                let _ = connection.read(&mut request).unwrap();
                write!(
                    connection,
                    "HTTP/1.1 200 OK\r\ncontent-length: 13\r\nconnection: close\r\n\r\n{body}"
                )
                .unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();

        let (result, _) = fetch_into(&dir, url).await;

        assert_eq!(result.unwrap().sha1, Hashes::of(b"the whole jar").sha1);
        assert_eq!(
            std::fs::read(dir.path().join("mod.jar")).unwrap(),
            b"the whole jar"
        );
        server.join().unwrap();
    }

    #[tokio::test]
    async fn a_download_that_keeps_failing_says_why() {
        for (status, attempts, shown) in [
            (401, 1, "errorDownloadRefused"),
            (403, 1, "errorDownloadRefused"),
            (404, 1, "errorNotFound"),
            (500, 3, "errorServer"),
        ] {
            let server = MockServer::start();
            let download = server.mock(|when, then| {
                when.method(GET).path("/mod.jar");
                then.status(status);
            });
            let dir = tempfile::tempdir().unwrap();

            let (result, _) = fetch_into(&dir, server.url("/mod.jar")).await;

            let error = user_facing(result.err().unwrap());
            assert_eq!(error.to_string(), shown, "{status}");
            download.assert_calls(attempts);
        }
    }

    fn upload_file_name(base: &str, url: &str) -> Option<String> {
        let _base = ApiBase::set(base);
        safe_download_file_name(url, &ModSource::Quadrant).ok()
    }

    #[test]
    fn uploaded_entries_download_only_from_the_api_files_route() {
        let https = "https://api.example.test/api/v3";
        assert_eq!(
            upload_file_name(
                https,
                "https://api.example.test/api/v3/quadrant/uploads/files/abc/My%20Mod%20%C3%A7.jar"
            )
            .as_deref(),
            Some("My Mod ç.jar")
        );
        for refused in [
            "https://files.evil.example/api/v3/quadrant/uploads/files/abc/mod.jar",
            "https://cdn.modrinth.com/api/v3/quadrant/uploads/files/abc/mod.jar",
            "https://api.example.test:8443/api/v3/quadrant/uploads/files/abc/mod.jar",
            "http://api.example.test/api/v3/quadrant/uploads/files/abc/mod.jar",
            "https://api.example.test/quadrant/uploads/files/abc/mod.jar",
            "https://api.example.test/api/v3/quadrant/uploads/files-evil/abc/mod.jar",
            "https://api.example.test/api/v3/quadrant/uploads/files/../../../other/mod.jar",
            "https://api.example.test/api/v3/sync/abc/mod.jar",
        ] {
            assert_eq!(upload_file_name(https, refused), None, "{refused}");
        }

        for (base, other_host) in [
            ("http://localhost:4100", "127.0.0.1"),
            ("http://127.0.0.1:4100/api/v3/", "localhost"),
        ] {
            let host = reqwest::Url::parse(base)
                .unwrap()
                .host_str()
                .unwrap()
                .to_string();
            let files = format!("{}/quadrant/uploads/files", base.trim_end_matches('/'));
            assert_eq!(
                upload_file_name(base, &format!("{files}/abc/mod.jar")).as_deref(),
                Some("mod.jar"),
                "{base}"
            );
            for refused in [
                files.replace(":4100", ":4101"),
                files.replace("http:", "https:"),
                files.replace("/quadrant/uploads/files", "/elsewhere"),
                files.replace(&host, other_host),
            ] {
                assert_eq!(
                    upload_file_name(base, &format!("{refused}/abc/mod.jar")),
                    None,
                    "{refused}"
                );
            }
        }
    }

    #[test]
    fn provider_entries_download_only_from_their_cdn() {
        let trusted = [
            (ModSource::Modrinth, "cdn.modrinth.com"),
            (ModSource::CurseForge, "edge.forgecdn.net"),
            (ModSource::CurseForge, "mediafilez.forgecdn.net"),
            (ModSource::Online, "example.com"),
        ];
        let url = |host: &str| reqwest::Url::parse(&format!("https://{host}/mod.jar")).unwrap();
        for (source, host) in trusted {
            assert!(
                is_trusted_download_url(&source, &url(host)),
                "{source:?} {host}"
            );
        }
        let untrusted = [
            (ModSource::Modrinth, "evil.example"),
            (ModSource::Modrinth, "cdn.modrinth.com.evil.example"),
            (ModSource::Modrinth, "edge.forgecdn.net"),
            (ModSource::CurseForge, "evil.forgecdn.net"),
            (ModSource::CurseForge, "cdn.modrinth.com"),
        ];
        for (source, host) in untrusted {
            assert!(
                !is_trusted_download_url(&source, &url(host)),
                "{source:?} {host}"
            );
        }
        assert!(
            safe_download_file_name("https://evil.example/sodium.jar", &ModSource::Modrinth)
                .is_err()
        );
        assert!(
            safe_download_file_name("https://evil.example/sodium.jar", &ModSource::Online).is_ok()
        );
    }

    #[test]
    fn safe_download_file_name_extracts_and_decodes_names() {
        assert_eq!(
            safe_download_file_name(
                "https://cdn.modrinth.com/data/AANobbMI/versions/mod.jar",
                &ModSource::Modrinth,
            )
            .unwrap(),
            "mod.jar"
        );
        assert_eq!(
            safe_download_file_name(
                "https://cdn.modrinth.com/data/my%20mod%20v1.2.jar",
                &ModSource::Modrinth,
            )
            .unwrap(),
            "my mod v1.2.jar"
        );
        assert_eq!(
            safe_download_file_name(
                "https://mediafilez.forgecdn.net/files/1/2/jei.jar",
                &ModSource::CurseForge,
            )
            .unwrap(),
            "jei.jar"
        );
        assert_eq!(
            safe_download_file_name("https://example.com/files/пак.jar", &ModSource::Online)
                .unwrap(),
            "пак.jar"
        );
        assert_eq!(
            safe_download_file_name("https://cdn.modrinth.com/mod.jar/", &ModSource::Modrinth)
                .unwrap(),
            "mod.jar"
        );
    }

    #[test]
    fn safe_download_file_name_restricts_schemes() {
        assert!(
            safe_download_file_name("http://127.0.0.1:8080/mod.jar", &ModSource::Modrinth).is_ok()
        );
        assert!(
            safe_download_file_name("http://localhost:8080/mod.jar", &ModSource::Modrinth).is_err()
        );
        assert!(safe_download_file_name("http://example.com/mod.jar", &ModSource::Online).is_err());
        assert!(
            safe_download_file_name("ftp://cdn.modrinth.com/mod.jar", &ModSource::Modrinth)
                .is_err()
        );
        assert!(safe_download_file_name("file:///etc/passwd", &ModSource::Online).is_err());
    }

    #[test]
    fn safe_download_file_name_rejects_traversal_and_empty_names() {
        for url in [
            "https://cdn.modrinth.com/..%2Fescape.jar",
            "https://cdn.modrinth.com/%2E%2E",
            "https://cdn.modrinth.com/a%2Fb.jar",
            "https://cdn.modrinth.com/%2Fetc%2Fpasswd",
            "https://cdn.modrinth.com",
            "https://cdn.modrinth.com/",
            "not a url",
        ] {
            assert!(
                safe_download_file_name(url, &ModSource::Modrinth).is_err(),
                "{url}"
            );
        }
    }

    #[tokio::test]
    async fn get_file_redownloads_when_cached_file_is_missing() {
        let _guard = set_cache_dir();
        let server = httpmock::MockServer::start();
        let download = server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/mod.jar");
            then.status(200).body("fresh bytes");
        });
        let bytes = b"fresh bytes";
        let sha1 = file_hash(bytes);
        let cached = add_cache_index("mod.jar".to_string(), bytes, sha1.clone())
            .await
            .unwrap();
        std::fs::remove_file(&cached).unwrap();

        let path = get_file(
            UniversalModFile {
                id: None,
                file_name: "mod.jar".to_string(),
                download_url: format!("{}/mod.jar", server.base_url()),
                sha1,
                sha512: None,
                size: bytes.len() as u64,
            },
            |_| {},
        )
        .await
        .unwrap();

        download.assert();
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        assert!(partial_downloads().is_empty());
    }

    #[tokio::test]
    async fn get_file_reports_a_refused_download_without_blaming_sign_in() {
        let _guard = set_cache_dir();
        let server = httpmock::MockServer::start();
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/refused.jar");
            then.status(403);
        });

        let error = get_file(
            UniversalModFile {
                id: None,
                file_name: "refused.jar".to_string(),
                download_url: format!("{}/refused.jar", server.base_url()),
                sha1: "0000000000000000000000000000000000000000".to_string(),
                sha512: None,
                size: 1,
            },
            |_| {},
        )
        .await
        .unwrap_err();

        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorDownloadRefused"
        );
    }

    #[tokio::test]
    async fn get_file_refuses_a_file_with_no_hash_and_a_wrong_sha512() {
        let _guard = set_cache_dir();
        let server = httpmock::MockServer::start();
        let download = server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/mod.jar");
            then.status(200).body("tampered");
        });
        let file = |sha1: &str, sha512: Option<String>| UniversalModFile {
            id: None,
            file_name: "mod.jar".to_string(),
            download_url: format!("{}/mod.jar", server.base_url()),
            sha1: sha1.to_string(),
            sha512,
            size: 8,
        };

        let error = get_file(file("", None), |_| {}).await.unwrap_err();
        assert_eq!(error.to_string(), "errorChecksum");
        download.assert_calls(0);

        let error = get_file(
            file(&file_hash(b"tampered"), Some(sha512_hex(b"original"))),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "errorChecksum");
        download.assert_calls(1);
        assert!(partial_downloads().is_empty());
    }

    fn partial_downloads() -> Vec<String> {
        let cache_dir = std::env::var("QUADRANT_TEST_CACHE_DIR").unwrap();
        std::fs::read_dir(cache_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .filter(|name| name.ends_with(".part"))
            .collect()
    }
}
