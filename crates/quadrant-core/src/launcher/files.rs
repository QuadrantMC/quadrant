//! Getting many files at once: what is there already stays, and everything
//! else arrives under another name, is checked against its hash and only then
//! takes its place. Dropping the future of [`fetch_all`] cancels it, which
//! leaves nothing half-written under a real name.

mod meter;

use std::{
    collections::HashSet,
    panic::resume_unwind,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::{Context as _, anyhow};
use futures::{StreamExt as _, TryStreamExt as _};
use serde::{Deserialize, de::DeserializeOwned};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use super::sources;
use crate::{
    Result,
    download::{PartialDownload, fetch_with},
    error::{ErrorCode, is_not_found},
    fs::{Hex, hash, write_file_atomically},
    models::Transfer,
};
use meter::{Counted, Meter};

/// How a file proves to be the right one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    /// Lowercase hex.
    Sha1(String),
    /// Lowercase hex.
    Sha256(String),
    /// Its list has no hash, so the repository's own `.sha1` beside the file
    /// has to do. It is kept beside the file here too, for a [`Check::Full`].
    Sidecar,
}

impl Expected {
    pub(super) fn sha1(hash: &str) -> Result<Self> {
        sha1_of(hash).map(Self::Sha1)
    }
}

/// A SHA-1 a list gave, which it may have written in capitals.
pub(super) fn sha1_of(hash: &str) -> Result<String> {
    if hash.len() != 40 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(super::paths::untrusted(format!("{hash:?} is no SHA-1")));
    }
    Ok(hash.to_ascii_lowercase())
}

/// One file that has to be on the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileJob {
    /// `None` for a file only a loader's installer makes. It is checked, but
    /// can't be fetched.
    pub url: Option<String>,
    /// Where else it is, for when `url` doesn't have it. Only with a hash from
    /// a list, which shows that it is the same file.
    pub also_at: Vec<String>,
    pub path: PathBuf,
    pub size: Option<u64>,
    pub expected: Expected,
    /// Whether it is a program. Only Unix keeps note of that.
    pub executable: bool,
}

/// A file as Mojang's lists have it.
#[derive(Debug, Clone, Deserialize)]
pub struct Download {
    pub sha1: String,
    pub size: Option<u64>,
    pub url: String,
}

impl Download {
    /// What it takes to have it at `path`.
    pub(super) fn job(&self, path: PathBuf) -> Result<FileJob> {
        Ok(FileJob {
            url: Some(self.url.clone()),
            also_at: Vec::new(),
            path,
            size: self.size,
            expected: Expected::sha1(&self.sha1)?,
            executable: false,
        })
    }
}

/// How closely files that are there already are looked at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Check {
    /// By their size, for every start of the game. A file gets its name only
    /// after its hash was right.
    #[default]
    Quick,
    /// By their hash, to repair what something else has changed.
    Full,
}

/// Who hears of a [`Transfer`]. Called from any thread, a few times a second.
pub type OnTransfer<'a> = &'a (dyn Fn(Transfer) + Send + Sync);

const AT_ONCE: usize = 16;

/// Makes sure that all of `jobs` are on the disk.
pub async fn fetch_all(jobs: Vec<FileJob>, check: Check, report: OnTransfer<'_>) -> Result<()> {
    let missing = tokio::task::spawn_blocking(move || missing(jobs, check)).await?;
    let meter = Meter::new(&missing, report);
    // Collected first, or the compiler can't see that the whole install is
    // `Send` where a task runs it.
    let fetches: Vec<_> = missing.iter().map(|job| fetch(job, &meter)).collect();
    futures::stream::iter(fetches)
        .buffer_unordered(AT_ONCE)
        .try_collect::<Vec<()>>()
        .await?;
    Ok(())
}

