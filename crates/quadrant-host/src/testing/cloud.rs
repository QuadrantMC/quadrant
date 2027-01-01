//! A signed-in host against a stand-in for the Quadrant API and Modrinth. The
//! mod cache is in a temp dir.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use httpmock::{
    HttpMockResponse,
    Method::{GET, POST},
    MockServer,
};
use quadrant_core::{
    account::quadrant_sync::SyncedModpack,
    cache,
    install::{FileChoice, ProjectRef},
    models::{InstalledMod, ModLoader, ModType, Notification, UniversalModFile},
    providers::Provider,
    settings,
};
use serde_json::{Value, json};

use super::{CLOUD_PACK, Folders, PACK, SYNCED_AT, named_mod, notification};
use crate::QuadrantHost;

/// Points the process at an API until dropped. The address is process-wide,
/// so one test at a time holds it.
pub(crate) struct ApiBase {
    _lock: MutexGuard<'static, ()>,
}

impl ApiBase {
    pub(crate) fn set(url: &str) -> Self {
        let api = Self::wait();
        api.point_to(url);
        api
    }

    /// Waits for the address without changing it yet. httpmock has only so
    /// many servers and waits for one to come back, so a test starts its server
    /// after this: those that wait here with one would leave none for the
    /// second server of the test they wait for.
    fn wait() -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        Self {
            _lock: LOCK.lock().unwrap_or_else(PoisonError::into_inner),
        }
    }

    fn point_to(&self, url: &str) {
        unsafe { std::env::set_var("QUADRANT_API_BASE_URL", url) };
    }
}

impl Drop for ApiBase {
    fn drop(&mut self) {
        unsafe { std::env::remove_var("QUADRANT_API_BASE_URL") };
    }
}

pub(crate) struct Fixture {
    pub(crate) host: QuadrantHost,
    pub(crate) folders: Folders,
    /// The ids of the packs this account reaches in the cloud, or `None`
    /// while the API is down.
    pub(crate) cloud: Arc<Mutex<Option<Vec<&'static str>>>>,
    pub(crate) server: MockServer,
    _api: ApiBase,
}

impl Fixture {
    /// A signed-in host that syncs automatically, with one synced pack.
    pub(crate) fn new() -> Self {
        let api = ApiBase::wait();
        let server = MockServer::start();
        api.point_to(&server.base_url());
        let folders = Folders::new();
        unsafe {
            std::env::set_var("QUADRANT_TEST_MODRINTH_API_BASE", server.base_url());
            std::env::set_var("QUADRANT_TEST_CACHE_DIR", folders.path().join("cache"));
        }
        folders.set(&settings::AUTO_QUADRANT_SYNC, true);
        folders.sign_in();
        folders.write_pack(&[named_mod("kept")]);
        folders.link(Some(CLOUD_PACK));
        let fixture = Self {
            host: folders.host(),
            folders,
            cloud: Arc::new(Mutex::new(Some(vec![CLOUD_PACK]))),
            server,
            _api: api,
        };
        fixture.serve_cloud();
        fixture
    }

    pub(crate) fn serve_cloud(&self) {
        let cloud = self.cloud.clone();
        self.server.mock(|when, then| {
            when.method(GET).path("/quadrant/sync/get");
            then.respond_with(move |request| {
                let Some(reachable) = cloud.lock().unwrap().clone() else {
                    return HttpMockResponse::builder().status(503).build();
                };
                let asked = request.query_params();
                let is_asked = |id: &str| {
                    let mut named = asked.iter().filter(|(name, _)| name == "modpack_id");
                    named.all(|(_, asked)| asked == id)
                };
                let packs: Vec<_> = reachable
                    .into_iter()
                    .filter(|id| is_asked(id))
                    .map(|id| SyncedModpack {
                        name: PACK.to_string(),
                        minecraft_version: "1.21.1".to_string(),
                        mod_loader: ModLoader::Fabric,
                        mods: "[]".to_string(),
                        owners: Vec::new(),
                        last_synced: SYNCED_AT,
                        modpack_id: id.to_string(),
                    })
                    .collect();
                HttpMockResponse::builder()
                    .status(200)
                    .body(serde_json::to_string(&packs).unwrap())
                    .build()
            });
        });
    }

    /// Takes pushes the way the API does, refusing one made from an older
    /// copy than the last.
    pub(crate) fn accept_pushes(&self) -> Pushes {
        let pushes = Pushes::default();
        let received = pushes.clone();
        let stored = Mutex::new(SYNCED_AT);
        self.server.mock(|when, then| {
            when.method(POST).path("/quadrant/sync/submit");
            then.respond_with(move |request| {
                let push: Value = serde_json::from_slice(request.body_ref()).unwrap();
                let mut stored = stored.lock().unwrap();
                if push["last_synced"].as_i64().unwrap() < *stored {
                    *received.refused.lock().unwrap() += 1;
                    return HttpMockResponse::builder()
                        .status(409)
                        .body("Cloud sync is newer")
                        .build();
                }
                *stored += 60;
                let answer = SyncedModpack {
                    name: push["name"].as_str().unwrap().to_string(),
                    minecraft_version: push["mc_version"].as_str().unwrap().to_string(),
                    mod_loader: ModLoader::Fabric,
                    mods: push["mods"].as_str().unwrap().to_string(),
                    owners: Vec::new(),
                    last_synced: *stored,
                    modpack_id: push["modpack_id"].as_str().unwrap_or("created").to_string(),
                };
                received.accepted.lock().unwrap().push(push);
                // Leaves time for a change between a push and its answer.
                std::thread::sleep(Duration::from_millis(50));
                HttpMockResponse::builder()
                    .status(200)
                    .body(serde_json::to_string(&answer).unwrap())
                    .build()
            });
        });
        pushes
    }

