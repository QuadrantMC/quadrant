//! Synced modpack and collaboration APIs.

use std::{borrow::Borrow, cmp::Reverse};

use anyhow::Context as _;
use chrono::{DateTime, Utc};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::client::{AccountClient, json, refusal};
use crate::{
    Result,
    error::ErrorCode,
    models::{
        InstalledMod, InstalledModpack, LocalModpack, ModLoader, pack_matches, quadrant_version,
    },
    ports::SecretStore,
};

/// Body the backend answers a sync conflict with when the submitted modpack is
/// older than the stored one.
const CLOUD_SYNC_NEWER_BODY: &str = "Cloud sync is newer";

/// Owner information for a synced modpack.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ModpackOwner {
    /// Owner username.
    pub username: String,
    /// Whether the owner has admin rights on the synced modpack.
    pub admin: bool,
}

/// Cloud-backed modpack metadata returned by Quadrant Sync.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SyncedModpack {
    /// Human-readable modpack name.
    pub name: String,
    /// Target Minecraft version.
    pub minecraft_version: String,
    /// Target mod loader.
    pub mod_loader: ModLoader,
    /// The mod list as JSON, which [`Self::to_installed`] reads.
    pub mods: String,
    /// Owners and collaborators of the modpack.
    pub owners: Vec<ModpackOwner>,
    /// Last sync time as the backend stores it; [`Self::synced_at`] reads it.
    pub last_synced: i64,
    /// Stable cloud modpack identifier.
    pub modpack_id: String,
}

/// Which cloud modpack a local one is a copy of, and as of when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudLink {
    pub modpack_id: String,
    pub synced_at: DateTime<Utc>,
}

/// Sync times up to this are in seconds, and later ones in milliseconds.
const SECONDS_CUTOFF: i64 = 170_406_720_000;

impl SyncedModpack {
    /// When the cloud copy was last synced. The backend answers in seconds,
    /// but some old records hold milliseconds.
    pub fn synced_at(&self) -> DateTime<Utc> {
        let time = if self.last_synced <= SECONDS_CUTOFF {
            DateTime::from_timestamp(self.last_synced, 0)
        } else {
            DateTime::from_timestamp_millis(self.last_synced)
        };
        time.unwrap_or_default()
    }

    pub fn link(&self) -> CloudLink {
        CloudLink {
            modpack_id: self.modpack_id.clone(),
            synced_at: self.synced_at(),
        }
    }

    /// Whether a search of the list for `query` finds the pack.
    pub fn matches(&self, query: &str) -> bool {
        pack_matches(query, &self.name, &self.minecraft_version, self.mod_loader)
    }

    /// The manifest this record describes, for a pack named `name` on disk.
    ///
    /// Any member can write the mod list, and a newer Quadrant may put entries
    /// in it this one doesn't know. A list that doesn't parse fails with
    /// [`ErrorCode::UnreadableCloudModpack`], since installing it as an empty
    /// one would delete the mods of the local copy.
    pub fn to_installed(&self, name: &str) -> Result<InstalledModpack> {
        let mods: Vec<InstalledMod> =
            serde_json::from_str(&self.mods).context(ErrorCode::UnreadableCloudModpack)?;
        Ok(InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: quadrant_version(),
            name: name.to_string(),
            version: self.minecraft_version.clone(),
            mod_loader: self.mod_loader,
            mods,
        })
    }
}

/// A modpack wherever it is: on this computer, in Quadrant Sync, or in both
/// when one is a copy of the other. [`pair_modpacks`] tells which. `L` and `C`
/// are what the caller keeps its local and its cloud modpacks in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Modpack<L, C> {
    Local(L),
    Cloud(C),
    Both(L, C),
}

