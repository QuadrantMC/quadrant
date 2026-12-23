//! What a signed-in host does, against a stand-in for the Quadrant API and
//! Modrinth. The keyring is in memory and the mod cache in a temp dir.

use std::{
    fs,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, Once, PoisonError},
    time::Duration,
};

use httpmock::{
    HttpMockResponse,
    Method::{DELETE, GET, POST, PUT},
    MockServer,
};
use quadrant_core::{
    account::{
        id::NotificationCursor, mod_uploads::UploadOutcome, quadrant_settings_sync::SettingsPull,
        quadrant_sync::SyncedModpack,
    },
    events::HostEvent,
    mc_mod::{ModType, UniversalModFile, cache},
    models::{InstalledMod, InstalledModpack, LocalModpack, ModLoader, ModSource, modpack_path},
    ports::SecretStore,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::{KeyringSecretStore, QuadrantHost, QuadrantHostOptions};

const PACK: &str = "pack";
/// When the seeded pack was last synced, in seconds.
const SYNCED_AT: i64 = 1_762_000_000;

/// Points the process at an API until dropped. The address is process-wide,
/// so one test at a time holds it.
pub(crate) struct ApiBase {
    _lock: MutexGuard<'static, ()>,
}

impl ApiBase {
    pub(crate) fn set(url: &str) -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        let lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        unsafe { std::env::set_var("QUADRANT_API_BASE_URL", url) };
        Self { _lock: lock }
    }
}

impl Drop for ApiBase {
    fn drop(&mut self) {
        unsafe { std::env::remove_var("QUADRANT_API_BASE_URL") };
    }
}

pub(crate) struct Fixture {
    pub(crate) host: QuadrantHost,
    mc_folder: PathBuf,
    /// The ids of the packs this account reaches in the cloud, or `None`
    /// while the API is down.
    cloud: Arc<Mutex<Option<Vec<&'static str>>>>,
    server: MockServer,
    _dir: tempfile::TempDir,
    _api: ApiBase,
}

impl Fixture {
    /// A signed-in host that syncs automatically, with one synced pack.
    pub(crate) fn new() -> Self {
        static MEMORY_KEYRING: Once = Once::new();
        MEMORY_KEYRING.call_once(|| {
            keyring_core::set_default_store(keyring_core::mock::Store::new().unwrap());
            *crate::KEYRING_STORE_READY.lock().unwrap() = true;
        });
        let server = MockServer::start();
        let api = ApiBase::set(&server.base_url());
        let dir = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("QUADRANT_TEST_MODRINTH_API_BASE", server.base_url());
            std::env::set_var("QUADRANT_TEST_CACHE_DIR", dir.path().join("cache"));
        }

