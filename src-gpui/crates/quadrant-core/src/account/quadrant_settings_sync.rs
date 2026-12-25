//! Settings synchronization helpers for Quadrant cloud settings.

use anyhow::anyhow;
use chrono::DateTime;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::client::{AccountClient, json};
use crate::{
    Result,
    events::HostEvent,
    ports::{EventSink, SecretStore, SettingsStore},
    settings::{self, Values},
};

/// Outcome of a cloud settings pull.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPull {
    /// The cloud copy carries the same sync date as the local settings.
    UpToDate,
    /// The cloud copy was newer and has been written to the settings store.
    Applied,
    /// The local settings are newer than the cloud copy.
    LocalNewer,
    /// The account has no cloud settings yet.
    NoRemote,
}

impl<S: SecretStore> AccountClient<S> {
    /// Pulls synced settings from the cloud into the local settings store, in
    /// one write, and then announces each.
    pub async fn get_quadrant_settings(
        &self,
        settings_store: &impl SettingsStore,
        event_sink: &impl EventSink,
    ) -> Result<SettingsPull> {
        log::debug!("Pulling settings from cloud");
        let response = self
            .send(Method::GET, "quadrant/settings_sync/get", |request| request)
            .await?;
        // An account that never pushed settings.
        if response.status() == StatusCode::NOT_FOUND {
            log::debug!("Account has no cloud settings yet");
            return Ok(SettingsPull::NoRemote);
        }
        let json: Value = json(response).await?;

        let last_settings_updated =
            DateTime::parse_from_rfc3339(&settings_store.get(&settings::LAST_SETTINGS_UPDATED)?)?;
        let sync_time = DateTime::parse_from_rfc3339(
            json["sync_date"]
                .as_str()
                .ok_or_else(|| anyhow!("sync_date missing"))?,
        )?;

        if last_settings_updated == sync_time {
            log::debug!("Cloud settings are up-to-date, skipping sync");
            return Ok(SettingsPull::UpToDate);
        }
        if last_settings_updated > sync_time {
            return Ok(SettingsPull::LocalNewer);
        }

        log::info!("Applying cloud settings (sync_time={sync_time})");
        let cloud = json["settings"]
            .as_str()
            .ok_or_else(|| anyhow!("No valid settings"))?;
        let mut pulled: Values = serde_json::from_str(cloud)?;
        pulled.retain(|key, value| {
            let Some(setting) = settings::find(key).filter(|setting| setting.is_synced()) else {
                return false;
            };
            let accepted = setting.accepts(value);
            if !accepted {
                log::warn!("Ignoring the cloud value of {key}: it isn't a valid setting");
            }
            accepted
        });
        settings_store.edit(|values| {
            // A pull only ever switches data collection off, never on, because
            // only the person at this machine can agree to it.
            let collect = settings::COLLECT_USER_DATA;
            if collect.read(&pulled) && !collect.read(values) {
                pulled.remove(collect.key);
            }
            settings::LAST_SETTINGS_UPDATED.write(&mut pulled, sync_time.to_rfc3339());
            values.extend(pulled.clone());
        })?;
        // Without these a synced UI scale or theme would sit unapplied until
        // the next start.
        for key in pulled.keys() {
            event_sink.publish(HostEvent::SettingChanged(key.clone()));
        }
        Ok(SettingsPull::Applied)
    }

    /// Pushes the current synced settings subset to the Quadrant backend.
    pub async fn submit_quadrant_settings(
        &self,
        settings_store: &impl SettingsStore,
    ) -> Result<()> {
        log::info!("Pushing settings to cloud");
        let mut values = settings_store.entries()?;
        let new_sync_date =
            DateTime::parse_from_rfc3339(&settings::LAST_SETTINGS_UPDATED.read(&values))?;
        values.retain(|key, _| settings::find(key).is_some_and(|setting| setting.is_synced()));
        self.send_json(
            Method::POST,
            "quadrant/settings_sync/submit",
            &json!({
                "settings": serde_json::to_string_pretty(&values)?,
                "sync_date": new_sync_date.to_rfc3339(),
            }),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        account::client::testing::{Api, MemorySecrets, client},
        test_support::MemorySettings,
    };
    use httpmock::{
        Method::{GET, POST},
        MockServer,
    };

    #[derive(Default)]
    struct Events(std::sync::Mutex<Vec<HostEvent>>);

    impl EventSink for Events {
        fn publish(&self, event: HostEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    const CLOUD_SYNC_DATE: &str = "2025-01-01T00:00:00+00:00";
    const BEFORE_IT: &str = "2024-01-01T00:00:00+00:00";

    fn updated_at(date: &str) -> MemorySettings {
        MemorySettings::with(json!({ "lastSettingsUpdated": date, "modrinth": true }))
    }

    #[tokio::test]
    async fn submit_quadrant_settings_surfaces_auth_failure_body() {
        let server = Api::start();

        // 403 (not 401) so the response body surfaces directly without the
        // account token refresh path kicking in.
        let _mock = server.mock(|when, then| {
            when.method(POST)
                .path("/quadrant/settings_sync/submit")
                .header("authorization", "Bearer access");
            then.status(403)
                .header("content-type", "text/plain")
                .body("invalid token");
        });

        let error = client(&MemorySecrets::signed_in())
            .submit_quadrant_settings(&updated_at(BEFORE_IT))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "invalid token");
    }

    #[tokio::test]
    async fn get_quadrant_settings_errors_on_payload_without_sync_date() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(GET)
                .path("/quadrant/settings_sync/get")
                .header("authorization", "Bearer access");
            then.status(200)
                .header("content-type", "application/json")
                .body(r#"{"settings":"{}"}"#);
        });

        let error = pull(BEFORE_IT).await.unwrap_err();
        assert!(error.to_string().contains("sync_date missing"));
    }

