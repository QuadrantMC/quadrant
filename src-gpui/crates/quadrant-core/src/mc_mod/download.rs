//! Getting a file onto the disk, with the hashes of the bytes written.

use super::http::{check_status, provider_http_client};
use crate::{
    Result,
    error::{ErrorCode, is_temporary},
    fs::{Hasher, Hashes},
};
use futures::StreamExt;
use std::{path::Path, time::Duration};
use tokio::io::AsyncWriteExt;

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
    let response = provider_http_client().get(url).send().await?;
    let mut body = check_status(response, ErrorCode::DownloadRefused)?.bytes_stream();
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
}
