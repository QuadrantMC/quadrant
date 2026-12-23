//! Getting a file onto the disk, with the hashes of the bytes written.

use std::{
    io::{Read, Write},
    path::Path,
    time::Duration,
};

use futures::StreamExt;
use sha1::{Digest, Sha1};
use sha2::Sha512;
use tokio::io::AsyncWriteExt;

use super::http::provider_http_client;
use crate::{
    Result,
    error::{ErrorCode, is_temporary},
};

/// The waits before the further attempts at a download.
const RETRY_DELAYS: [Duration; 2] = if cfg!(any(test, feature = "test-support")) {
    [Duration::from_millis(1); 2]
} else {
    [Duration::from_secs(1), Duration::from_secs(4)]
};

/// The lowercase hex digests a file is checked against: CurseForge publishes
/// the SHA-1, a modpack entry records the SHA-512, and Modrinth has both.
pub(crate) struct Hashes {
    pub sha1: String,
    pub sha512: String,
}

impl Hashes {
    pub fn of(bytes: &[u8]) -> Self {
        let mut hasher = Hasher::default();
        hasher.update(bytes);
        hasher.finish()
    }
}

#[derive(Default)]
struct Hasher {
    sha1: Sha1,
    sha512: Sha512,
}

impl Hasher {
    fn update(&mut self, bytes: &[u8]) {
        self.sha1.update(bytes);
        self.sha512.update(bytes);
    }

    fn finish(self) -> Hashes {
        Hashes {
            sha1: hex::encode(self.sha1.finalize()),
            sha512: hex::encode(self.sha512.finalize()),
        }
    }
}

/// Copies `reader` into `writer` and hashes the bytes copied.
pub(crate) fn copy_hashing(
    reader: &mut impl Read,
    writer: &mut impl Write,
) -> std::io::Result<Hashes> {
    let mut hasher = Hasher::default();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hasher.update(&buffer[..read]);
        writer.write_all(&buffer[..read])?;
    }
    Ok(hasher.finish())
}

/// Hashes a file on disk, read in chunks.
pub(crate) fn hash_file(path: &Path) -> std::io::Result<Hashes> {
    copy_hashing(&mut std::fs::File::open(path)?, &mut std::io::sink())
}

/// Streams `url` into the file `to` and calls `on_bytes` with how much has
/// arrived. What may go away by itself is tried again from the start, so
/// `on_bytes` can go back to a smaller number. A server that refuses the file
/// is [`ErrorCode::DownloadRefused`]: these downloads use no account, so
/// signing in wouldn't help.
pub(crate) async fn fetch(url: &str, to: &Path, mut on_bytes: impl FnMut(u64)) -> Result<Hashes> {
    for delay in RETRY_DELAYS {
        match fetch_once(url, to, &mut on_bytes).await {
            Err(error) if is_temporary(&error) => {
                log::warn!("A download failed and is tried again: {error:#}");
                tokio::time::sleep(delay).await;
            }
            result => return result,
        }
    }
    fetch_once(url, to, &mut on_bytes).await
}

async fn fetch_once(url: &str, to: &Path, on_bytes: &mut impl FnMut(u64)) -> Result<Hashes> {
    let response = provider_http_client()
        .get(url)
        .send()
        .await?
        .error_for_status()
        .map_err(|error| match error.status().map(|status| status.as_u16()) {
            Some(401 | 403) => anyhow::Error::from(error).context(ErrorCode::DownloadRefused),
            _ => error.into(),
        })?;
    let mut body = response.bytes_stream();
    let mut file = tokio::fs::File::create(to).await?;
    let mut hasher = Hasher::default();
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
    use crate::error::user_facing;
    use httpmock::prelude::*;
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
}