    /// Serves the one notification of the account an access token is for.
    pub(crate) fn serve_notification(&self, token: &str, id: &str) {
        let notification = Notification {
            user_id: token.to_string(),
            ..notification(id)
        };
        self.serve_history(token, &notification);
    }

    /// Serves it to whoever's cursor is before it, by its time and then its id.
    pub(crate) fn serve_history(&self, token: &str, notification: &Notification) {
        let notification = notification.clone();
        self.server.mock(|when, then| {
            when.method(GET)
                .path("/account/notifications/get")
                .header("authorization", format!("Bearer {token}"));
            then.respond_with(move |request| {
                let asked: HashMap<_, _> = request.query_params().into_iter().collect();
                let seen = (asked.get("since"), asked.get("after_id"));
                let here = (
                    Some(&notification.created_at),
                    Some(&notification.notification_id),
                );
                let page = json!({
                    "notifications": if here > seen { vec![&notification] } else { Vec::new() },
                    "has_more": false,
                    "next_since": null,
                    "next_after_id": null,
                });
                HttpMockResponse::builder()
                    .status(200)
                    .body(page.to_string())
                    .build()
            });
        });
    }

    /// Serves the account an access token is for, with these features until the
    /// mock is deleted.
    #[cfg(feature = "launcher")]
    pub(crate) fn serve_account(&self, token: &str, features: &[&str]) -> httpmock::Mock<'_> {
        self.server.mock(|when, then| {
            when.method(GET)
                .path("/account/info/get")
                .header("authorization", format!("Bearer {token}"));
            then.status(200)
                .json_body(Self::account_info(token, features));
        })
    }

    /// Serves what everybody has to whoever asks without a sign-in, until the
    /// mock is deleted.
    #[cfg(feature = "launcher")]
    pub(crate) fn serve_features_of_all(&self, features: &[&str]) -> httpmock::Mock<'_> {
        self.server.mock(|when, then| {
            when.method(GET)
                .path("/features")
                .header_missing("authorization");
            then.status(200).json_body(json!({ "features": features }));
        })
    }

    #[cfg(feature = "launcher")]
    pub(crate) fn account_info(id: &str, features: &[&str]) -> Value {
        json!({
            "id": id, "name": "Me", "login": "me", "email": "",
            "quadrant_sync_limit": 3, "quadrant_share_limit": 5,
            "features": features,
        })
    }

    pub(crate) fn accept_sign_in(&self, access_token: &str) {
        self.accept_sign_in_with("", access_token);
    }

    /// As [`Self::accept_sign_in`], for a request whose form has `field`.
    pub(crate) fn accept_sign_in_with(&self, field: &str, access_token: &str) {
        self.server.mock(|when, then| {
            when.method(POST).path("/oauth2/token").body_includes(field);
            then.status(200).json_body(json!({
                "access_token": access_token,
                "refresh_token": "second-refresh",
                "token_type": "Bearer",
                "expires_in": 3600,
                "scope": "profile:read sync:read notifications:read",
            }));
        });
    }

    /// Puts a mod's file in the cache, so installing it downloads nothing.
    pub(crate) async fn cached_file(&self, id: &str) -> UniversalModFile {
        let bytes = format!("jar of {id}").into_bytes();
        let sha1 = cache::file_hash(&bytes);
        let file_name = format!("{id}.jar");
        cache::add_cache_index(file_name.clone(), &bytes, sha1.clone())
            .await
            .unwrap();
        UniversalModFile {
            id: None,
            download_url: format!("https://cdn.modrinth.com/data/{id}/versions/1/{file_name}"),
            file_name,
            sha1,
            sha512: None,
            size: bytes.len() as u64,
        }
    }

    pub(crate) async fn install_file(&self, id: &str, mod_type: ModType) {
        let file = self.cached_file(id).await;
        self.host
            .install(
                &ProjectRef {
                    provider: Provider::Modrinth,
                    id: id.to_string(),
                },
                FileChoice::Resolved(file),
                mod_type,
                Some(PACK),
                None,
            )
            .await
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        unsafe {
            std::env::remove_var("QUADRANT_TEST_MODRINTH_API_BASE");
            std::env::remove_var("QUADRANT_TEST_CACHE_DIR");
        }
    }
}

/// The pushes a server took and how many it refused.
#[derive(Clone, Default)]
pub(crate) struct Pushes {
    pub(crate) accepted: Arc<Mutex<Vec<Value>>>,
    pub(crate) refused: Arc<Mutex<usize>>,
}

impl Pushes {
    pub(crate) fn count(&self) -> usize {
        self.accepted.lock().unwrap().len() + *self.refused.lock().unwrap()
    }

    pub(crate) fn last(&self) -> Value {
        self.accepted.lock().unwrap().last().cloned().unwrap()
    }

    /// The ids of the mods in the last push, sorted.
    pub(crate) fn last_mods(&self) -> Vec<String> {
        let mods: Vec<InstalledMod> =
            serde_json::from_str(self.last()["mods"].as_str().unwrap()).unwrap();
        let mut ids: Vec<_> = mods.into_iter().map(|installed| installed.id).collect();
        ids.sort();
        ids
    }
}
