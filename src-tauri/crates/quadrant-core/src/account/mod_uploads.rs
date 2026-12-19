//! Uploading a pack's unknown jars to Quadrant, so a shared or synced pack
//! can carry files no provider publishes.

use std::{collections::HashSet, io::Write, path::Path, time::Duration};

use bytes::Bytes;
use once_cell::sync::Lazy;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};

use crate::{
    Result,
    account::{
        backend_base_url,
        id::{parse_success_body, response_preview},
        send_with_token_refresh,
    },
    error::ErrorCode,
    mc_mod::{IdentifiedMod, download_file_name, identify_jars, unknown_jars},
    models::{InstalledMod, LocalModpack, ModSource, is_portable_file_name, modpack_path},
    modpacks::{register_mod, safe_download_file_name, validate_modpack_name},
    ports::{SecretStore, SettingsStore},
};

/// The limits that apply to an account, in bytes and files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadLimits {
    pub max_file_size: u64,
    pub max_file_count: u64,
    pub max_total_size: u64,
}

/// What an account's uploads already take of its limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadUsage {
    pub file_count: u64,
    pub total_size: u64,
}

/// One file the account uploaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModUpload {
    pub id: String,
    pub sha512: String,
    pub size: u64,
    pub file_name: String,
    pub created_at: String,
    /// Whether the account tagged the file as adult content.
    #[serde(default)]
    pub nsfw: bool,
    /// Whether the file counts as adult content, which an admin or else the
    /// majority of the accounts that uploaded it decides. Only listings and
    /// tag changes say.
    #[serde(default)]
    pub file_nsfw: Option<bool>,
    /// What an admin decided about the file, if one did.
    #[serde(default)]
    pub nsfw_override: Option<bool>,
    pub download_url: String,
}

/// The account's uploads with its limits, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModUploads {
    pub can_upload: bool,
    pub limits: UploadLimits,
    pub usage: UploadUsage,
    pub files: Vec<ModUpload>,
}

/// A file some account already uploaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadLookup {
    pub sha512: String,
    pub size: u64,
    pub owned: bool,
    pub download_url: String,
}

/// Why a jar can't be uploaded at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum UploadBlocker {
    /// The name breaks the file rules every client must be able to install.
    BadName,
    /// The file is not a jar: not a complete zip archive, or one with no
    /// manifest, mod loader metadata or class in it.
    NotAJar,
    /// The pack already installs this exact file under another file name.
    AlreadyInPack { name: String },
}

/// The limit an upload would break.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LimitReason {
    TooLarge,
    FileCount,
    Storage,
}

/// A jar in a pack that no manifest entry names.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnknownModFile {
    pub file_name: String,
    pub size: u64,
    pub sha512: String,
    pub blocker: Option<UploadBlocker>,
    /// Provider projects that publish this exact file, ready to register.
    pub matches: Vec<InstalledMod>,
}

/// A pack's unknown jars, and whether the providers could be asked about them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnknownModFiles {
    pub files: Vec<UnknownModFile>,
    /// A provider lookup failed, so a jar without matches may still be
    /// published somewhere.
    pub provider_check_failed: bool,
}

/// What [`upload_unknown_mod`] did with a jar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum UploadOutcome {
    /// Uploaded and added to the pack.
    Uploaded { upload: ModUpload },
    /// The account already owned this file; it is now in the pack.
    AlreadyOwned { upload: ModUpload },
    /// Over a limit, the pack now uses a copy other accounts keep.
    ReferencedExisting { download_url: String },
    /// Over a limit, but other accounts keep a copy the pack could use. Ask
    /// the user, then call again with `reference_existing`.
    ExistingCopyAvailable { reason: LimitReason },
    /// Over a limit, and nobody else keeps a copy.
    Refused { reason: LimitReason },
    /// The pack already installs this file under another name, so nothing
    /// was sent.
    AlreadyInPack { name: String },
}

const EMPTY_BODY: &str = "Mod upload request returned an empty body";

/// Sending can take far longer than the shared client's read timeout allows,
/// so uploads get a client without one and a deadline sized to the file.
static UPLOAD_HTTP_CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    crate::mc_mod::http::client_builder_without_read_timeout()
        .build()
        .expect("failed to build the upload HTTP client")
});

/// Generous enough for a slow line: 32 KiB/s plus five minutes.
fn upload_timeout(size: u64) -> Duration {
    Duration::from_secs(300 + size / 32_768)
}

fn uploads_url() -> String {
    format!("{}/quadrant/uploads", backend_base_url())
}

/// Whether `file_name` may be uploaded: a portable name that ends in `.jar`,
/// as the server's `ModFileName` has it. A file named only `.jar` counts.
fn is_uploadable_name(file_name: &str) -> bool {
    let bytes = file_name.as_bytes();
    is_portable_file_name(file_name)
        && bytes.len() >= 4
        && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".jar")
}

fn upload_blocker(file_name: &str, is_jar: bool) -> Option<UploadBlocker> {
    if !is_uploadable_name(file_name) {
        Some(UploadBlocker::BadName)
    } else if !is_jar {
        Some(UploadBlocker::NotAJar)
    } else {
        None
    }
}

/// The entry of `mods` that already installs a jar hashing to `sha512`,
/// named the way the user knows it. A provider entry added from an
/// identified jar records that jar's hash, so it is found too.
fn name_in_pack(mods: &[InstalledMod], sha512: &str) -> Option<String> {
    let entry = mods
        .iter()
        .find(|entry| entry.id == sha512 || entry.sha512.as_deref() == Some(sha512))?;
    Some(if !entry.name.is_empty() {
        entry.name.clone()
    } else {
        download_file_name(&entry.download_url).unwrap_or_else(|| entry.id.clone())
    })
}

/// The body of the server's own 413. Any other 413 comes from a proxy.
const FILE_TOO_LARGE: &str = "The file is too large";