    #[tokio::test]
    async fn a_push_carries_the_synced_settings_and_their_date() {
        let server = Api::start();
        let submit = server.mock(|when, then| {
            when.method(POST)
                .path("/quadrant/settings_sync/submit")
                .json_body(json!({
                    "settings": "{\n  \"modrinth\": true\n}",
                    "sync_date": BEFORE_IT,
                }));
            then.status(200);
        });
        let store = updated_at(BEFORE_IT);
        store
            .set(&settings::HARDWARE_ID, "hw-123".to_string())
            .unwrap();

        client(&MemorySecrets::signed_in())
            .submit_quadrant_settings(&store)
            .await
            .unwrap();
        submit.assert();
    }

    #[tokio::test]
    async fn a_pull_stores_what_it_accepts_in_one_write_and_announces_each_setting() {
        let server = Api::start();
        let cloud = json!({
            "uiScale": 110,
            "clipIcons": false,
            "cacheKeepAlive": 9000,
            "hardwareId": "other-machine",
        });
        let _mock = mock_settings_get(
            &server,
            200,
            &json!({ "sync_date": CLOUD_SYNC_DATE, "settings": cloud.to_string() }).to_string(),
        );

        let (store, events) = (updated_at(BEFORE_IT), Events::default());
        let outcome = client(&MemorySecrets::signed_in())
            .get_quadrant_settings(&store, &events)
            .await
            .unwrap();
        assert_eq!(outcome, SettingsPull::Applied);

        assert_eq!(store.writes(), 1);
        assert_eq!(
            Value::Object(store.entries().unwrap()),
            json!({
                "lastSettingsUpdated": CLOUD_SYNC_DATE,
                "modrinth": true,
                "uiScale": 110,
                "clipIcons": false,
            })
        );
        let mut announced: Vec<String> = events
            .0
            .into_inner()
            .unwrap()
            .into_iter()
            .map(|event| match event {
                HostEvent::SettingChanged(key) => key,
                other => panic!("unexpected event {other:?}"),
            })
            .collect();
        announced.sort();
        assert_eq!(announced, ["clipIcons", "lastSettingsUpdated", "uiScale"]);
    }

    #[tokio::test]
    async fn a_pull_switches_data_collection_off_but_never_on() {
        let server = Api::start();
        for (local, cloud, after) in [
            (None, true, None),
            (Some(false), true, Some(false)),
            (Some(true), true, Some(true)),
            (Some(true), false, Some(false)),
            (None, false, Some(false)),
        ] {
            let mut mock = mock_settings_get(
                &server,
                200,
                &json!({
                    "sync_date": CLOUD_SYNC_DATE,
                    "settings": json!({ "collectUserData": cloud }).to_string(),
                })
                .to_string(),
            );
            let store = updated_at(BEFORE_IT);
            if let Some(local) = local {
                store.set(&settings::COLLECT_USER_DATA, local).unwrap();
            }

            client(&MemorySecrets::signed_in())
                .get_quadrant_settings(&store, &Events::default())
                .await
                .unwrap();

            assert_eq!(
                store.get_value("collectUserData").unwrap(),
                after.map(Value::Bool),
                "{local:?} here, {cloud} in the cloud"
            );
            mock.delete();
        }
    }

    async fn pull(last_settings_updated: &str) -> Result<SettingsPull> {
        client(&MemorySecrets::signed_in())
            .get_quadrant_settings(&updated_at(last_settings_updated), &Events::default())
            .await
    }

    /// Serves the cloud settings the pull tests compare against.
    fn mock_settings_get<'a>(
        server: &'a MockServer,
        status: u16,
        body: &str,
    ) -> httpmock::Mock<'a> {
        server.mock(|when, then| {
            when.method(GET)
                .path("/quadrant/settings_sync/get")
                .header("authorization", "Bearer access");
            then.status(status)
                .header("content-type", "text/plain")
                .body(body);
        })
    }

    #[tokio::test]
    async fn get_quadrant_settings_reports_no_remote_for_an_account_without_cloud_settings() {
        let server = Api::start();
        // A plain-text 404 is what a never-synced account gets; decoding it as
        // JSON used to fail and stop the account from ever bootstrapping.
        let _mock = mock_settings_get(&server, 404, "No settings found");

        assert_eq!(pull(BEFORE_IT).await.unwrap(), SettingsPull::NoRemote);
    }

    #[tokio::test]
    async fn get_quadrant_settings_reports_local_newer_without_applying() {
        let server = Api::start();
        let _mock = mock_settings_get(
            &server,
            200,
            &format!(r#"{{"sync_date":"{CLOUD_SYNC_DATE}","settings":"{{}}"}}"#),
        );

        assert_eq!(
            pull("2026-01-01T00:00:00+00:00").await.unwrap(),
            SettingsPull::LocalNewer
        );
    }

    #[tokio::test]
    async fn get_quadrant_settings_reports_up_to_date_on_matching_sync_dates() {
        let server = Api::start();
        let _mock = mock_settings_get(
            &server,
            200,
            &format!(r#"{{"sync_date":"{CLOUD_SYNC_DATE}","settings":"{{}}"}}"#),
        );

        assert_eq!(pull(CLOUD_SYNC_DATE).await.unwrap(), SettingsPull::UpToDate);
    }

    #[tokio::test]
    async fn get_quadrant_settings_classifies_a_server_failure() {
        let server = Api::start();
        let _mock = mock_settings_get(&server, 500, "settings store unavailable");

        let error = pull(BEFORE_IT).await.unwrap_err();
        assert_eq!(error.to_string(), "errorServer");
        assert!(format!("{error:#}").contains("settings store unavailable"));
    }
}