impl<L: Borrow<LocalModpack>, C: Borrow<SyncedModpack>> Modpack<L, C> {
    /// Whether a search of the list for `query` finds the modpack, by its
    /// local or its cloud name.
    pub fn matches(&self, query: &str) -> bool {
        match self {
            Self::Local(local) => local.borrow().matches(query),
            Self::Cloud(cloud) => cloud.borrow().matches(query),
            Self::Both(local, cloud) => {
                local.borrow().matches(query) || cloud.borrow().matches(query)
            }
        }
    }
}

/// Pairs local modpacks with their cloud copies: by the id a local one
/// records, or by name for one that records none, unless another local one is
/// linked to that cloud copy. The cloud copies without a local one follow,
/// the most recently synced first.
///
/// Automatic updates don't use this. They reach only a pack that records the
/// cloud copy's id, never one that shares its name.
pub fn pair_modpacks<L: Borrow<LocalModpack>, C: Borrow<SyncedModpack>>(
    locals: impl IntoIterator<Item = L>,
    cloud: impl IntoIterator<Item = C>,
) -> Vec<Modpack<L, C>> {
    let locals: Vec<L> = locals.into_iter().collect();
    let mut cloud: Vec<C> = cloud.into_iter().collect();
    let linked: Vec<_> = locals
        .iter()
        .filter_map(|local| local.borrow().modpack_id.as_deref())
        .collect();
    let copies: Vec<_> = locals
        .iter()
        .map(|local| {
            let local = local.borrow();
            let copy = cloud.iter().position(|cloud| {
                let cloud = cloud.borrow();
                let id = cloud.modpack_id.as_str();
                match &local.modpack_id {
                    Some(linked) => linked == id,
                    None => local.name == cloud.name && !linked.contains(&id),
                }
            });
            copy.map(|copy| cloud.remove(copy))
        })
        .collect();
    cloud.sort_by_key(|cloud| Reverse(cloud.borrow().synced_at()));
    locals
        .into_iter()
        .zip(copies)
        .map(|(local, copy)| match copy {
            Some(cloud) => Modpack::Both(local, cloud),
            None => Modpack::Local(local),
        })
        .chain(cloud.into_iter().map(Modpack::Cloud))
        .collect()
}

/// What the backend recorded for a submitted modpack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncSubmission {
    /// Cloud modpack identifier the submission is stored under, when known.
    pub modpack_id: Option<String>,
    /// Sync time the backend recorded, in seconds since the Unix epoch.
    pub last_synced: i64,
}

impl<S: SecretStore> AccountClient<S> {
    /// The synced modpacks this account is a member of, or only the one with
    /// `modpack_id` if it is.
    pub async fn get_synced_modpacks(
        &self,
        show_owners: bool,
        modpack_id: Option<&str>,
    ) -> Result<Vec<SyncedModpack>> {
        log::debug!(
            "Fetching synced modpacks (show_owners={show_owners}, modpack_id={modpack_id:?})"
        );
        let show_owners = show_owners.to_string();
        let mut query = vec![("show_owners", show_owners.as_str())];
        query.extend(modpack_id.map(|modpack_id| ("modpack_id", modpack_id)));
        json(
            self.send(Method::GET, "quadrant/sync/get", |request| {
                request.query(&query)
            })
            .await?,
        )
        .await
    }

    /// Removes a member from a synced modpack.
    pub async fn kick_member(&self, modpack_id: &str, username: &str) -> Result<()> {
        log::info!("Kicking member {username} from modpack {modpack_id}");
        self.send_json(
            Method::DELETE,
            "quadrant/sync/kick",
            &json!({ "modpack_id": modpack_id, "username": username }),
        )
        .await
    }

    /// Invites a user to a synced modpack.
    pub async fn invite_member(&self, modpack_id: &str, username: &str, admin: bool) -> Result<()> {
        log::info!("Inviting member {username} to modpack {modpack_id} (admin={admin})");
        self.send_json(
            Method::POST,
            "quadrant/sync/invite",
            &json!({ "modpack_id": modpack_id, "username": username, "admin": admin }),
        )
        .await
    }

