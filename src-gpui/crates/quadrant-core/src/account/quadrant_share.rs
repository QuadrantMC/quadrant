//! Quadrant Share submission and retrieval APIs.

use anyhow::Context as _;
use reqwest::Method;
use serde::{Deserialize, Serialize};

use super::client::{AccountClient, HTTP_CLIENT, json, preview};
use crate::{
    Result,
    error::ErrorCode,
    models::InstalledModpack,
    ports::{SecretStore, SettingsStore},
};

/// Response returned after sharing a modpack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuadrantShareSubmissionResponse {
    /// Share code returned by the backend.
    pub code: i32,
    /// Remaining number of allowed uses for the share submission.
    pub uses_left: i64,
}

/// Payload submitted when sharing a modpack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuadrantShareSubmission {
    /// Stable installation identifier of the submitting host.
    pub hardware_id: String,
    /// Serialized modpack manifest.
    pub mod_config: String,
}

/// Response returned when resolving a share code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuadrantShareResponse {
    /// Share code returned by the backend.
    pub code: i32,
    /// Serialized modpack manifest.
    pub mod_config: String,
}

impl<S: SecretStore> AccountClient<S> {
    /// Submits a modpack to Quadrant Share, as the account if one is signed in.
    pub async fn share_modpack_raw(
        &self,
        settings_store: &impl SettingsStore,
        mod_config: &InstalledModpack,
    ) -> Result<QuadrantShareSubmissionResponse> {
        log::info!("Sharing modpack: {}", mod_config.name);
        if !settings_store.get_bool("collectUserData")?.unwrap_or(false) {
            log::info!("Modpack share aborted: data collection is disabled");
            return Err(ErrorCode::DataSharingRequired.into());
        }
        let submission = QuadrantShareSubmission {
            hardware_id: settings_store.get_string("hardwareId")?.unwrap_or_default(),
            mod_config: serde_json::to_string_pretty(mod_config)?,
        };
        let response = if self.is_signed_in()? {
            self.send(Method::POST, "quadrant/share/submit/id", |request| {
                request.json(&submission)
            })
            .await?
        } else {
            self.request(&HTTP_CLIENT, Method::POST, "quadrant/share/submit")
                .header("Authorization", &self.app.api_key)
                .json(&submission)
                .send()
                .await?
        };
        json(response).await
    }

    /// Resolves a share code into an installed modpack manifest.
    pub async fn get_quadrant_share_modpack(&self, code: &str) -> Result<InstalledModpack> {
        log::info!("Fetching shared modpack with code: {code}");
        let response = self
            .request(&HTTP_CLIENT, Method::GET, "quadrant/share/get")
            .header("Authorization", &self.app.api_key)
            .query(&[("code", code)])
            .send()
            .await?;
        let shared: QuadrantShareResponse = json(response).await?;
        serde_json::from_str(&shared.mod_config)
            .with_context(|| format!("the shared modpack is {}", preview(&shared.mod_config)))
            .context(ErrorCode::BadResponse)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        account::client::testing::{Api, MemorySecrets, client},
        models::{InstalledMod, ModLoader, ModSource},
    };
    use httpmock::Method::{GET, POST};
    use serde_json::Value;

    struct MemorySettingsStore;

    impl SettingsStore for MemorySettingsStore {
        fn get_value(&self, key: &str) -> Result<Option<Value>> {
            Ok(match key {
                "collectUserData" => Some(Value::Bool(true)),
                "hardwareId" => Some(Value::String("hw-123".to_string())),
                _ => None,
            })
        }

        fn set_value(&self, _key: &str, _value: Value) -> Result<()> {
            Ok(())
        }

        fn entries(&self) -> Result<Vec<(String, Value)>> {
            Ok(vec![])
        }
    }

    fn installed_modpack() -> InstalledModpack {
        InstalledModpack {
            mod_config_version: String::new(),
            quadrant_version: String::new(),
            name: "Test Pack".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: vec![InstalledMod::minimal(
                "mod-1".to_string(),
                ModSource::Modrinth,
                "https://example.com/mod.jar".to_string(),
            )],
        }
    }

    #[tokio::test]
    async fn share_modpack_raw_sends_json_and_classifies_a_server_failure() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(POST)
                .path("/quadrant/share/submit")
                .header("authorization", "test-api-key")
                .header("content-type", "application/json");
            then.status(500)
                .header("content-type", "text/plain")
                .body("share backend exploded");
        });

        let error = client(&MemorySecrets::default())
            .share_modpack_raw(&MemorySettingsStore, &installed_modpack())
            .await
            .unwrap_err();

        assert_eq!(error.to_string(), "errorServer");
        assert!(format!("{error:#}").contains("share backend exploded"));
    }

    #[tokio::test]
    async fn get_quadrant_share_modpack_surfaces_invalid_success_payload() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(GET)
                .path("/quadrant/share/get")
                .query_param("code", "abc123")
                .header("authorization", "test-api-key");
            then.status(200)
                .header("content-type", "application/json")
                .body(r#"{"code":123,"mod_config":"not-json"}"#);
        });

        let error = client(&MemorySecrets::default())
            .get_quadrant_share_modpack("abc123")
            .await
            .unwrap_err();

        assert_eq!(error.to_string(), "errorBadResponse");
        assert!(format!("{error:#}").contains("not-json"));
    }

    #[tokio::test]
    async fn share_modpack_raw_surfaces_invalid_json_success_body() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(POST).path("/quadrant/share/submit");
            then.status(200)
                .header("content-type", "application/json")
                .body("{definitely-not-json");
        });

        let error = client(&MemorySecrets::default())
            .share_modpack_raw(&MemorySettingsStore, &installed_modpack())
            .await
            .unwrap_err();

        assert_eq!(error.to_string(), "errorBadResponse");
        assert!(format!("{error:#}").contains("{definitely-not-json"));
    }

    #[tokio::test]
    async fn get_quadrant_share_modpack_surfaces_auth_failure() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(GET)
                .path("/quadrant/share/get")
                .query_param("code", "abc123");
            then.status(401)
                .header("content-type", "text/plain")
                .body("invalid api key");
        });

        let error = client(&MemorySecrets::default())
            .get_quadrant_share_modpack("abc123")
            .await
            .unwrap_err();

        assert_eq!(error.to_string(), "invalid api key");
    }
}