        let mc_folder = dir.path().join("minecraft");
        let mut options =
            QuadrantHostOptions::new(dir.path().join("data"), "client", "secret", "api-key");
        options.mc_folder = Some(mc_folder.clone());
        options.keyring_service_name = format!("quadrant-test-{}", Uuid::now_v7());
        let host = QuadrantHost::new(options).unwrap();
        host.set_config_value("autoQuadrantSync", json!(true))
            .unwrap();
        let fixture = Self {
            host,
            mc_folder,
            cloud: Arc::new(Mutex::new(Some(vec!["modpack-7"]))),
            server,
            _dir: dir,
            _api: api,
        };
        fixture.sign_in();
        fixture.serve_cloud();
        fixture.write_pack(&[named_mod("kept")]);
        fixture.mark_synced();
        fixture
    }

    fn sign_in(&self) {
        self.store_tokens("access");
        // Not due for a refresh.
        self.secrets()
            .set_secret("accountTokenRefreshAt", &i64::MAX.to_string())
            .unwrap();
    }

    /// The keyring entries, which every Quadrant process shares.
    pub(crate) fn secrets(&self) -> KeyringSecretStore {
        KeyringSecretStore {
            service_name: self.host.options().keyring_service_name.clone(),
        }
    }

    fn store_tokens(&self, access_token: &str) {
        let secrets = self.secrets();
        secrets.set_secret("accountToken", access_token).unwrap();
        secrets.set_secret("refreshToken", "refresh").unwrap();
    }

    fn delete_tokens(&self) {
        let secrets = self.secrets();
        secrets.delete_secret("accountToken").unwrap();
        secrets.delete_secret("refreshToken").unwrap();
    }

    fn pack_file(&self, name: &str) -> PathBuf {
        modpack_path(&self.mc_folder, PACK).join(name)
    }

    fn write_pack(&self, mods: &[InstalledMod]) {
        fs::create_dir_all(self.pack_file("")).unwrap();
        let manifest = InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: PACK.to_string(),
            version: "1.21.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: mods.to_vec(),
        };
        fs::write(
            self.pack_file("modConfigV2.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
    }

    fn mark_synced(&self) {
        self.host
            .persist_sync_metadata(PACK, SYNCED_AT as u64, Some("modpack-7"))
            .unwrap();
    }

    async fn pack(&self, name: &str) -> LocalModpack {
        self.host.require_modpack(name).await.unwrap()
    }

    fn serve_cloud(&self) {
        let cloud = self.cloud.clone();
        self.server.mock(|when, then| {
            when.method(GET).path("/quadrant/sync/get");
            then.respond_with(move |request| {
                let Some(reachable) = cloud.lock().unwrap().clone() else {
                    return HttpMockResponse::builder().status(503).build();
                };
                let asked = request.query_params();
                let packs: Vec<_> = reachable
                    .into_iter()
                    .filter(|id| asked.contains(&("modpack_id".to_string(), id.to_string())))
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
    fn accept_pushes(&self) -> Pushes {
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
    fn serve_notification(&self, token: &str, id: &str) {
        self.serve_history(
            token,
            json!({
                "notification_id": id,
                "user_id": token,
                "message": "{}",
                "created_at": "2026-12-01T00:00:00Z",
                "created_at_unix": 1_796_083_200,
                "read": false,
            }),
        );
    }

    fn serve_history(&self, token: &str, notification: Value) {
        let page = |notifications: Value| {
            json!({
                "notifications": notifications,
                "has_more": false,
                "next_since": null,
                "next_after_id": null,
            })
        };
        let history = "/account/notifications/get";
        let bearer = format!("Bearer {token}");
        self.server.mock(|when, then| {
            when.method(GET)
                .path(history)
                .header("authorization", &bearer)
                .query_param_missing("after_id");
            then.status(200).json_body(page(json!([notification])));
        });
        self.server.mock(|when, then| {
            when.method(GET)
                .path(history)
                .header("authorization", &bearer)
                .query_param_exists("after_id");
            then.status(200).json_body(page(json!([])));
        });
    }

    fn accept_sign_in(&self, access_token: &str) {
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

    fn saved_cursor(&self) -> NotificationCursor {
        self.host.load_notification_cursor().unwrap()
    }

    /// Puts a mod's file in the cache, so installing it downloads nothing.
    async fn cached_file(&self, id: &str) -> UniversalModFile {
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

    async fn install_file(&self, id: &str, mod_type: ModType) {
        let file = self.cached_file(id).await;
        self.host
            .install_remote_file(
                file,
                mod_type,
                Some(PACK.to_string()),
                ModSource::Modrinth,
                id.to_string(),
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
struct Pushes {
    accepted: Arc<Mutex<Vec<Value>>>,
    refused: Arc<Mutex<usize>>,
}

impl Pushes {
    fn count(&self) -> usize {
        self.accepted.lock().unwrap().len() + *self.refused.lock().unwrap()
    }

    fn last(&self) -> Value {
        self.accepted.lock().unwrap().last().cloned().unwrap()
    }

    /// The ids of the mods in the last push, sorted.
    fn last_mods(&self) -> Vec<String> {
        let mods: Vec<InstalledMod> =
            serde_json::from_str(self.last()["mods"].as_str().unwrap()).unwrap();
        let mut ids: Vec<_> = mods.into_iter().map(|installed| installed.id).collect();
        ids.sort();
        ids
    }
}

/// An entry with a name, so nothing looks it up on Modrinth.
fn named_mod(id: &str) -> InstalledMod {
    InstalledMod {
        name: id.to_string(),
        ..InstalledMod::minimal(
            id.to_string(),
            ModSource::Modrinth,
            format!("https://cdn.modrinth.com/data/{id}/versions/1/{id}.jar"),
        )
    }
}

fn jar() -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file(
        "fabric.mod.json",
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    zip.write_all(b"{}").unwrap();
    zip.finish().unwrap().into_inner()
}

#[tokio::test]
async fn installing_a_mod_pushes_the_synced_pack() {
    let fixture = Fixture::new();
    let pushes = fixture.accept_pushes();

    fixture.install_file("picked", ModType::Mod).await;
    assert_eq!(pushes.last_mods(), ["kept", "picked"]);

    let file = fixture.cached_file("latest").await;
    fixture.server.mock(|when, then| {
        when.method(GET).path("/v2/project/latest/version");
        then.status(200).json_body(json!([{
            "project_id": "latest",
            "date_published": "2026-01-01T00:00:00Z",
            "files": [{
                "hashes": {
                    "sha1": file.sha1,
                    "sha512": cache::sha512_hex(b"jar of latest"),
                },
                "url": file.download_url,
                "filename": file.file_name,
                "primary": true,
                "size": file.size,
            }],
        }]));
    });
    fixture
        .host
        .install_mod(
            "latest".to_string(),
            "1.21.1".to_string(),
            ModLoader::Fabric,
            ModSource::Modrinth,
            Some(PACK.to_string()),
            ModType::Mod,
            None,
            None,
        )
        .await
        .unwrap();

    assert_eq!(pushes.last_mods(), ["kept", "latest", "picked"]);
    assert_eq!(pushes.count(), 2);
    assert_eq!(*pushes.refused.lock().unwrap(), 0);
}

#[tokio::test]
async fn every_other_change_to_a_synced_pack_is_pushed_too() {
    let fixture = Fixture::new();
    let pushes = fixture.accept_pushes();
    let host = &fixture.host;

    host.register_mod(named_mod("identified"), PACK.to_string())
        .await
        .unwrap();
    assert_eq!(pushes.last_mods(), ["identified", "kept"]);

    host.delete_mod(PACK.to_string(), "kept".to_string())
        .await
        .unwrap();
    assert_eq!(pushes.last_mods(), ["identified"]);

    host.update_modpack(PACK.to_string(), Some("renamed".to_string()), None, None)
        .await
        .unwrap();
    assert_eq!(pushes.last()["name"], "renamed");
    assert_eq!(pushes.count(), 3);
    assert_eq!(
        fixture.pack("renamed").await.last_synced,
        (SYNCED_AT + 180) * 1000
    );
}

#[tokio::test]
async fn an_uploaded_file_pushes_the_synced_pack_once_it_is_in_it() {
    let fixture = Fixture::new();
    let pushes = fixture.accept_pushes();
    let jar = jar();
    let sha512 = cache::sha512_hex(&jar);
    let download_url = fixture
        .server
        .url(format!("/quadrant/uploads/files/{sha512}/mine.jar"));
    fs::write(fixture.pack_file("mine.jar"), &jar).unwrap();
    let mock_limits = |file_count: u32| {
        fixture.server.mock(|when, then| {
            when.method(GET).path("/quadrant/uploads");
            then.status(200).json_body(json!({
                "can_upload": true,
                "limits": {
                    "max_file_size": 1000,
                    "max_file_count": 1,
                    "max_total_size": 1000,
                },
                "usage": { "file_count": file_count, "total_size": 0 },
                "files": [],
            }));
        })
    };
    let mut full = mock_limits(1);
    fixture.server.mock(|when, then| {
        when.method(GET)
            .path(format!("/quadrant/uploads/lookup/{sha512}"));
        then.status(404).body("File not found");
    });
    let upload = || {
        fixture
            .host
            .upload_unknown_mod(PACK.to_string(), "mine.jar".to_string(), false)
    };

    let refused = upload().await.unwrap();
    assert!(
        matches!(refused, UploadOutcome::Refused { .. }),
        "{refused:?}"
    );
    assert_eq!(pushes.count(), 0);

    full.delete();
    mock_limits(0);
    fixture.server.mock(|when, then| {
        when.method(PUT).path(format!("/quadrant/uploads/{sha512}"));
        then.status(201).json_body(json!({
            "id": "upload-1",
            "sha512": sha512,
            "size": jar.len(),
            "file_name": "mine.jar",
            "created_at": "2026-12-18T00:00:00Z",
            "download_url": download_url,
        }));
    });
    let uploaded = upload().await.unwrap();
    assert!(
        matches!(uploaded, UploadOutcome::Uploaded { .. }),
        "{uploaded:?}"
    );
    let mut expected = [sha512, "kept".to_string()];
    expected.sort();
    assert_eq!(pushes.last_mods(), expected);
}

#[tokio::test]
async fn a_change_is_pushed_only_for_a_synced_pack_with_auto_sync_on() {
    let fixture = Fixture::new();
    let pushes = fixture.accept_pushes();
    let host = &fixture.host;

    // Beside the mods rather than in the manifest, so nothing to push.
    fixture
        .install_file("faithful", ModType::ResourcePack)
        .await;

    host.set_config_value("autoQuadrantSync", json!(false))
        .unwrap();
    fixture.install_file("quiet", ModType::Mod).await;

    host.set_config_value("autoQuadrantSync", json!(true))
        .unwrap();
    fs::remove_file(fixture.pack_file("quadrantSync.json")).unwrap();
    fixture.install_file("local", ModType::Mod).await;

    assert_eq!(pushes.count(), 0);
}

/// As after `quadrantmc settings unset`, while the app that wrote the defaults
/// still runs.
#[tokio::test]
async fn an_unset_setting_counts_as_its_default() {
    let fixture = Fixture::new();
    let pushes = fixture.accept_pushes();
    let host = &fixture.host;
    let settings = fixture.server.mock(|when, then| {
        when.method(GET).path("/quadrant/settings_sync/get");
        then.status(200).json_body(json!({
            "settings": "{}",
            "sync_date": "2100-01-01T00:00:00+00:00",
        }));
    });
    let lookup = fixture.server.mock(|when, then| {
        when.method(POST).path("/v2/version_files");
        then.status(200).json_body(json!({}));
    });
    for key in ["autoQuadrantSync", "syncSettings", "modrinth"] {
        host.remove_config_value(key).unwrap();
    }
    // Nothing stands in for CurseForge here.
    host.set_config_value("curseforge", json!(false)).unwrap();

    fixture.install_file("picked", ModType::Mod).await;
    assert_eq!(pushes.count(), 1);

    host.sync_remote_settings().await.unwrap();
    settings.assert();

    fs::write(fixture.pack_file("unknown.jar"), b"jar").unwrap();
    host.identify_modpack(PACK.to_string()).await.unwrap();
    lookup.assert();
}

/// The API stores a push for a modpack it no longer has as a new one, so a
/// link left behind would bring the deleted copy back.
#[tokio::test]
async fn a_pack_deleted_from_the_cloud_is_not_pushed_there_again() {
    let fixture = Fixture::new();
    let pushes = fixture.accept_pushes();
    fixture.server.mock(|when, then| {
        when.method(DELETE)
            .path("/quadrant/sync/delete")
            .json_body(json!({ "modpack_id": "modpack-7" }));
        then.status(200);
    });

    fixture
        .host
        .delete_synced_modpack("modpack-7".to_string())
        .await
        .unwrap();
    fixture.install_file("later", ModType::Mod).await;

    assert_eq!(pushes.count(), 0);
    let pack = fixture.pack(PACK).await;
    assert_eq!((pack.last_synced, pack.modpack_id), (0, None));
}

/// The API stores a push for a modpack this account can't reach as a new one.
/// That is what it gets once the pack was deleted on another machine, the
/// user was removed from it, or another account signed in here.
#[tokio::test]
async fn an_automatic_push_never_creates_a_cloud_pack() {
    let fixture = Fixture::new();
    let pushes = fixture.accept_pushes();
    let link = || async {
        let pack = fixture.pack(PACK).await;
        (pack.last_synced, pack.modpack_id)
    };
    let linked = (SYNCED_AT * 1000, Some("modpack-7".to_string()));

    *fixture.cloud.lock().unwrap() = Some(vec!["someone-elses"]);
    fixture.install_file("out-of-reach", ModType::Mod).await;
    assert_eq!((pushes.count(), link().await), (0, linked.clone()));

    *fixture.cloud.lock().unwrap() = None;
    fixture.install_file("offline", ModType::Mod).await;
    assert_eq!((pushes.count(), link().await), (0, linked));

    // Back in reach, so the link still works.
    *fixture.cloud.lock().unwrap() = Some(vec!["modpack-7"]);
    fixture.install_file("back", ModType::Mod).await;
    assert_eq!(
        pushes.last_mods(),
        ["back", "kept", "offline", "out-of-reach"]
    );
}

/// A modpack synced by an old version has no cloud id, and the API would match
/// it by name or store it as a new one.
#[tokio::test]
async fn a_synced_pack_without_a_cloud_id_is_only_pushed_by_hand() {
    let fixture = Fixture::new();
    let pushes = fixture.accept_pushes();
    fixture
        .host
        .persist_sync_metadata(PACK, SYNCED_AT as u64, None)
        .unwrap();

    fixture.install_file("later", ModType::Mod).await;

    assert_eq!(pushes.count(), 0);
}

/// The change is on disk by then, so reporting it as failed would be wrong.
#[tokio::test]
async fn a_change_stands_when_its_push_fails() {
    let fixture = Fixture::new();
    let mut events = fixture.host.subscribe_events();

    let mut newer = fixture.server.mock(|when, then| {
        when.method(POST).path("/quadrant/sync/submit");
        then.status(409).body("Cloud sync is newer");
    });
    fixture.install_file("conflicting", ModType::Mod).await;
    newer.assert();
    assert!(lists_the_cloud_pack_again(&mut events));
    newer.delete();

    let broken = fixture.server.mock(|when, then| {
        when.method(POST).path("/quadrant/sync/submit");
        then.status(500).body("down");
    });
    fixture
        .host
        .delete_mod(PACK.to_string(), "kept".to_string())
        .await
        .unwrap();
    broken.assert();

    fixture.delete_tokens();
    fixture
        .host
        .register_mod(named_mod("signed-out"), PACK.to_string())
        .await
        .unwrap();
    broken.assert();

    let pack = fixture.pack(PACK).await;
    let ids: Vec<_> = pack.mods.iter().map(|installed| &installed.id).collect();
    assert_eq!(ids, ["conflicting", "signed-out"]);
    // The user is told of the server's failure alone.
    assert_eq!(failed_pushes(&mut events), [PACK]);
}

#[tokio::test]
async fn a_failing_push_is_reported_once_until_a_push_goes_through() {
    let fixture = Fixture::new();
    let mut events = fixture.host.subscribe_events();
    let change = async |id: &str| {
        let added = named_mod(id);
        fixture.host.register_mod(added, PACK.to_string()).await
    };
    let pushes = fixture.accept_pushes();
    let away = || fixture.cloud.lock().unwrap().take();
    let reachable = away();

    change("first").await.unwrap();
    change("second").await.unwrap();
    assert_eq!(failed_pushes(&mut events), [PACK]);

    let by_hand = fixture.pack(PACK).await;
    fixture.host.sync_modpack(by_hand, false).await.unwrap();
    change("third").await.unwrap();
    assert_eq!(failed_pushes(&mut events), [PACK]);

    *fixture.cloud.lock().unwrap() = reachable;
    change("fourth").await.unwrap();
    assert_eq!(
        pushes.last_mods(),
        ["first", "fourth", "kept", "second", "third"]
    );
    away();
    change("fifth").await.unwrap();
    assert_eq!(failed_pushes(&mut events), [PACK]);
}

#[tokio::test]
async fn changes_made_at_once_are_pushed_together_and_without_a_conflict() {
    let fixture = Fixture::new();
    let pushes = fixture.accept_pushes();

    let ids = ["a", "b", "c", "d", "e"];
    let changes = ids.map(|id| fixture.host.register_mod(named_mod(id), PACK.to_string()));
    for change in futures::future::join_all(changes).await {
        change.unwrap();
    }

    assert_eq!(pushes.last_mods(), ["a", "b", "c", "d", "e", "kept"]);
    assert_eq!(*pushes.refused.lock().unwrap(), 0);
    assert!(pushes.count() < ids.len(), "{}", pushes.count());
}

#[tokio::test]
async fn a_pack_renamed_during_its_push_keeps_the_new_sync_time() {
    let fixture = Fixture::new();
    let pushes = fixture.accept_pushes();
    let host = &fixture.host;

    let rename_once_pushed = async {
        while pushes.count() == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(fixture.pack(PACK).await.last_synced, SYNCED_AT * 1000);
        host.update_modpack(PACK.to_string(), Some("renamed".to_string()), None, None)
            .await
    };
    let (registered, renamed) = tokio::join!(
        host.register_mod(named_mod("added"), PACK.to_string()),
        rename_once_pushed,
    );

    registered.unwrap();
    renamed.unwrap();
    assert_eq!(*pushes.refused.lock().unwrap(), 0);
    assert_eq!(pushes.accepted.lock().unwrap()[0]["name"], PACK);
    assert_eq!(pushes.last()["name"], "renamed");
    let pack = fixture.pack("renamed").await;
    assert_eq!(pack.last_synced, (SYNCED_AT + 120) * 1000);
}

#[tokio::test]
async fn an_update_pulled_from_the_cloud_is_not_pushed_back() {
    let fixture = Fixture::new();
    let pushes = fixture.accept_pushes();
    // Already in the pack under the same download, so nothing is fetched.
    let added = named_mod("added");
    fixture.write_pack(&[named_mod("kept"), added.clone()]);
    fs::write(fixture.pack_file("added.jar"), b"jar").unwrap();
    let local = fixture.pack(PACK).await;
    let remote = SyncedModpack {
        name: PACK.to_string(),
        minecraft_version: "1.21.1".to_string(),
        mod_loader: ModLoader::Fabric,
        mods: serde_json::to_string(&[added]).unwrap(),
        owners: Vec::new(),
        last_synced: SYNCED_AT + 100,
        modpack_id: "modpack-7".to_string(),
    };

    fixture
        .host
        .maybe_apply_remote_modpack_update(&local, &remote)
        .await
        .unwrap();

    let updated = fixture.pack(PACK).await;
    assert_eq!(updated.last_synced, (SYNCED_AT + 100) * 1000);
    assert_eq!(updated.mods.len(), 1);
    assert_eq!(pushes.count(), 0);
}

/// The user can then install it from the list of cloud packs, so that has to
/// show it.
#[tokio::test]
async fn an_update_that_cant_be_applied_still_refreshes_the_cloud_packs() {
    let from_a_newer_quadrant = json!({
        "notification_type": "modpack_sync",
        "modpack": SyncedModpack {
            name: PACK.to_string(),
            minecraft_version: "1.21.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: r#"[{"id":"new","source":"ModSource.future","downloadUrl":"https://x/new.jar"}]"#
                .to_string(),
            owners: Vec::new(),
            last_synced: SYNCED_AT + 100,
            modpack_id: "modpack-7".to_string(),
        },
    });
    // The second one names its pack only by id, and asking for it fails.
    for message in [from_a_newer_quadrant.to_string(), "{}".to_string()] {
        let fixture = Fixture::new();
        *fixture.cloud.lock().unwrap() = None;
        fixture.serve_history(
            "access",
            json!({
                "notification_id": "update",
                "user_id": "user",
                "notification_type": "modpack_sync",
                "resource_id": "modpack-7",
                "message": message,
                "created_at": "2026-12-01T00:00:00Z",
                "created_at_unix": 1_796_083_200,
                "read": false,
            }),
        );
        let mut events = fixture.host.subscribe_events();

        fixture
            .host
            .bootstrap_notifications(&Default::default())
            .await
            .unwrap();

        assert!(lists_the_cloud_pack_again(&mut events));
        assert_eq!(fixture.pack(PACK).await.last_synced, SYNCED_AT * 1000);
    }
}

/// Moving the clock to now instead would push the copy just pulled back over
/// what another machine changes meanwhile.
#[tokio::test]
async fn settings_pulled_from_the_cloud_keep_the_cloud_copys_clock() {
    let fixture = Fixture::new();
    fixture.server.mock(|when, then| {
        when.method(GET).path("/quadrant/settings_sync/get");
        then.status(200).json_body(json!({
            "settings": json!({ "silentNews": true }).to_string(),
            "sync_date": "2100-01-01T00:00:00+00:00",
        }));
    });

    let pull = fixture.host.get_quadrant_settings().await.unwrap();

    assert_eq!(pull, SettingsPull::Applied);
    let stored = |key| fixture.host.get_config_value(key).unwrap();
    assert_eq!(stored("silentNews"), Some(json!(true)));
    assert_eq!(
        stored("lastSettingsUpdated"),
        Some(json!("2100-01-01T00:00:00+00:00"))
    );
}

/// Whether an event so far tells the frontend that the cloud pack changed.
fn lists_the_cloud_pack_again(events: &mut broadcast::Receiver<HostEvent>) -> bool {
    let changed = HostEvent::SyncedModpacksChanged {
        modpack_id: Some("modpack-7".to_string()),
    };
    std::iter::from_fn(|| events.try_recv().ok()).any(|event| event == changed)
}

/// The modpacks whose failed push was reported so far.
fn failed_pushes(events: &mut broadcast::Receiver<HostEvent>) -> Vec<String> {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match event {
            HostEvent::ModpackPushFailed { modpack } => Some(modpack),
            _ => None,
        })
        .collect()
}

async fn next_event(
    events: &mut broadcast::Receiver<HostEvent>,
    wanted: impl Fn(&HostEvent) -> bool,
) -> HostEvent {
    let next = async {
        loop {
            let event = events.recv().await.unwrap();
            if wanted(&event) {
                break event;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(90), next)
        .await
        .expect("no such event")
}

async fn account_changed(events: &mut broadcast::Receiver<HostEvent>) {
    next_event(events, |event| *event == HostEvent::AccountChanged).await;
}

/// The ids of the notifications the frontend is told to show next.
async fn next_shown(events: &mut broadcast::Receiver<HostEvent>) -> Vec<String> {
    let shown = |event: &HostEvent| matches!(event, HostEvent::NotificationsChanged(_));
    let HostEvent::NotificationsChanged(shown) = next_event(events, shown).await else {
        unreachable!();
    };
    shown
        .into_iter()
        .map(|notification| notification.notification_id)
        .collect()
}

#[tokio::test]
async fn the_next_account_starts_without_anything_of_the_last_one() {
    for signs_out_first in [true, false] {
        let fixture = Fixture::new();
        let host = &fixture.host;
        fixture.serve_notification("access", "first account's");
        fixture.serve_notification("second-access", "second account's");
        fixture.accept_sign_in("second-access");
        fixture.server.mock(|when, then| {
            when.method(POST).path("/oauth2/revoke");
            then.status(200);
        });

        let mut events = host.subscribe_events();
        host.start_background_workers().await.unwrap();
        assert_eq!(next_shown(&mut events).await, ["first account's"]);

        if signs_out_first {
            host.clear_account_token().await.unwrap();
            assert!(next_shown(&mut events).await.is_empty());
            assert_eq!(fixture.saved_cursor(), NotificationCursor::default());
        }
        host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
            .await
            .unwrap();

        // An account without notifications would show nothing itself.
        assert!(next_shown(&mut events).await.is_empty());
        assert_eq!(next_shown(&mut events).await, ["second account's"]);
        host.stop_background_workers().await.unwrap();
    }
}

#[tokio::test]
async fn stopping_the_workers_keeps_the_place_in_the_notifications() {
    let fixture = Fixture::new();
    fixture.serve_notification("access", "seen");
    let mut events = fixture.host.subscribe_events();
    fixture.host.start_background_workers().await.unwrap();
    next_shown(&mut events).await;

    fixture.host.stop_background_workers().await.unwrap();

    let cursor = fixture.saved_cursor();
    assert_eq!(cursor.notification_id.as_deref(), Some("seen"));
}

#[tokio::test]
async fn a_refused_token_refresh_ends_the_session() {
    let fixture = Fixture::new();
    fixture.serve_notification("access", "seen");
    fixture.server.mock(|when, then| {
        when.method(POST).path("/oauth2/token");
        then.status(400)
            .json_body(json!({ "error": "invalid_grant" }));
    });
    let mut events = fixture.host.subscribe_events();
    fixture.host.start_background_workers().await.unwrap();
    next_shown(&mut events).await;
    fixture.host.stop_background_workers().await.unwrap();

    fixture
        .secrets()
        .set_secret("accountTokenRefreshAt", "0")
        .unwrap();
    fixture.host.start_background_workers().await.unwrap();
    account_changed(&mut events).await;

    assert_eq!(fixture.saved_cursor(), NotificationCursor::default());
}

/// `quadrantmc` shares the keyring and tells a running app nothing.
#[tokio::test]
async fn the_workers_follow_another_process_that_signs_out_and_in() {
    let fixture = Fixture::new();
    fixture.serve_notification("access", "first account's");
    fixture.serve_notification("second-access", "second account's");
    let mut events = fixture.host.subscribe_events();
    fixture.host.start_background_workers().await.unwrap();
    next_shown(&mut events).await;

    fixture.delete_tokens();
    // The clock now runs as fast as the workers can wait.
    tokio::time::pause();
    account_changed(&mut events).await;
    assert_eq!(fixture.saved_cursor(), NotificationCursor::default());

    fixture.store_tokens("second-access");
    tokio::time::advance(Duration::from_secs(60)).await;
    tokio::time::resume();
    assert_eq!(next_shown(&mut events).await, ["second account's"]);
}

/// The workers never find the keyring empty then.
#[tokio::test]
async fn the_workers_follow_another_process_that_only_signs_in() {
    let fixture = Fixture::new();
    fixture.serve_notification("access", "first account's");
    fixture.serve_notification("second-access", "second account's");
    fixture.accept_sign_in("second-access");
    let mut events = fixture.host.subscribe_events();
    fixture.host.start_background_workers().await.unwrap();
    assert_eq!(next_shown(&mut events).await, ["first account's"]);

    let other_process = QuadrantHost::new(fixture.host.options().clone()).unwrap();
    other_process
        .oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
        .await
        .unwrap();
    // The clock now runs as fast as the workers can wait.
    tokio::time::pause();
    assert!(next_shown(&mut events).await.is_empty());
    account_changed(&mut events).await;
    tokio::time::resume();

    assert_eq!(next_shown(&mut events).await, ["second account's"]);
}

/// The workers notice another process's sign-in only within a minute. Their
/// connection drops here every time, so they ask for notifications before that.
#[tokio::test]
async fn notifications_of_two_accounts_are_never_shown_together() {
    let fixture = Fixture::new();
    fixture.serve_notification("access", "first account's");
    fixture.serve_notification("second-access", "second account's");
    fixture.accept_sign_in("second-access");
    let mut events = fixture.host.subscribe_events();
    fixture.host.start_background_workers().await.unwrap();
    assert_eq!(next_shown(&mut events).await, ["first account's"]);

    let other_process = QuadrantHost::new(fixture.host.options().clone()).unwrap();
    other_process
        .oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
        .await
        .unwrap();

    assert!(next_shown(&mut events).await.is_empty());
    account_changed(&mut events).await;
    assert_eq!(next_shown(&mut events).await, ["second account's"]);
}

#[tokio::test]
async fn an_update_signing_out_interrupts_is_made_after_the_next_sign_in() {
    let fixture = Fixture::new();
    let host = &fixture.host;
    let jar = jar();
    let sha512 = cache::sha512_hex(&jar);
    let route = format!("/quadrant/uploads/files/{sha512}/mine.jar");
    let download_url = fixture.server.url(&route);
    fixture.server.mock(|when, then| {
        when.method(GET).path("/quadrant/uploads");
        then.status(200).json_body(json!({
            "can_upload": true,
            "limits": { "max_file_size": 1000, "max_file_count": 5, "max_total_size": 1000 },
            "usage": { "file_count": 1, "total_size": jar.len() },
            "files": [{
                "id": "upload-1",
                "sha512": sha512,
                "size": jar.len(),
                "file_name": "mine.jar",
                "created_at": "2026-12-18T00:00:00Z",
                "download_url": download_url,
            }],
        }));
    });
    let uploaded = InstalledMod {
        name: "mine.jar".to_string(),
        sha512: Some(sha512.clone()),
        ..InstalledMod::minimal(sha512.clone(), ModSource::Quadrant, download_url)
    };
    let update = json!({
        "notification_type": "modpack_sync",
        "modpack": SyncedModpack {
            name: PACK.to_string(),
            minecraft_version: "1.21.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: serde_json::to_string(&[uploaded]).unwrap(),
            owners: Vec::new(),
            last_synced: SYNCED_AT + 100,
            modpack_id: "modpack-7".to_string(),
        },
    });
    for token in ["access", "second-access"] {
        fixture.serve_history(
            token,
            json!({
                "notification_id": "update",
                "user_id": "user",
                "notification_type": "modpack_sync",
                "resource_id": "modpack-7",
                "message": update.to_string(),
                "created_at": "2026-12-01T00:00:00Z",
                "created_at_unix": 1_796_083_200,
                "read": false,
            }),
        );
    }
    fixture.accept_sign_in("second-access");
    let serve_jar = |delay| {
        fixture.server.mock(|when, then| {
            when.method(GET).path(&route);
            then.status(200).delay(delay).body(&jar);
        })
    };

    let mut stalled = serve_jar(Duration::from_secs(5));
    host.start_background_workers().await.unwrap();
    while stalled.calls_async().await == 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    host.clear_account_token().await.unwrap();
    stalled.delete();
    serve_jar(Duration::ZERO);
    let interrupted = fixture.pack(PACK).await;
    assert_eq!(interrupted.last_synced, SYNCED_AT * 1000);
    assert_eq!(interrupted.mods[0].id, "kept");

    let mut events = host.subscribe_events();
    host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
        .await
        .unwrap();
    next_event(&mut events, |event| {
        matches!(event, HostEvent::SyncedModpacksChanged { .. })
    })
    .await;
    let updated = fixture.pack(PACK).await;
    assert_eq!(updated.last_synced, (SYNCED_AT + 100) * 1000);
    assert_eq!(updated.mods[0].id, sha512);
}