    /// Permanently deletes a synced modpack from the cloud.
    pub async fn delete_synced_modpack(&self, modpack_id: &str) -> Result<()> {
        log::info!("Deleting synced modpack {modpack_id}");
        self.send_json(
            Method::DELETE,
            "quadrant/sync/delete",
            &json!({ "modpack_id": modpack_id }),
        )
        .await
    }

    /// Accepts or declines an invitation to a synced modpack.
    pub async fn answer_invite(&self, modpack_id: &str, answer: bool) -> Result<()> {
        log::info!("Answering invite for modpack {modpack_id}: accepted={answer}");
        self.send_json(
            Method::POST,
            "quadrant/sync/respond",
            &json!({ "modpack_id": modpack_id, "accept": answer }),
        )
        .await
    }

    /// Uploads a local modpack to Quadrant Sync and returns what the backend
    /// recorded.
    ///
    /// The submitted `last_synced` is the pack's stored sync time, not the current
    /// clock: the backend compares it against the cloud copy to detect a conflict.
    pub async fn sync_modpack(
        &self,
        modpack: &LocalModpack,
        overwrite: bool,
        connection_id: &str,
    ) -> Result<SyncSubmission> {
        log::info!(
            "Syncing modpack \"{}\" (overwrite={overwrite})",
            modpack.name
        );
        let mut body = json!({
            "name": modpack.name,
            "mc_version": modpack.version,
            "mod_loader": modpack.mod_loader.to_string(),
            "overwrite": overwrite,
            "mods": serde_json::to_string(&modpack.mods)?,
            "last_synced": modpack.last_synced / 1000,
        });
        if let Some(modpack_id) = &modpack.modpack_id {
            body["modpack_id"] = json!(modpack_id);
        }
        let path = "quadrant/sync/submit";
        let response = self
            .send(Method::POST, path, |request| {
                request
                    .json(&body)
                    .header("X-Quadrant-Connection-Id", connection_id)
            })
            .await?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await?;
            return Err(if body.trim() == CLOUD_SYNC_NEWER_BODY {
                ErrorCode::CloudSyncNewer.into()
            } else {
                refusal(path, status, &body)
            });
        }