/// Which of `jobs` still have to be fetched, each path once.
fn missing(mut jobs: Vec<FileJob>, check: Check) -> Vec<FileJob> {
    let mut seen = HashSet::new();
    jobs.retain(|job| seen.insert(job.path.clone()));
    if jobs.is_empty() {
        return jobs;
    }
    // Hashing the assets of one version takes a single core over a second.
    let threads = std::thread::available_parallelism().map_or(1, |threads| threads.get().min(8));
    let share = jobs.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let threads: Vec<_> = jobs
            .chunks(share)
            .map(|jobs| {
                scope.spawn(move || {
                    let missing = jobs.iter().filter(|job| !is_there(job, check));
                    missing.cloned().collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            // Files that weren't checked must not pass for files that are there.
            .flat_map(|thread| thread.join().unwrap_or_else(|panic| resume_unwind(panic)))
            .collect()
    })
}

fn is_there(job: &FileJob, check: Check) -> bool {
    let Ok(metadata) = job.path.metadata() else {
        return false;
    };
    if !metadata.is_file() || job.size.is_some_and(|size| size != metadata.len()) {
        return false;
    }
    let right = match (&job.expected, check) {
        (Expected::Sidecar, Check::Quick) => metadata.len() > 0,
        (Expected::Sidecar, Check::Full) => std::fs::read_to_string(kept_sidecar(&job.path))
            .is_ok_and(|hash| has_hash::<Sha1>(&job.path, &hash)),
        (_, Check::Quick) if job.size.is_some() => true,
        (Expected::Sha1(hash), _) => has_hash::<Sha1>(&job.path, hash),
        (Expected::Sha256(hash), _) => has_hash::<Sha256>(&job.path, hash),
    };
    right && (!job.executable || make_executable(&job.path).is_ok())
}

pub(super) fn has_hash<D: Digest + Default + Send>(path: &Path, expected: &str) -> bool {
    hash::<D>(path).is_ok_and(|found| found == expected)
}

async fn fetch(job: &FileJob, meter: &Meter<'_>) -> Result<()> {
    let name = job.path.display();
    let Some(url) = &job.url else {
        return Err(anyhow!("{name} is missing").context(ErrorCode::LoaderFilesMissing));
    };
    let folder = job.path.parent().context("a file needs a folder")?;
    tokio::fs::create_dir_all(folder).await?;
    let partial = PartialDownload(partial_path(&job.path));
    let mut counted = Counted::new(meter);
    let mut on_bytes = |bytes| counted.set(bytes);
    let to = &partial.0;
    let mut result = fetch_from(url, job, to, &mut on_bytes).await;
    for other in &job.also_at {
        if !result.as_ref().is_err_and(is_not_found) {
            break;
        }
        log::warn!("{url} is missing, trying {other}");
        match fetch_from(other, job, to, &mut on_bytes).await {
            Ok(()) => result = Ok(()),
            Err(error) => log::warn!("It can't be had there either: {error:#}"),
        }
    }
    result?;
    if job.executable {
        make_executable(to)?;
    }
    let (from, to) = (to.clone(), job.path.clone());
    tokio::task::spawn_blocking(move || move_into_place(&from, &to))
        .await?
        .with_context(|| format!("couldn't write {name}"))?;
    counted.keep();
    Ok(())
}

/// Writes what `url` has to `to`, if it is the file that `job` is for.
async fn fetch_from(
    url: &str,
    job: &FileJob,
    to: &Path,
    on_bytes: &mut (dyn FnMut(u64) + Send),
) -> Result<()> {
    let url = sources::trusted(url)?;
    let right = match &job.expected {
        Expected::Sha1(hash) => &download::<Sha1>(url.as_str(), to, on_bytes).await? == hash,
        Expected::Sha256(hash) => &download::<Sha256>(url.as_str(), to, on_bytes).await? == hash,
        Expected::Sidecar => {
            let hash = sidecar(url.as_str()).await?;
            let right = download::<Sha1>(url.as_str(), to, on_bytes).await? == hash;
            if right {
                write_file_atomically(kept_sidecar(&job.path), &hash)?;
            }
            right
        }
    };
    if !right {
        return Err(anyhow!("{url} isn't the file it should be").context(ErrorCode::Checksum));
    }
    Ok(())
}

/// Gives the file at `from` its real name `to`. Windows doesn't replace a file
/// that a game has open, which is fine when it is the same one.
pub(super) fn move_into_place(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to).or_else(|error| match hash::<Sha1>(from) {
        Ok(new) if has_hash::<Sha1>(to, &new) => Ok(()),
        _ => Err(error),
    })
}

/// Where the hash of a file is kept that only its repository knew.
pub(super) fn kept_sidecar(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".sha1");
    path.with_file_name(name)
}