/// The error a failed uploads request becomes. The server answers in plain
/// text, and a status can mean more than one thing, so the body decides.
fn request_error(status: StatusCode, body: &str) -> anyhow::Error {
    let code = match (status.as_u16(), body.trim()) {
        // The body stalled or broke on its way, which says nothing about the file.
        (400, "Failed to read the upload") => Some(ErrorCode::Network),
        (400, _) => Some(ErrorCode::UploadRejected),
        (403, "Mod uploads are not enabled for this account") => Some(ErrorCode::UploadsNotEnabled),
        (403, "This file is banned from Quadrant") => Some(ErrorCode::UploadBanned),
        (404, "Upload not found" | "File not found") => Some(ErrorCode::NotFound),
        // A server from before uploads answers its routes with a bare 404 too.
        (404, _) => Some(ErrorCode::UploadsUnavailable),
        (409, "File count limit reached") => Some(ErrorCode::UploadFileCountLimit),
        (409, _) => Some(ErrorCode::UploadStorageLimit),
        (413, FILE_TOO_LARGE) => Some(ErrorCode::UploadTooLarge),
        // A proxy in front of the server caps request bodies below the
        // account's limit, so the answer says nothing about that limit.
        (413, _) => Some(ErrorCode::UploadBlockedBySize),
        // The bucket behind the server, not the server, failed.
        (502, "Could not store the file") => Some(ErrorCode::UploadNotStored),
        // Only a client that didn't gzip its body gets this.
        (415, _) => Some(ErrorCode::UploadRejected),
        _ => ErrorCode::from_status(status),
    };
    let error = anyhow::anyhow!(
        "Mod upload request failed with {status}: {}",
        response_preview(body)
    );
    match code {
        Some(code) => error.context(code),
        None => error,
    }
}

async fn read_json<T: serde::de::DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
        return Err(request_error(status, &body));
    }
    parse_success_body(&body, "Mod upload request failed", EMPTY_BODY)
}

/// The account's uploads, limits and usage.
pub async fn get_mod_uploads(
    secret_store: &impl SecretStore,
    user_agent: &str,
    client_id: &str,
    client_secret: &str,
) -> Result<ModUploads> {
    let url = uploads_url();
    let response = send_with_token_refresh(
        secret_store,
        user_agent,
        client_id,
        client_secret,
        |token| {
            crate::account::account_http_client()
                .get(&url)
                .header("User-Agent", user_agent)
                .bearer_auth(token)
                .send()
        },
    )
    .await?;
    read_json(response).await
}

/// The SHA-512s of the signed-in account's uploads, or none when signed out
/// or when they can't be read, so a review then names every uploaded file.
pub async fn own_upload_hashes(
    secret_store: &impl SecretStore,
    user_agent: &str,
    client_id: &str,
    client_secret: &str,
) -> HashSet<String> {
    if secret_store
        .get_secret("accountToken")
        .ok()
        .flatten()
        .is_none()
    {
        return HashSet::new();
    }
    match get_mod_uploads(secret_store, user_agent, client_id, client_secret).await {
        Ok(uploads) => uploads.files.into_iter().map(|file| file.sha512).collect(),
        Err(error) => {
            log::warn!("Couldn't read this account's uploads: {error:#}");
            HashSet::new()
        }
    }
}

/// Gives up the account's ownership of one upload. The file stays available
/// while another account owns it.
pub async fn delete_mod_upload(
    secret_store: &impl SecretStore,
    user_agent: &str,
    client_id: &str,
    client_secret: &str,
    id: &str,
) -> Result<()> {
    let url = format!("{}/{}", uploads_url(), urlencoding::encode(id));
    let response = send_with_token_refresh(
        secret_store,
        user_agent,
        client_id,
        client_secret,
        |token| {
            crate::account::account_http_client()
                .delete(&url)
                .header("User-Agent", user_agent)
                .bearer_auth(token)
                .send()
        },
    )
    .await?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body = response.text().await?;
    Err(request_error(status, &body))
}

/// Tags or untags one of the account's uploads as adult content.
pub async fn tag_mod_upload(
    secret_store: &impl SecretStore,
    user_agent: &str,
    client_id: &str,
    client_secret: &str,
    id: &str,
    nsfw: bool,
) -> Result<ModUpload> {
    let url = format!("{}/{}", uploads_url(), urlencoding::encode(id));
    let response = send_with_token_refresh(
        secret_store,
        user_agent,
        client_id,
        client_secret,
        |token| {
            crate::account::account_http_client()
                .patch(&url)
                .header("User-Agent", user_agent)
                .bearer_auth(token)
                .json(&serde_json::json!({ "nsfw": nsfw }))
                .send()
        },
    )
    .await?;
    read_json(response).await
}

#[derive(Deserialize)]
struct UploadLink {
    url: String,
}

/// A short-lived link to one of the account's own uploads. It needs no
/// session, so a browser can open it whatever the file's tag.
pub async fn mod_upload_link(
    secret_store: &impl SecretStore,
    user_agent: &str,
    client_id: &str,
    client_secret: &str,
    id: &str,
) -> Result<String> {
    let url = format!("{}/{}/link", uploads_url(), urlencoding::encode(id));
    let response = send_with_token_refresh(
        secret_store,
        user_agent,
        client_id,
        client_secret,
        |token| {
            crate::account::account_http_client()
                .get(&url)
                .header("User-Agent", user_agent)
                .bearer_auth(token)
                .send()
        },
    )
    .await?;
    Ok(read_json::<UploadLink>(response).await?.url)
}

/// Which uploaded files tagged as adult content this copy may download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NsfwFiles {
    /// Every one, for a signed-in account.
    All,
    /// The account's own only, until the user turns adult content on.
    Hidden,
    /// The account's own only, whatever the user picked.
    MsStore,
}

impl NsfwFiles {
    fn new(store_build: bool, show: bool) -> Self {
        match (store_build, show) {
            (true, _) => Self::MsStore,
            (false, true) => Self::All,
            (false, false) => Self::Hidden,
        }
    }