        // The submission succeeded even if a server answers without the stored
        // modpack; falling back keeps that sync from being reported as a failure.
        Ok(match response.json::<SyncedModpack>().await {
            Ok(synced) => SyncSubmission {
                modpack_id: Some(synced.modpack_id),
                last_synced: synced.last_synced,
            },
            Err(error) => {
                log::warn!("Sync submit response was not a synced modpack: {error}");
                SyncSubmission {
                    modpack_id: modpack.modpack_id.clone(),
                    last_synced: Utc::now().timestamp(),
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        account::client::testing::{Api, MemorySecrets, client},
        error::{is_cloud_sync_conflict, user_facing},
        models::ModSource,
    };
    use httpmock::Method::{GET, POST};

    fn local_modpack() -> LocalModpack {
        LocalModpack {
            name: "Better Create".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: vec![InstalledMod::minimal(
                "abc".to_string(),
                ModSource::Modrinth,
                "https://example.com/mod.jar".to_string(),
            )],
            unknown_mods: false,
            is_applied: false,
            last_synced: 0,
            modpack_id: Some("modpack-1".to_string()),
            manifest_error: None,
        }
    }

    /// The 200 body the backend answers a submit with: the modpack as stored.
    fn synced_modpack_body(modpack_id: &str, last_synced: i64) -> serde_json::Value {
        json!({
            "name": "Better Create",
            "minecraft_version": "1.20.1",
            "mod_loader": "Fabric",
            "mods": "[]",
            "owners": [],
            "last_synced": last_synced,
            "modpack_id": modpack_id,
        })
    }

    async fn submit(modpack: LocalModpack) -> Result<SyncSubmission> {
        client(&MemorySecrets::signed_in())
            .sync_modpack(&modpack, false, "connection")
            .await
    }

    #[tokio::test]
    async fn sync_modpack_sends_quadrant_connection_header_when_present() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(POST)
                .path("/quadrant/sync/submit")
                .header("authorization", "Bearer access")
                .header("x-quadrant-connection-id", "client-connection-123");
            then.status(200).body("ok");
        });

        client(&MemorySecrets::signed_in())
            .sync_modpack(&local_modpack(), true, "client-connection-123")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn sync_modpack_refreshes_token_on_unauthorized_and_retries() {
        let server = Api::start();

        // First attempt with the stale token is rejected.
        let _unauthorized = server.mock(|when, then| {
            when.method(POST)
                .path("/quadrant/sync/submit")
                .header("authorization", "Bearer access");
            then.status(401).body("token expired");
        });
        // The refresh exchange mints a new access token.
        let _refresh = server.mock(|when, then| {
            when.method(POST).path("/oauth2/token");
            then.status(200).json_body_obj(&serde_json::json!({
                "access_token": "fresh-token",
                "token_type": "Bearer",
                "expires_in": 3600,
                "refresh_token": "fresh-refresh",
                "scope": "profile:read sync:read notifications:read"
            }));
        });
        // The retry with the refreshed token succeeds.
        let _retry = server.mock(|when, then| {
            when.method(POST)
                .path("/quadrant/sync/submit")
                .header("authorization", "Bearer fresh-token");
            then.status(200).body("ok");
        });

        let secrets = MemorySecrets::signed_in();
        client(&secrets)
            .sync_modpack(&local_modpack(), true, "connection")
            .await
            .unwrap();

        // The refreshed token was persisted for subsequent requests.
        assert_eq!(secrets.get("accountToken").as_deref(), Some("fresh-token"));
    }

    #[tokio::test]
    async fn sync_modpack_surfaces_auth_failure_body() {
        let server = Api::start();

        // 403 (not 401) so the response body surfaces directly without the
        // account token refresh path kicking in.
        let _mock = server.mock(|when, then| {
            when.method(POST)
                .path("/quadrant/sync/submit")
                .header("authorization", "Bearer access");
            then.status(403)
                .header("content-type", "text/plain")
                .body("invalid token");
        });

        let error = client(&MemorySecrets::signed_in())
            .sync_modpack(&local_modpack(), false, "connection")
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "invalid token");
    }

    #[tokio::test]
    async fn sync_modpack_submits_the_stored_sync_time_and_a_compact_mod_list() {
        let server = Api::start();

        let mut modpack = local_modpack();
        modpack.last_synced = 1_700_000_000_000;
        let mods = serde_json::to_string(&modpack.mods).unwrap();
        assert!(!mods.contains('\n'), "mod list must be compact JSON");

        // An exact body match: the backend compares the submitted seconds
        // against its own copy, and a pretty mod list would not match either.
        let request = server.mock(|when, then| {
            when.method(POST)
                .path("/quadrant/sync/submit")
                .json_body(json!({
                    "name": "Better Create",
                    "mc_version": "1.20.1",
                    "mod_loader": "Fabric",
                    "overwrite": false,
                    "mods": mods,
                    "last_synced": 1_700_000_000_i64,
                    "modpack_id": "modpack-1",
                }));
            then.status(200)
                .json_body(synced_modpack_body("modpack-1", 1_700_000_500));
        });

        let submission = submit(modpack).await;
        request.assert();
        submission.unwrap();
    }

    #[tokio::test]
    async fn sync_modpack_omits_modpack_id_when_the_pack_has_none() {
        let server = Api::start();

        let mut modpack = local_modpack();
        modpack.modpack_id = None;
        let mods = serde_json::to_string(&modpack.mods).unwrap();

        let request = server.mock(|when, then| {
            when.method(POST)
                .path("/quadrant/sync/submit")
                .json_body(json!({
                    "name": "Better Create",
                    "mc_version": "1.20.1",
                    "mod_loader": "Fabric",
                    "overwrite": false,
                    "mods": mods,
                    "last_synced": 0_i64,
                }));
            then.status(200)
                .json_body(synced_modpack_body("assigned-by-server", 42));
        });

        let submission = submit(modpack).await;
        request.assert();
        assert_eq!(
            submission.unwrap(),
            SyncSubmission {
                modpack_id: Some("assigned-by-server".to_string()),
                last_synced: 42,
            }
        );
    }

