//! What the background work does for whoever is signed in.

use std::{fs, time::Duration};

use httpmock::Method::{GET, POST};
use quadrant_core::{
    account::{
        id::{Notification, NotificationCursor},
        quadrant_settings_sync::SettingsPull,
        quadrant_sync::SyncedModpack,
    },
    events::HostEvent,
    mc_mod::{ModType, cache},
    models::{InstalledMod, ModLoader, ModSource},
    ports::SecretStore as _,
};
use serde_json::json;
use tokio::sync::broadcast;

use crate::testing::{
    CLOUD_PACK, Fixture, PACK, SYNCED_AT, jar, lists_the_cloud_pack_again, next_event,
    update_notification,
};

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

    fs::write(fixture.folders.pack_file("unknown.jar"), b"jar").unwrap();
    host.identify_modpack(PACK.to_string()).await.unwrap();
    lookup.assert();
}

/// The user can then install it from the list of cloud packs, so that has to
/// show it.
#[tokio::test]
async fn an_update_that_cant_be_applied_still_refreshes_the_cloud_packs() {
    let from_a_newer_quadrant = update_notification(
        "update",
        &SyncedModpack {
            name: PACK.to_string(),
            minecraft_version: "1.21.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: r#"[{"id":"new","source":"ModSource.future","downloadUrl":"https://x/new.jar"}]"#
                .to_string(),
            owners: Vec::new(),
            last_synced: SYNCED_AT + 100,
            modpack_id: CLOUD_PACK.to_string(),
        },
    );
    let without_the_pack = Notification {
        message: "{}".to_string(),
        ..from_a_newer_quadrant.clone()
    };
    // The second one names its pack only by id, and asking for it fails.
    for update in [from_a_newer_quadrant, without_the_pack] {
        let fixture = Fixture::new();
        *fixture.cloud.lock().unwrap() = None;
        fixture.serve_history("access", &update);
        let mut events = fixture.host.subscribe_events();

        fixture
            .host
            .bootstrap_notifications(&Default::default())
            .await
            .unwrap();

        assert!(lists_the_cloud_pack_again(&mut events));
        assert_eq!(
            fixture.folders.pack(PACK).await.last_synced,
            SYNCED_AT * 1000
        );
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
            assert_eq!(
                fixture.host.load_notification_cursor().unwrap(),
                NotificationCursor::default()
            );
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

    let cursor = fixture.host.load_notification_cursor().unwrap();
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
        .folders
        .secrets()
        .set_secret("accountTokenRefreshAt", "0")
        .unwrap();
    fixture.host.start_background_workers().await.unwrap();
    account_changed(&mut events).await;

    assert_eq!(
        fixture.host.load_notification_cursor().unwrap(),
        NotificationCursor::default()
    );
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

    fixture.folders.delete_tokens();
    // The clock now runs as fast as the workers can wait.
    tokio::time::pause();
    account_changed(&mut events).await;
    assert_eq!(
        fixture.host.load_notification_cursor().unwrap(),
        NotificationCursor::default()
    );

    fixture.folders.store_tokens("second-access");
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

    let other_process = fixture.folders.host();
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

    let other_process = fixture.folders.host();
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
    let update = update_notification(
        "update",
        &SyncedModpack {
            name: PACK.to_string(),
            minecraft_version: "1.21.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: serde_json::to_string(&[uploaded]).unwrap(),
            owners: Vec::new(),
            last_synced: SYNCED_AT + 100,
            modpack_id: CLOUD_PACK.to_string(),
        },
    );
    for token in ["access", "second-access"] {
        fixture.serve_history(token, &update);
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
    let interrupted = fixture.folders.pack(PACK).await;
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
    let updated = fixture.folders.pack(PACK).await;
    assert_eq!(updated.last_synced, (SYNCED_AT + 100) * 1000);
    assert_eq!(updated.mods[0].id, sha512);
}