    pub fn from_settings(settings: &impl SettingsStore) -> Result<Self> {
        Ok(Self::new(
            crate::models::is_store_build(),
            settings.get_bool("showAdultContent")?.unwrap_or(false),
        ))
    }

    /// Why a file of another account is refused, if it is.
    fn refusal(self) -> Option<ErrorCode> {
        match self {
            Self::All => None,
            Self::Hidden => Some(ErrorCode::NsfwHidden),
            Self::MsStore => Some(ErrorCode::NsfwMsStore),
        }
    }
}

/// Who downloads uploaded files, and which of the tagged ones they may have.
pub struct UploadDownloads<'a, S> {
    pub secret_store: &'a S,
    pub user_agent: &'a str,
    pub client_id: &'a str,
    pub client_secret: &'a str,
    pub nsfw: NsfwFiles,
}

impl<S: SecretStore> UploadDownloads<'_, S> {
    /// Requests an uploaded file. `url` must already be known to be one of
    /// the API's. The account is only named once the server says the file
    /// is adult content, by answering 401.
    pub(crate) async fn fetch(&self, url: &str) -> Result<reqwest::Response> {
        let client = crate::mc_mod::http::provider_http_client();
        let mut response = client.get(url).send().await?;
        let refusal = self.nsfw.refusal();
        if response.status() == StatusCode::UNAUTHORIZED {
            if self.secret_store.get_secret("accountToken")?.is_none() {
                return Err(refusal.unwrap_or(ErrorCode::NsfwSignIn).into());
            }
            response = send_with_token_refresh(
                self.secret_store,
                self.user_agent,
                self.client_id,
                self.client_secret,
                |token| {
                    let request = client.get(url).bearer_auth(token);
                    match refusal {
                        Some(_) => request.header("X-Quadrant-Nsfw", "own"),
                        None => request,
                    }
                    .send()
                },
            )
            .await?;
        }
        match (response.status(), refusal) {
            (StatusCode::NOT_FOUND, _) => Err(ErrorCode::UploadDeleted.into()),
            (StatusCode::UNAUTHORIZED, _) => Err(ErrorCode::NsfwSignIn.into()),
            (StatusCode::FORBIDDEN, Some(refusal)) => Err(refusal.into()),
            _ => Ok(response),
        }
    }
}

/// The copy of a file other accounts keep, if any does.
pub async fn lookup_upload(
    secret_store: &impl SecretStore,
    user_agent: &str,
    client_id: &str,
    client_secret: &str,
    sha512: &str,
    file_name: &str,
) -> Result<Option<UploadLookup>> {
    let url = format!("{}/lookup/{sha512}", uploads_url());
    let response = send_with_token_refresh(
        secret_store,
        user_agent,
        client_id,
        client_secret,
        |token| {
            crate::account::account_http_client()
                .get(&url)
                .query(&[("file_name", file_name)])
                .header("User-Agent", user_agent)
                .bearer_auth(token)
                .send()
        },
    )
    .await?;
    if response.status() == StatusCode::NOT_FOUND {
        let body = response.text().await?;
        if body.trim() == "File not found" {
            return Ok(None);
        }
        return Err(request_error(StatusCode::NOT_FOUND, &body));
    }
    read_json(response).await.map(Some)
}

enum PutResult {
    Stored { upload: ModUpload, created: bool },
    OverLimit(LimitReason),
}

/// Sends a jar, gzipped, under the hash and name of the original.
#[allow(clippy::too_many_arguments)]
async fn put_upload(
    secret_store: &impl SecretStore,
    user_agent: &str,
    client_id: &str,
    client_secret: &str,
    sha512: &str,
    file_name: &str,
    nsfw: bool,
    gzipped: Bytes,
    size: u64,
) -> Result<PutResult> {
    let url = format!("{}/{sha512}", uploads_url());
    let response = send_with_token_refresh(
        secret_store,
        user_agent,
        client_id,
        client_secret,
        |token| {
            UPLOAD_HTTP_CLIENT
                .put(&url)
                .query(&[("file_name", file_name)])
                .query(&[("nsfw", nsfw)])
                .header("User-Agent", user_agent)
                .header("Content-Type", "application/octet-stream")
                .header("Content-Encoding", "gzip")
                .timeout(upload_timeout(size))
                .bearer_auth(token)
                .body(gzipped.clone())
                .send()
        },
    )
    .await?;
    let status = response.status();
    match status {
        StatusCode::CREATED | StatusCode::OK => Ok(PutResult::Stored {
            upload: read_json(response).await?,
            created: status == StatusCode::CREATED,
        }),
        // The limits can change after the client checked them.
        StatusCode::PAYLOAD_TOO_LARGE => {
            let body = response.text().await?;
            if body.trim() == FILE_TOO_LARGE {
                Ok(PutResult::OverLimit(LimitReason::TooLarge))
            } else {
                Err(request_error(status, &body))
            }
        }
        StatusCode::CONFLICT => {
            let body = response.text().await?;
            Ok(PutResult::OverLimit(
                if body.trim() == "File count limit reached" {
                    LimitReason::FileCount
                } else {
                    LimitReason::Storage
                },
            ))
        }
        _ => {
            let body = response.text().await?;
            Err(request_error(status, &body))
        }
    }
}

/// The limit owning one more file of `size` would break, if any. A file the
/// account already owns costs nothing.
fn over_limit(uploads: &ModUploads, sha512: &str, size: u64) -> Option<LimitReason> {
    if uploads.files.iter().any(|file| file.sha512 == sha512) {
        return None;
    }
    let (limits, usage) = (&uploads.limits, &uploads.usage);
    if size > limits.max_file_size {
        Some(LimitReason::TooLarge)
    } else if usage.file_count + 1 > limits.max_file_count {
        Some(LimitReason::FileCount)
    } else if usage.total_size + size > limits.max_total_size {
        Some(LimitReason::Storage)
    } else {
        None
    }
}