/// How often a server is asked for a file that it says it doesn't have. On
/// 2027-01-02 every fourth answer of Forge's said so of files that were there.
const ASKED: u32 = 6;

#[derive(Default)]
pub(super) struct Tries(u32);

impl Tries {
    /// Whether to ask again after `result`, once it is time to.
    pub async fn ask_again<T>(&mut self, result: &Result<T>) -> bool {
        self.0 += 1;
        let again = self.0 < ASKED && result.as_ref().is_err_and(is_not_found);
        if again {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        again
    }
}

async fn download<D: Digest + Default + Send>(
    url: &str,
    to: &Path,
    on_bytes: &mut (dyn FnMut(u64) + Send),
) -> Result<String> {
    let mut tries = Tries::default();
    let result = loop {
        let result = fetch_with::<Hex<D>>(sources::client(), url, to, &mut *on_bytes).await;
        if !tries.ask_again(&result).await {
            break result;
        }
    };
    result.map_err(|error| {
        let redirected = error
            .downcast_ref::<reqwest::Error>()
            .is_some_and(reqwest::Error::is_redirect);
        let error = if redirected {
            error.context(ErrorCode::UnsafeDownload)
        } else {
            error
        };
        error.context(format!("couldn't download {url}"))
    })
}

/// What the repository says the SHA-1 of the file at `url` is.
async fn sidecar(url: &str) -> Result<String> {
    let address = format!("{url}.sha1");
    let mut tries = Tries::default();
    let answer = loop {
        let result = sources::get(&address).await;
        if !tries.ask_again(&result).await {
            break result?;
        }
    };
    let answer = String::from_utf8_lossy(&answer);
    // Some repositories write the file's name after it.
    sha1_of(answer.split_whitespace().next().unwrap_or_default())
}

/// A name of its own beside `path`, so that two downloads of the same file
/// don't write into each other and the rename stays on one disk.
pub(super) fn partial_path(path: &Path) -> PathBuf {
    let name = uuid::Uuid::new_v4().simple().to_string();
    path.with_file_name(format!(".{name}.part"))
}

/// Whether [`partial_path`] made the name of `path`.
pub(super) fn is_partial(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    name.and_then(|name| name.strip_prefix('.')?.strip_suffix(".part"))
        .is_some_and(|name| uuid::Uuid::try_parse(name).is_ok())
}

pub(super) fn make_executable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = path.metadata()?.permissions().mode();
        if mode & 0o111 != 0o111 {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode | 0o755))?;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Reads a list from `path`, or from `url` when the copy there is older than
/// `max_age`. An old copy is better than none, so it also answers when the
/// server doesn't.
pub(super) async fn cached_list<T: DeserializeOwned>(
    url: &str,
    path: &Path,
    max_age: Duration,
) -> Result<T> {
    cached(url, path, max_age, |answer| {
        Ok(serde_json::from_slice(answer)?)
    })
    .await
}

/// [`cached_list`] for a list that `read` understands.
pub(super) async fn cached<T>(
    url: &str,
    path: &Path,
    max_age: Duration,
    read: impl Fn(&[u8]) -> Result<T>,
) -> Result<T> {
    let copy = std::fs::read(path)
        .map_err(anyhow::Error::from)
        .and_then(|copy| read(&copy));
    // A copy from the future is as good as an old one.
    let age = path
        .metadata()
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok());
    if age.is_some_and(|age| age < max_age)
        && let Ok(copy) = copy
    {
        return Ok(copy);
    }
    let answer = async {
        let answer = sources::get(url).await?;
        let list = read(&answer)
            .with_context(|| format!("{url} answered something else"))
            .context(ErrorCode::BadResponse)?;
        Ok::<_, anyhow::Error>((answer, list))
    };
    match (answer.await, copy) {
        (Ok((answer, list)), _) => {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            write_file_atomically(path, answer)?;
            Ok(list)
        }
        (Err(error), Ok(copy)) => {
            log::warn!("Using the last copy of {url}: {error:#}");
            Ok(copy)
        }
        (Err(error), Err(_)) => Err(error),
    }
}