    #[tokio::test]
    async fn sync_modpack_reports_what_the_server_recorded() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(POST).path("/quadrant/sync/submit");
            then.status(200)
                .json_body(synced_modpack_body("cloud-9", 1_800_000_000));
        });

        // The server's id and clock win over the local pack's.
        assert_eq!(
            submit(local_modpack()).await.unwrap(),
            SyncSubmission {
                modpack_id: Some("cloud-9".to_string()),
                last_synced: 1_800_000_000,
            }
        );
    }

    #[tokio::test]
    async fn sync_modpack_falls_back_to_the_local_id_when_the_body_is_not_a_modpack() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(POST).path("/quadrant/sync/submit");
            then.status(200).body("ok");
        });

        let submission = submit(local_modpack()).await.unwrap();
        assert_eq!(submission.modpack_id.as_deref(), Some("modpack-1"));
        assert!(submission.last_synced > 0);
    }

    fn cloud_copy(mods: &str) -> SyncedModpack {
        SyncedModpack {
            name: "Cloud".to_string(),
            minecraft_version: "1.21.1".to_string(),
            mod_loader: ModLoader::Forge,
            mods: mods.to_string(),
            owners: Vec::new(),
            last_synced: 1_762_000_000,
            modpack_id: "modpack-7".to_string(),
        }
    }

    #[test]
    fn a_cloud_copy_installs_under_its_local_name() {
        let modpack = cloud_copy(
            r#"[{"id":"jei","source":"ModSource.modRinth","downloadUrl":"https://x/jei.jar"}]"#,
        )
        .to_installed("Local")
        .unwrap();
        assert_eq!(modpack.name, "Local");
        assert_eq!(modpack.version, "1.21.1");
        assert_eq!(modpack.mod_loader, ModLoader::Forge);
        assert_eq!(modpack.mods.len(), 1);
        assert_eq!(modpack.mods[0].id, "jei");
        assert!(cloud_copy("[]").to_installed("Local").is_ok());
    }

    #[test]
    fn a_cloud_copy_that_cant_be_read_is_not_an_empty_modpack() {
        for mods in [
            "",
            "null",
            "{}",
            r#"[
                {"id":"jei","source":"ModSource.modRinth","downloadUrl":"https://x/jei.jar"},
                {"id":"new","source":"ModSource.future","downloadUrl":"https://x/new.jar"}
            ]"#,
        ] {
            let error = cloud_copy(mods).to_installed("Local").unwrap_err();
            assert_eq!(
                user_facing(error).to_string(),
                "errorUnreadableCloudModpack",
                "{mods}"
            );
        }
    }

    #[tokio::test]
    async fn sync_modpack_classifies_a_cloud_sync_conflict() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(POST).path("/quadrant/sync/submit");
            then.status(400)
                .header("content-type", "text/plain")
                .body("Cloud sync is newer");
        });

        let error = submit(local_modpack()).await.unwrap_err();
        assert!(is_cloud_sync_conflict(&error));
        assert_eq!(error.to_string(), "errorCloudSyncNewer");
    }

    #[tokio::test]
    async fn sync_modpack_leaves_other_rejections_unclassified() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(POST).path("/quadrant/sync/submit");
            then.status(400)
                .header("content-type", "text/plain")
                .body("modpack name is too long");
        });

        let error = submit(local_modpack()).await.unwrap_err();
        assert!(!is_cloud_sync_conflict(&error));
        assert_eq!(error.to_string(), "modpack name is too long");
    }

    #[tokio::test]
    async fn get_synced_modpacks_surfaces_a_failure_body() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(GET).path("/quadrant/sync/get");
            then.status(403)
                .header("content-type", "text/plain")
                .body("invalid token");
        });

        let error = client(&MemorySecrets::signed_in())
            .get_synced_modpacks(true, None)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "invalid token");
    }

    #[tokio::test]
    async fn get_synced_modpacks_errors_on_malformed_payload() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(GET)
                .path("/quadrant/sync/get")
                .query_param("show_owners", "true")
                .header("authorization", "Bearer access");
            then.status(200)
                .header("content-type", "application/json")
                .body(r#"{"unexpected":"shape"}"#);
        });

        client(&MemorySecrets::signed_in())
            .get_synced_modpacks(true, None)
            .await
            .unwrap_err();
    }

    fn local(name: &str, id: Option<&str>) -> LocalModpack {
        LocalModpack {
            name: name.to_string(),
            modpack_id: id.map(str::to_string),
            ..local_modpack()
        }
    }

    fn cloud(name: &str, id: &str, last_synced: i64) -> SyncedModpack {
        SyncedModpack {
            name: name.to_string(),
            minecraft_version: "1.21.1".to_string(),
            mod_loader: ModLoader::Forge,
            mods: "[]".to_string(),
            owners: Vec::new(),
            last_synced,
            modpack_id: id.to_string(),
        }
    }

    fn paired(locals: &[LocalModpack], synced: &[SyncedModpack]) -> Vec<String> {
        pair_modpacks(locals, synced)
            .into_iter()
            .map(|pack| match pack {
                Modpack::Local(local) => local.name.clone(),
                Modpack::Cloud(cloud) => format!("cloud:{}", cloud.modpack_id),
                Modpack::Both(local, cloud) => format!("{}+{}", local.name, cloud.modpack_id),
            })
            .collect()
    }

    #[test]
    fn modpacks_pair_by_id_then_by_name_and_the_rest_follow_newest_first() {
        let locals = [
            local("Two", None),
            local("Renamed", Some("one")),
            local("Lonely", None),
        ];
        let synced = [
            cloud("One", "one", 1_700_000_010),
            cloud("Two", "two", 1_700_000_020),
            cloud("Old", "old", 1_600_000_000_000),
            cloud("New", "new", 1_700_000_050),
        ];
        assert_eq!(
            paired(&locals, &synced),
            ["Two+two", "Renamed+one", "Lonely", "cloud:new", "cloud:old"]
        );
    }

    #[test]
    fn a_name_never_pairs_what_an_id_already_pairs() {
        let elsewhere = [local("Pack", Some("id-9"))];
        assert_eq!(
            paired(&elsewhere, &[cloud("Pack", "id-1", 1)]),
            ["Pack", "cloud:id-1"]
        );

        let locals = [local("Pack", None), local("Renamed", Some("id-1"))];
        let synced = [
            cloud("Pack", "id-1", 1),
            cloud("Pack", "id-2", 1),
            cloud("Pack", "id-3", 1),
        ];
        assert_eq!(
            paired(&locals, &synced),
            ["Pack+id-2", "Renamed+id-1", "cloud:id-3"]
        );
    }

    #[test]
    fn a_modpack_is_found_by_its_local_and_its_cloud_name() {
        let packs = pair_modpacks(
            [local("Renamed", Some("one"))],
            [cloud("Original", "one", 10)],
        );
        for query in ["renamed", " ORIG ", "fabric", "forge", "1.21", ""] {
            assert!(packs[0].matches(query), "{query:?}");
        }
        assert!(!packs[0].matches("nothing"));
    }

    #[test]
    fn a_sync_time_reads_the_same_in_seconds_and_milliseconds() {
        let seconds = cloud("Pack", "one", 1_700_000_000).link();
        assert_eq!(seconds, cloud("Pack", "one", 1_700_000_000_000).link());
        assert_eq!(seconds.synced_at.timestamp(), 1_700_000_000);
    }
}