/// Lists the pack's unknown jars, each with what would stop its upload and
/// the provider projects that publish it. Every jar is read and hashed once.
pub async fn list_unknown_mods(
    mc_folder: &Path,
    modpack: &str,
    curseforge_enabled: bool,
    modrinth_enabled: bool,
) -> Result<UnknownModFiles> {
    let jars = unknown_jars(mc_folder, modpack).await?;
    let in_pack = crate::modpacks::get_modpack(mc_folder, modpack)
        .await?
        .map(|listed| listed.mods)
        .unwrap_or_default();
    let (identified, provider_check_failed) =
        match identify_jars(&jars, curseforge_enabled, modrinth_enabled).await {
            Ok(found) => found,
            Err(error) => {
                log::warn!("Couldn't look the unknown mods up on the providers: {error:#}");
                (Vec::new(), true)
            }
        };
    let files = jars
        .into_iter()
        .map(|jar| {
            let matches: Vec<InstalledMod> = identified
                .iter()
                .filter(|found: &&IdentifiedMod| found.file_name == jar.file_name)
                .map(|found| found.installed_mod.clone())
                .collect();
            UnknownModFile {
                blocker: name_in_pack(&in_pack, &jar.sha512)
                    .map(|name| UploadBlocker::AlreadyInPack { name })
                    .or_else(|| upload_blocker(&jar.file_name, jar.is_jar)),
                matches,
                file_name: jar.file_name,
                size: jar.size,
                sha512: jar.sha512,
            }
        })
        .collect();
    Ok(UnknownModFiles {
        files,
        provider_check_failed,
    })
}

struct ReadJar {
    sha512: String,
    size: u64,
    contents: Vec<u8>,
}

/// Reads and hashes a jar on the blocking pool.
async fn read_jar(path: std::path::PathBuf, file_name: String) -> Result<ReadJar> {
    tokio::task::spawn_blocking(move || {
        if upload_blocker(&file_name, crate::mc_mod::is_jar(&path)).is_some() {
            return Err(anyhow::Error::from(ErrorCode::UploadRejected));
        }
        let contents = std::fs::read(&path)?;
        Ok(ReadJar {
            sha512: crate::mc_mod::cache::sha512_hex(&contents),
            size: contents.len() as u64,
            contents,
        })
    })
    .await?
}

/// Gzips a jar on the blocking pool, only once it is going to be sent.
async fn gzip(contents: Vec<u8>) -> Result<Bytes> {
    tokio::task::spawn_blocking(move || {
        // One encoder run makes the single gzip member the server requires.
        // The server stores these bytes as they are, and a jar is already
        // deflated, so a slower level would gain little.
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
        encoder.write_all(&contents)?;
        Ok(Bytes::from(encoder.finish()?))
    })
    .await?
}

/// Adds the uploaded file to the pack as the entry that installs it. The
/// server's URL must name the same file and hash, or the entry would install
/// something else than the jar in the pack.
async fn register_upload(
    mc_folder: &Path,
    existing_modpacks: &[LocalModpack],
    modpack: &str,
    file_name: &str,
    sha512: &str,
    returned_sha512: &str,
    download_url: &str,
) -> Result<()> {
    if returned_sha512 != sha512
        || safe_download_file_name(download_url, &ModSource::Quadrant)? != file_name
    {
        return Err(
            anyhow::anyhow!("the server answered with another file: {download_url}")
                .context(ErrorCode::BadResponse),
        );
    }
    let entry = InstalledMod {
        name: file_name.to_string(),
        mod_type: "Mod".to_string(),
        sha512: Some(sha512.to_string()),
        ..InstalledMod::minimal(
            sha512.to_string(),
            ModSource::Quadrant,
            download_url.to_string(),
        )
    };
    register_mod(mc_folder, existing_modpacks, entry, modpack)
        .await
        .map_err(|error| {
            error.context(format!(
                "{file_name} is on Quadrant but couldn't be added to \"{modpack}\""
            ))
        })
}

/// Uploads one of a pack's unknown jars and adds it to the pack as a
/// `ModSource::Quadrant` entry. Over a limit it falls back to a copy other
/// accounts keep, which is only used once the user agreed, by calling again
/// with `reference_existing`. `nsfw` tags the upload as adult content; a copy
/// other accounts keep has their tag instead. Retrying after a failure is safe: the server
/// answers a file the account owns with 200.
#[allow(clippy::too_many_arguments)]
pub async fn upload_unknown_mod(
    mc_folder: &Path,
    existing_modpacks: &[LocalModpack],
    modpack: &str,
    file_name: &str,
    reference_existing: bool,
    nsfw: bool,
    secret_store: &impl SecretStore,
    user_agent: &str,
    client_id: &str,
    client_secret: &str,
) -> Result<UploadOutcome> {
    validate_modpack_name(modpack)?;
    if !is_uploadable_name(file_name) {
        return Err(anyhow::Error::from(ErrorCode::UploadRejected));
    }
    let listed = existing_modpacks
        .iter()
        .find(|listed| listed.name == modpack)
        .ok_or_else(|| anyhow::Error::from(ErrorCode::ModpackMissing))?;
    listed.ensure_manifest_readable()?;
    if listed
        .mods
        .iter()
        .any(|entry| download_file_name(&entry.download_url).as_deref() == Some(file_name))
    {
        return Err(anyhow::Error::from(ErrorCode::ModAlreadyRegistered));
    }

    log::info!("Uploading {file_name} from modpack \"{modpack}\"");
    let jar = read_jar(
        modpack_path(mc_folder, modpack).join(file_name),
        file_name.to_string(),
    )
    .await?;
    if let Some(name) = name_in_pack(&listed.mods, &jar.sha512) {
        return Ok(UploadOutcome::AlreadyInPack { name });
    }
    let uploads = get_mod_uploads(secret_store, user_agent, client_id, client_secret).await?;
    if !uploads.can_upload {
        return Err(anyhow::Error::from(ErrorCode::UploadsNotEnabled));
    }

    let reason = match over_limit(&uploads, &jar.sha512, jar.size) {
        Some(reason) => reason,
        None => match put_upload(
            secret_store,
            user_agent,
            client_id,
            client_secret,
            &jar.sha512,
            file_name,
            nsfw,
            gzip(jar.contents).await?,
            jar.size,
        )
        .await?
        {
            PutResult::Stored { upload, created } => {
                register_upload(
                    mc_folder,
                    existing_modpacks,
                    modpack,
                    file_name,
                    &jar.sha512,
                    &upload.sha512,
                    &upload.download_url,
                )
                .await?;
                return Ok(if created {
                    UploadOutcome::Uploaded { upload }
                } else {
                    UploadOutcome::AlreadyOwned { upload }
                });
            }
            PutResult::OverLimit(reason) => reason,
        },
    };

    let lookup = lookup_upload(
        secret_store,
        user_agent,
        client_id,
        client_secret,
        &jar.sha512,
        file_name,
    )
    .await?;
    let Some(existing) = lookup else {
        return Ok(UploadOutcome::Refused { reason });
    };
    if !reference_existing {
        return Ok(UploadOutcome::ExistingCopyAvailable { reason });
    }
    register_upload(
        mc_folder,
        existing_modpacks,
        modpack,
        file_name,
        &jar.sha512,
        &existing.sha512,
        &existing.download_url,
    )
    .await?;
    Ok(UploadOutcome::ReferencedExisting {
        download_url: existing.download_url,
    })
}