pub(super) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&std::fs::read(path)?)
        .with_context(|| format!("{} can't be read", path.display()))
        .context(ErrorCode::BadResponse)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::user_facing;
    use httpmock::prelude::*;
    use tempfile::tempdir;

    /// SHA-1 of `jar`.
    const JAR: &str = "f4c2e19dc8d1e80eb05ea2a18ecb4f53dbaa7f3e";

    fn job(server: &MockServer, folder: &Path, name: &str, expected: Expected) -> FileJob {
        FileJob {
            url: Some(server.url(format!("/{name}"))),
            also_at: Vec::new(),
            path: folder.join("deep").join(name),
            size: Some(3),
            expected,
            executable: false,
        }
    }

    fn jar_hash() -> Expected {
        Expected::Sha1(hex::encode(Sha1::digest("jar")))
    }

    fn files_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    async fn code(jobs: Vec<FileJob>) -> String {
        let error = fetch_all(jobs, Check::Quick, &|_| {}).await.unwrap_err();
        user_facing(error).to_string()
    }

    #[tokio::test]
    async fn only_missing_and_wrong_files_are_fetched() {
        let server = MockServer::start();
        let served = server.mock(|when, then| {
            when.method(GET);
            then.status(200).body("jar");
        });
        let dir = tempdir().unwrap();
        let mut jobs: Vec<_> = ["a", "b", "c"]
            .map(|name| job(&server, dir.path(), name, jar_hash()))
            .into();
        jobs[1].expected = Expected::Sha256(hex::encode(Sha256::digest("jar")));
        jobs[2].executable = true;
        // Listed twice, as version files do.
        jobs.push(jobs[0].clone());

        let transfers = std::sync::Mutex::new(Vec::new());
        fetch_all(jobs.clone(), Check::Quick, &|transfer| {
            transfers.lock().unwrap().push(transfer)
        })
        .await
        .unwrap();
        served.assert_calls(3);
        assert_eq!(files_in(&dir.path().join("deep")), ["a", "b", "c"]);
        let last = *transfers.lock().unwrap().last().unwrap();
        assert_eq!((last.files_done, last.files), (3, 3));
        assert_eq!((last.bytes_done, last.bytes), (9, 9));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |job: &FileJob| job.path.metadata().unwrap().permissions().mode() & 0o111;
            assert_eq!((mode(&jobs[0]), mode(&jobs[2])), (0, 0o111));
        }

        // The same size with other contents is only seen by a full check.
        std::fs::write(&jobs[0].path, "war").unwrap();
        fetch_all(jobs.clone(), Check::Quick, &|_| {})
            .await
            .unwrap();
        served.assert_calls(3);
        fetch_all(jobs.clone(), Check::Full, &|_| {}).await.unwrap();
        served.assert_calls(4);
        assert_eq!(std::fs::read(&jobs[0].path).unwrap(), b"jar");
        std::fs::write(&jobs[1].path, "short").unwrap();
        fetch_all(jobs, Check::Quick, &|_| {}).await.unwrap();
        served.assert_calls(5);
    }

    #[tokio::test]
    async fn a_wrong_file_never_gets_its_name() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET);
            then.status(200).body("bad");
        });
        let dir = tempdir().unwrap();
        let wrong = job(&server, dir.path(), "a", jar_hash());
        std::fs::create_dir(dir.path().join("deep")).unwrap();
        std::fs::write(&wrong.path, "older").unwrap();
        assert_eq!(code(vec![wrong.clone()]).await, "errorChecksum");
        assert_eq!(std::fs::read(&wrong.path).unwrap(), b"older");
        assert_eq!(files_in(&dir.path().join("deep")), ["a"]);
    }

    #[tokio::test]
    async fn a_server_that_forgets_its_files_now_and_then_is_asked_again() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut answered = 0;
            while let Ok((mut connection, _)) = listener.accept().await {
                answered += 1;
                let mut request = [0; 4096];
                let length = connection.read(&mut request).await.unwrap();
                let wants_hash = String::from_utf8_lossy(&request[..length]).contains(".sha1 ");
                let (status, body) = match (answered % 3, wants_hash) {
                    (2, true) => ("200 OK", hex::encode(Sha1::digest("jar"))),
                    (2, false) => ("200 OK", "jar".to_string()),
                    _ => ("404 Not Found", String::new()),
                };
                let length = body.len();
                let answer = format!(
                    "HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: {length}\r\n\r\n{body}"
                );
                connection.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        let dir = tempdir().unwrap();
        let forgotten = FileJob {
            url: Some(format!("http://{address}/a")),
            also_at: Vec::new(),
            path: dir.path().join("a"),
            size: None,
            expected: Expected::Sidecar,
            executable: false,
        };
        fetch_all(vec![forgotten], Check::Quick, &|_| {})
            .await
            .unwrap();
        server.abort();
        assert_eq!(std::fs::read(dir.path().join("a")).unwrap(), b"jar");
    }

    #[tokio::test]
    async fn a_missing_file_may_come_from_elsewhere_if_it_is_the_same() {
        let server = MockServer::start();
        for (path, status, body) in [
            ("/broken", 500, ""),
            ("/other", 200, "war"),
            ("/same", 200, "jar"),
        ] {
            server.mock(|when, then| {
                when.method(GET).path(path);
                then.status(status).body(body);
            });
        }
        let dir = tempdir().unwrap();
        let from = |name: &str, also_at: &[&str]| FileJob {
            also_at: also_at.iter().map(|path| server.url(*path)).collect(),
            ..job(&server, dir.path(), name, jar_hash())
        };
        assert_eq!(code(vec![from("gone", &["/other"])]).await, "errorNotFound");
        assert_eq!(code(vec![from("broken", &["/same"])]).await, "errorServer");
        assert_eq!(files_in(&dir.path().join("deep")), [""; 0]);

        let found = from("gone", &["/gone-too", "/other", "/same"]);
        let path = found.path.clone();
        fetch_all(vec![found], Check::Quick, &|_| {}).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"jar");
    }

    #[tokio::test]
    async fn a_file_without_a_hash_needs_the_one_beside_it() {
        let server = MockServer::start();
        for (name, body) in [
            ("/a", "jar".to_string()),
            (
                "/a.sha1",
                format!("{}  a.jar\n", hex::encode(Sha1::digest("jar"))),
            ),
            ("/b", "jar".to_string()),
            ("/b.sha1", JAR.to_string()),
            ("/c", "jar".to_string()),
        ] {
            server.mock(|when, then| {
                when.method(GET).path(name);
                then.status(200).body(body);
            });
        }
        let dir = tempdir().unwrap();
        let job = |name| job(&server, dir.path(), name, Expected::Sidecar);
        fetch_all(vec![job("a")], Check::Quick, &|_| {})
            .await
            .unwrap();
        assert_eq!(code(vec![job("b")]).await, "errorChecksum");
        assert_eq!(code(vec![job("c")]).await, "errorNotFound");
        assert_eq!(files_in(&dir.path().join("deep")), ["a", "a.sha1"]);

        // What was checked then is what a repair goes by, without a network.
        let mut there = job("a");
        there.size = None;
        there.url = Some("http://127.0.0.1:1/a".to_string());
        fetch_all(vec![there], Check::Full, &|_| {}).await.unwrap();
        std::fs::write(&job("a").path, "war").unwrap();
        fetch_all(vec![job("a")], Check::Full, &|_| {})
            .await
            .unwrap();
        assert_eq!(std::fs::read(&job("a").path).unwrap(), b"jar");
    }

    /// Windows refuses to replace a jar that a game has open, as Unix does in
    /// a folder that can't be written to.
    #[cfg(unix)]
    #[test]
    fn a_file_that_can_not_be_replaced_is_fine_when_it_is_the_same() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempdir().unwrap();
        let (new, there) = (dir.path().join("new"), dir.path().join("libraries/a"));
        std::fs::create_dir(there.parent().unwrap()).unwrap();
        std::fs::write(&new, "jar").unwrap();
        std::fs::write(&there, "jar").unwrap();
        let allow = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(there.parent().unwrap(), mode).unwrap();
        };
        allow(0o555);
        let same = move_into_place(&new, &there);
        std::fs::write(&new, "war").unwrap();
        let other = move_into_place(&new, &there);
        allow(0o755);
        same.unwrap();
        // Root may write anywhere.
        assert!(other.is_err() || std::fs::read(&there).unwrap() == b"war");
    }

    #[tokio::test]
    async fn a_redirect_leads_only_to_known_hosts() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET);
            then.status(302).header("location", "https://example.com/a");
        });
        let dir = tempdir().unwrap();
        let jobs = vec![job(&server, dir.path(), "a", jar_hash())];
        assert_eq!(code(jobs).await, "errorUnsafeDownload");
    }

    #[tokio::test]
    async fn an_installers_own_file_is_not_fetched() {
        let server = MockServer::start();
        let dir = tempdir().unwrap();
        let mut made = job(&server, dir.path(), "a", jar_hash());
        made.url = None;
        assert_eq!(code(vec![made]).await, "errorLoaderFilesMissing");
    }

    #[tokio::test]
    async fn cancelling_leaves_nothing_behind() {
        // Sends the start of the file and never the rest.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (sent, started) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt as _;
            let (mut connection, _) = listener.accept().await.unwrap();
            let head = "HTTP/1.1 200 OK\r\ncontent-length: 1000\r\n\r\nsome";
            connection.write_all(head.as_bytes()).await.unwrap();
            sent.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        let dir = tempdir().unwrap();
        let stuck = FileJob {
            url: Some(format!("http://{address}/a")),
            also_at: Vec::new(),
            path: dir.path().join("a"),
            size: Some(1000),
            expected: jar_hash(),
            executable: false,
        };
        let received = tokio::sync::Notify::new();
        let report = |transfer: Transfer| {
            if transfer.bytes_done > 0 {
                received.notify_one();
            }
        };
        tokio::select! {
            result = fetch_all(vec![stuck], Check::Quick, &report) => panic!("{result:?}"),
            _ = async {
                started.await.unwrap();
                // The report of the first bytes may fall into the pause after
                // the one of the start, so don't insist on it.
                let _ = tokio::time::timeout(Duration::from_millis(300), received.notified()).await;
                assert_eq!(files_in(dir.path()).len(), 1);
            } => {}
        }
        server.abort();
        assert_eq!(files_in(dir.path()), [""; 0]);
    }

    #[tokio::test]
    async fn an_old_list_answers_while_the_server_does_not() {
        let server = MockServer::start();
        let mut answer = server.mock(|when, then| {
            when.method(GET);
            then.status(200).body("[1]");
        });
        let dir = tempdir().unwrap();
        let path = dir.path().join("lists").join("a.json");
        let url = server.url("/a.json");
        let hour = Duration::from_secs(3600);
        let ask = async |max_age| cached_list::<Vec<i32>>(&url, &path, max_age).await;

        assert_eq!(ask(hour).await.unwrap(), [1]);
        assert_eq!(ask(hour).await.unwrap(), [1]);
        answer.assert_calls(1);
        answer.delete();
        let mut nonsense = server.mock(|when, then| {
            when.method(GET);
            then.status(200).body("<html>");
        });
        assert_eq!(ask(Duration::ZERO).await.unwrap(), [1]);
        nonsense.assert_calls(1);
        std::fs::write(&path, "damaged").unwrap();
        let error = user_facing(ask(hour).await.unwrap_err());
        assert_eq!(error.to_string(), "errorBadResponse");
        nonsense.delete();
        server.mock(|when, then| {
            when.method(GET);
            then.status(200).body("[2]");
        });
        assert_eq!(ask(hour).await.unwrap(), [2]);
    }
}