#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use super::*;
    use crate::{
        models::{InstalledModpack, ModLoader},
        modpacks::{create_modpack, get_modpack},
    };
    use httpmock::{
        Method::{DELETE, GET, POST, PUT},
        MockServer,
    };
    use std::{collections::HashMap, io::Read, path::PathBuf, sync::Mutex};

    const FILE_NAME: &str = "My Mod ç.jar";
    const ENCODED_NAME: &str = "My%20Mod%20%C3%A7.jar";

    #[test]
    fn a_store_build_never_shows_other_accounts_adult_files() {
        assert_eq!(NsfwFiles::new(false, false), NsfwFiles::Hidden);
        assert_eq!(NsfwFiles::new(false, true), NsfwFiles::All);
        assert_eq!(NsfwFiles::new(true, true), NsfwFiles::MsStore);
        assert_eq!(NsfwFiles::new(true, false), NsfwFiles::MsStore);
    }

    #[derive(Default)]
    struct MemorySecretStore {
        values: Mutex<HashMap<String, String>>,
    }

    impl SecretStore for MemorySecretStore {
        fn get_secret(&self, key: &str) -> Result<Option<String>> {
            Ok(self.values.lock().unwrap().get(key).cloned())
        }

        fn set_secret(&self, key: &str, value: &str) -> Result<()> {
            self.values
                .lock()
                .unwrap()
                .insert(key.to_string(), value.to_string());
            Ok(())
        }

        fn delete_secret(&self, key: &str) -> Result<()> {
            self.values.lock().unwrap().remove(key);
            Ok(())
        }
    }

    fn signed_in() -> MemorySecretStore {
        let store = MemorySecretStore::default();
        store.set_secret("accountToken", "access").unwrap();
        store.set_secret("refreshToken", "refresh").unwrap();
        store
    }

    /// A zip archive with one stored entry per name.
    fn zip_with(names: &[&str]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .last_modified_time(zip::DateTime::default());
        for name in names {
            zip.start_file(*name, options).unwrap();
            std::io::Write::write_all(&mut zip, &[b'q'; 2048]).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn jar_bytes() -> Vec<u8> {
        zip_with(&["fabric.mod.json", "com/example/Mod.class"])
    }

    fn jar_sha512() -> String {
        crate::mc_mod::cache::sha512_hex(&jar_bytes())
    }

    struct Pack {
        _dir: tempfile::TempDir,
        mc_folder: PathBuf,
    }

    impl Pack {
        async fn listing(&self) -> Vec<LocalModpack> {
            get_modpack(&self.mc_folder, "alpha")
                .await
                .unwrap()
                .into_iter()
                .collect()
        }

        fn manifest(&self) -> InstalledModpack {
            serde_json::from_slice(
                &std::fs::read(modpack_path(&self.mc_folder, "alpha").join("modConfigV2.json"))
                    .unwrap(),
            )
            .unwrap()
        }

        async fn upload(
            &self,
            store: &MemorySecretStore,
            reference_existing: bool,
        ) -> Result<UploadOutcome> {
            self.upload_named(store, FILE_NAME, reference_existing)
                .await
        }

        async fn upload_named(
            &self,
            store: &MemorySecretStore,
            file_name: &str,
            reference_existing: bool,
        ) -> Result<UploadOutcome> {
            upload_unknown_mod(
                &self.mc_folder,
                &self.listing().await,
                "alpha",
                file_name,
                reference_existing,
                true,
                store,
                "test-agent",
                "client-id",
                "client-secret",
            )
            .await
        }
    }

    fn pack_with_jar() -> Pack {
        let dir = tempfile::tempdir().unwrap();
        let mc_folder = dir.path().join("minecraft");
        std::fs::create_dir_all(&mc_folder).unwrap();
        create_modpack(&mc_folder, &[], "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        std::fs::write(
            modpack_path(&mc_folder, "alpha").join(FILE_NAME),
            jar_bytes(),
        )
        .unwrap();
        Pack {
            _dir: dir,
            mc_folder,
        }
    }

    fn start_server() -> MockServer {
        let server = MockServer::start();
        unsafe {
            std::env::set_var("QUADRANT_API_BASE_URL", server.base_url());
        }
        server
    }

    fn download_url(server: &MockServer) -> String {
        format!(
            "{}/quadrant/uploads/files/{}/{ENCODED_NAME}",
            server.base_url(),
            jar_sha512()
        )
    }

    fn upload_json(server: &MockServer) -> serde_json::Value {
        serde_json::json!({
            "id": "upload-1",
            "sha512": jar_sha512(),
            "size": jar_bytes().len(),
            "file_name": FILE_NAME,
            "created_at": "2026-12-18T00:00:00Z",
            "download_url": download_url(server),
        })
    }

    fn mock_uploads(server: &MockServer, usage: (u64, u64), max_file_size: u64) {
        server.mock(|when, then| {
            when.method(GET).path("/quadrant/uploads");
            then.status(200).json_body(serde_json::json!({
                "can_upload": true,
                "limits": {
                    "max_file_size": max_file_size,
                    "max_file_count": 25,
                    "max_total_size": 524288000,
                },
                "usage": { "file_count": usage.0, "total_size": usage.1 },
                "files": [],
            }));
        });
    }

    /// The body decoded as exactly one gzip member, with nothing after it.
    fn single_gzip_member(body: &[u8]) -> Option<Vec<u8>> {
        let mut decoder = flate2::bufread::GzDecoder::new(body);
        let mut decoded = Vec::new();
        decoder.read_to_end(&mut decoded).ok()?;
        decoder.into_inner().is_empty().then_some(decoded)
    }

    #[tokio::test]
    async fn an_upload_sends_one_gzip_member_and_adds_a_quadrant_entry() {
        let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        let server = start_server();
        mock_uploads(&server, (0, 0), 52428800);
        let put = server.mock(|when, then| {
            when.method(PUT)
                .path(format!("/quadrant/uploads/{}", jar_sha512()))
                .query_param("file_name", FILE_NAME)
                .query_param("nsfw", "true")
                .header("content-encoding", "gzip")
                .header("authorization", "Bearer access")
                .is_true(|request| single_gzip_member(request.body_ref()) == Some(jar_bytes()));
            then.status(201).json_body(upload_json(&server));
        });
        let pack = pack_with_jar();

        let outcome = pack.upload(&signed_in(), false).await.unwrap();

        put.assert();
        assert!(matches!(outcome, UploadOutcome::Uploaded { .. }));
        let entry = pack.manifest().mods.remove(0);
        assert_eq!(entry.source, ModSource::Quadrant);
        assert_eq!(entry.id, jar_sha512());
        assert_eq!(entry.sha512, Some(jar_sha512()));
        assert_eq!(entry.download_url, download_url(&server));
        assert_eq!(entry.name, FILE_NAME);
        let unknown = list_unknown_mods(&pack.mc_folder, "alpha", false, false)
            .await
            .unwrap();
        assert!(unknown.files.is_empty());
    }

    #[tokio::test]
    async fn an_expired_token_is_refreshed_and_the_upload_resent_with_its_body() {
        let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        let server = start_server();
        mock_uploads(&server, (0, 0), 52428800);
        let expired = server.mock(|when, then| {
            when.method(PUT).header("authorization", "Bearer access");
            then.status(401).body("Invalid or expired session");
        });
        server.mock(|when, then| {
            when.method(POST).path("/oauth2/token");
            then.status(200).json_body(serde_json::json!({
                "access_token": "new-access",
                "token_type": "Bearer",
                "expires_in": 3600,
                "scope": "profile:read sync:read notifications:read"
            }));
        });
        let retried = server.mock(|when, then| {
            when.method(PUT)
                .header("authorization", "Bearer new-access")
                .is_true(|request| single_gzip_member(request.body_ref()) == Some(jar_bytes()));
            then.status(200).json_body(upload_json(&server));
        });
        let pack = pack_with_jar();

        let outcome = pack.upload(&signed_in(), false).await.unwrap();

        expired.assert();
        retried.assert();
        assert!(matches!(outcome, UploadOutcome::AlreadyOwned { .. }));
        assert_eq!(pack.manifest().mods.len(), 1);
    }

    fn mock_lookup(server: &MockServer, found: bool) -> httpmock::Mock<'_> {
        server.mock(|when, then| {
            when.method(GET)
                .path(format!("/quadrant/uploads/lookup/{}", jar_sha512()))
                .query_param("file_name", FILE_NAME);
            if found {
                then.status(200).json_body(serde_json::json!({
                    "sha512": jar_sha512(),
                    "size": jar_bytes().len(),
                    "owned": false,
                    "download_url": download_url(server),
                }));
            } else {
                then.status(404).body("File not found");
            }
        })
    }

    #[tokio::test]
    async fn over_a_limit_an_existing_copy_is_offered_then_referenced() {
        let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        let server = start_server();
        mock_uploads(&server, (0, 0), 16);
        let put = server.mock(|when, then| {
            when.method(PUT);
            then.status(500);
        });
        mock_lookup(&server, true);
        let pack = pack_with_jar();
        let store = signed_in();

        let offered = pack.upload(&store, false).await.unwrap();
        assert_eq!(
            offered,
            UploadOutcome::ExistingCopyAvailable {
                reason: LimitReason::TooLarge
            }
        );
        assert!(pack.manifest().mods.is_empty());

        let referenced = pack.upload(&store, true).await.unwrap();
        assert_eq!(
            referenced,
            UploadOutcome::ReferencedExisting {
                download_url: download_url(&server)
            }
        );
        put.assert_calls(0);
        let entry = pack.manifest().mods.remove(0);
        assert_eq!(entry.source, ModSource::Quadrant);
        assert_eq!(entry.id, jar_sha512());
    }

    #[tokio::test]
    async fn over_a_limit_without_an_existing_copy_the_upload_is_refused() {
        let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        let server = start_server();
        mock_uploads(&server, (25, 0), 52428800);
        mock_lookup(&server, false);
        let pack = pack_with_jar();

        let outcome = pack.upload(&signed_in(), true).await.unwrap();

        assert_eq!(
            outcome,
            UploadOutcome::Refused {
                reason: LimitReason::FileCount
            }
        );
        assert!(pack.manifest().mods.is_empty());
    }

    #[tokio::test]
    async fn a_limit_the_server_reports_falls_back_to_the_lookup() {
        for (status, body, reason) in [
            (409, "Storage limit reached", LimitReason::Storage),
            (409, "File count limit reached", LimitReason::FileCount),
            (413, "The file is too large", LimitReason::TooLarge),
        ] {
            let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
            let server = start_server();
            mock_uploads(&server, (0, 0), 52428800);
            server.mock(|when, then| {
                when.method(PUT);
                then.status(status).body(body);
            });
            let lookup = mock_lookup(&server, false);
            let pack = pack_with_jar();

            let outcome = pack.upload(&signed_in(), false).await.unwrap();

            lookup.assert();
            assert_eq!(outcome, UploadOutcome::Refused { reason }, "{body}");
        }
    }

    #[tokio::test]
    async fn upload_failures_become_codes_the_ui_translates() {
        for (status, body, key) in [
            (400, "The file is not a jar", "errorUploadRejected"),
            (400, "The upload is not valid gzip", "errorUploadRejected"),
            (400, "Failed to read the upload", "errorNetwork"),
            (
                415,
                "Uploads must be gzip-compressed",
                "errorUploadRejected",
            ),
            (
                403,
                "Mod uploads are not enabled for this account",
                "errorUploadsNotEnabled",
            ),
            (
                403,
                "This file is banned from Quadrant",
                "errorUploadBanned",
            ),
            (
                404,
                "Mod uploads are not available",
                "errorUploadsUnavailable",
            ),
            (
                429,
                "Too many requests. Try again later.",
                "errorRateLimited",
            ),
            (502, "Could not store the file", "errorUploadNotStored"),
            (502, "<html>Bad Gateway</html>", "errorServer"),
            (
                413,
                "<html><head><title>413 Request Entity Too Large</title></head></html>",
                "errorUploadBlockedBySize",
            ),
        ] {
            let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
            let server = start_server();
            mock_uploads(&server, (0, 0), 52428800);
            server.mock(|when, then| {
                when.method(PUT);
                then.status(status).body(body);
            });
            let pack = pack_with_jar();

            let error = pack.upload(&signed_in(), false).await.unwrap_err();

            assert_eq!(crate::error::user_facing(error).to_string(), key, "{body}");
            assert!(pack.manifest().mods.is_empty());
        }
    }

    #[tokio::test]
    async fn listing_uploads_reports_storage_that_is_not_configured() {
        let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        let server = start_server();
        server.mock(|when, then| {
            when.method(GET).path("/quadrant/uploads");
            then.status(404).body("Mod uploads are not available");
        });

        let error = get_mod_uploads(&signed_in(), "test-agent", "id", "secret")
            .await
            .unwrap_err();

        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorUploadsUnavailable"
        );
    }

    #[tokio::test]
    async fn deleting_an_upload_tells_a_missing_upload_from_missing_storage() {
        let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        let server = start_server();
        let deleted = server.mock(|when, then| {
            when.method(DELETE).path("/quadrant/uploads/upload-1");
            then.status(204);
        });
        server.mock(|when, then| {
            when.method(DELETE).path("/quadrant/uploads/gone");
            then.status(404).body("Upload not found");
        });
        let store = signed_in();

        delete_mod_upload(&store, "test-agent", "id", "secret", "upload-1")
            .await
            .unwrap();
        let error = delete_mod_upload(&store, "test-agent", "id", "secret", "gone")
            .await
            .unwrap_err();

        deleted.assert();
        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorNotFound"
        );
    }

    #[tokio::test]
    async fn changing_a_tag_reports_what_the_uploaders_decided() {
        let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        let server = start_server();
        server.mock(|when, then| {
            when.method("PATCH")
                .path("/quadrant/uploads/upload-1")
                .json_body(serde_json::json!({ "nsfw": false }));
            then.status(200).json_body(serde_json::json!({
                "id": "upload-1",
                "sha512": jar_sha512(),
                "size": 3,
                "file_name": "Mine.jar",
                "created_at": "2026-12-18T10:00:00Z",
                "nsfw": false,
                "file_nsfw": true,
                "download_url": download_url(&server),
            }));
        });

        let upload = tag_mod_upload(
            &signed_in(),
            "test-agent",
            "id",
            "secret",
            "upload-1",
            false,
        )
        .await
        .unwrap();

        assert_eq!((upload.nsfw, upload.file_nsfw), (false, Some(true)));
    }

    #[tokio::test]
    async fn own_upload_hashes_are_empty_when_signed_out_or_unreadable() {
        let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        let server = start_server();
        server.mock(|when, then| {
            when.method(GET).path("/quadrant/uploads");
            then.status(502).body("Bad gateway");
        });

        let signed_out =
            own_upload_hashes(&MemorySecretStore::default(), "agent", "id", "secret").await;
        let failed = own_upload_hashes(&signed_in(), "agent", "id", "secret").await;

        assert!(signed_out.is_empty());
        assert!(failed.is_empty());
    }

    #[tokio::test]
    async fn a_jar_already_in_the_manifest_is_not_uploaded_again() {
        let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        let server = start_server();
        mock_uploads(&server, (0, 0), 52428800);
        server.mock(|when, then| {
            when.method(PUT);
            then.status(201).json_body(upload_json(&server));
        });
        let pack = pack_with_jar();
        let store = signed_in();
        pack.upload(&store, false).await.unwrap();

        let error = pack.upload(&store, false).await.unwrap_err();

        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorModAlreadyRegistered"
        );
        assert_eq!(pack.manifest().mods.len(), 1);
    }

    #[tokio::test]
    async fn a_jar_that_changes_during_its_upload_is_not_added() {
        let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        let server = start_server();
        mock_uploads(&server, (0, 0), 52428800);
        let pack = pack_with_jar();
        let jar_path = modpack_path(&pack.mc_folder, "alpha").join(FILE_NAME);
        server.mock(|when, then| {
            when.method(PUT).is_true(move |_| {
                std::fs::write(&jar_path, b"PK\x03\x04edited while uploading").unwrap();
                true
            });
            then.status(201).json_body(upload_json(&server));
        });

        let error = pack.upload(&signed_in(), false).await.unwrap_err();

        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorUploadFileChanged"
        );
        assert!(pack.manifest().mods.is_empty());
    }

    #[tokio::test]
    async fn the_same_bytes_under_another_name_are_not_sent_again() {
        let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        let server = start_server();
        mock_uploads(&server, (0, 0), 52428800);
        let put = server.mock(|when, then| {
            when.method(PUT);
            then.status(201).json_body(upload_json(&server));
        });
        let pack = pack_with_jar();
        let store = signed_in();
        pack.upload(&store, false).await.unwrap();
        std::fs::write(
            modpack_path(&pack.mc_folder, "alpha").join("Copy.jar"),
            jar_bytes(),
        )
        .unwrap();

        let listed = list_unknown_mods(&pack.mc_folder, "alpha", false, false)
            .await
            .unwrap();
        let outcome = pack.upload_named(&store, "Copy.jar", false).await.unwrap();

        let in_pack = UploadBlocker::AlreadyInPack {
            name: FILE_NAME.to_string(),
        };
        assert_eq!(listed.files.len(), 1);
        assert_eq!(listed.files[0].blocker, Some(in_pack));
        assert_eq!(
            outcome,
            UploadOutcome::AlreadyInPack {
                name: FILE_NAME.to_string()
            }
        );
        put.assert_calls(1);
        assert_eq!(pack.manifest().mods.len(), 1);
    }

    #[test]
    fn a_jar_added_from_its_provider_is_in_the_pack_but_another_version_is_not() {
        let added = InstalledMod {
            sha512: Some(jar_sha512()),
            ..InstalledMod::minimal(
                "AANobbMI".to_string(),
                ModSource::Modrinth,
                "https://cdn.modrinth.com/data/AANobbMI/versions/x/sodium-0.6.jar".to_string(),
            )
        };
        let other_version = InstalledMod {
            sha512: Some("f".repeat(128)),
            ..added.clone()
        };

        assert_eq!(
            name_in_pack(&[added], &jar_sha512()).as_deref(),
            Some("sodium-0.6.jar")
        );
        assert_eq!(name_in_pack(&[other_version], &jar_sha512()), None);
    }

    #[tokio::test]
    async fn listed_unknown_jars_name_what_blocks_their_upload() {
        let pack = pack_with_jar();
        let folder = modpack_path(&pack.mc_folder, "alpha");
        std::fs::write(folder.join("readme.jar"), b"not a zip").unwrap();
        std::fs::write(folder.join("NUL.jar"), jar_bytes()).unwrap();

        let mut listed = list_unknown_mods(&pack.mc_folder, "alpha", false, false)
            .await
            .unwrap();
        listed.files.sort_by(|a, b| a.file_name.cmp(&b.file_name));

        let blockers: Vec<_> = listed
            .files
            .iter()
            .map(|file| (file.file_name.as_str(), file.blocker.as_ref()))
            .collect();
        assert_eq!(
            blockers,
            [
                ("My Mod ç.jar", None),
                ("NUL.jar", Some(&UploadBlocker::BadName)),
                ("readme.jar", Some(&UploadBlocker::NotAJar)),
            ]
        );
        assert_eq!(listed.files[0].size, jar_bytes().len() as u64);
        assert_eq!(listed.files[0].sha512, jar_sha512());
        assert!(!listed.provider_check_failed);
        assert!(upload_blocker("CON.jar", true) == Some(UploadBlocker::BadName));
        assert!(upload_blocker("mod.zip", true) == Some(UploadBlocker::BadName));
        assert!(upload_blocker("Mod.JAR", true).is_none());
    }

    #[tokio::test]
    async fn a_file_that_is_not_a_jar_is_listed_as_such_and_never_sent() {
        let _guard = crate::account::ACCOUNT_ENV_TEST_MUTEX.lock().unwrap();
        let server = start_server();
        let any_request = server.mock(|_, then| {
            then.status(500);
        });
        let pack = pack_with_jar();
        let folder = modpack_path(&pack.mc_folder, "alpha");
        let real = jar_bytes();
        let mut signature_only = b"PK\x03\x04".to_vec();
        signature_only.extend([b'q'; 4096]);
        let not_jars = [
            ("Unmarked.jar", zip_with(&["readme.txt"])),
            ("Truncated.jar", real[..real.len() - 30].to_vec()),
            ("Signature.jar", signature_only),
        ];
        for (name, bytes) in &not_jars {
            std::fs::write(folder.join(name), bytes).unwrap();
        }

        let listed = list_unknown_mods(&pack.mc_folder, "alpha", false, false)
            .await
            .unwrap();
        for (name, _) in &not_jars {
            let file = listed
                .files
                .iter()
                .find(|file| file.file_name == *name)
                .unwrap();
            assert_eq!(file.blocker, Some(UploadBlocker::NotAJar), "{name}");
            let error = pack
                .upload_named(&signed_in(), name, false)
                .await
                .unwrap_err();
            assert_eq!(
                crate::error::user_facing(error).to_string(),
                "errorUploadRejected",
                "{name}"
            );
        }
        let real_jar = listed.files.iter().find(|file| file.file_name == FILE_NAME);
        assert_eq!(real_jar.unwrap().blocker, None);
        any_request.assert_calls(0);
    }

    #[test]
    fn a_name_ending_inside_a_character_is_not_uploadable() {
        assert!(!is_uploadable_name("a€€"));
        assert!(!is_uploadable_name("€.jar€"));
        assert!(is_uploadable_name("€.jar"));
        assert!(is_uploadable_name(".jar"));
        assert!(!is_uploadable_name("jar"));
    }
}
