//! Quadrant Share submission and retrieval APIs.

use super::client::{AccountClient, HTTP_CLIENT, json, preview};
use crate::{
    Result,
    error::ErrorCode,
    models::{InstalledModpack, QuadrantShareSubmissionResponse},
    ports::{SecretStore, SettingsStore},
    settings,
};
use anyhow::Context as _;
use reqwest::Method;
use serde::{Deserialize, Serialize};

/// Has the API show a share without spending one of its uses.
const PREVIEW_HEADER: &str = "X-Quadrant-Share-Preview";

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
        if !settings_store.get(&settings::COLLECT_USER_DATA)? {
            log::info!("Modpack share aborted: data collection is disabled");
            return Err(ErrorCode::DataSharingRequired.into());
        }
        let submission = QuadrantShareSubmission {
            hardware_id: settings_store.get(&settings::HARDWARE_ID)?,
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

    /// Resolves a share code into an installed modpack manifest, which spends one
    /// of its uses.
    pub async fn get_quadrant_share_modpack(&self, code: &str) -> Result<InstalledModpack> {
        self.shared_modpack(code, false).await
    }

    /// The modpack behind a share code, only to look at.
    pub async fn preview_shared_modpack(&self, code: &str) -> Result<InstalledModpack> {
        self.shared_modpack(code, true).await
    }

    async fn shared_modpack(&self, code: &str, only_looks: bool) -> Result<InstalledModpack> {
        // Whoever has the code can read the modpack, so it stays out of the log.
        log::info!("Fetching a shared modpack");
        let mut request = self
            .request(&HTTP_CLIENT, Method::GET, "quadrant/share/get")
            .header("Authorization", &self.app.api_key)
            .query(&[("code", code)]);
        if only_looks {
            request = request.header(PREVIEW_HEADER, "1");
        }
        // The error would say the address, which has the code in it.
        let response = request.send().await.map_err(reqwest::Error::without_url)?;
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
        test_support::MemorySettings,
    };
    use httpmock::Method::{GET, POST};
    use serde_json::json;

    fn sharing_allowed() -> MemorySettings {
        MemorySettings::with(json!({ "collectUserData": true, "hardwareId": "hw-123" }))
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
            server: None,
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
            .share_modpack_raw(&sharing_allowed(), &installed_modpack())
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
    async fn only_looking_at_a_share_says_so() {
        let server = Api::start();
        let config = serde_json::to_string(&installed_modpack()).unwrap();
        let answer = json!({ "code": 1234567, "mod_config": config });
        let looks = server.mock(|when, then| {
            when.method(GET)
                .path("/quadrant/share/get")
                .query_param("code", "1234567")
                .header("authorization", "test-api-key")
                .header("x-quadrant-share-preview", "1");
            then.status(200).json_body(answer.clone());
        });
        let secrets = MemorySecrets::default();
        let client = client(&secrets);
        let pack = client.preview_shared_modpack("1234567").await.unwrap();
        assert_eq!(pack.name, "Test Pack");
        assert_eq!(looks.calls(), 1);
        assert!(client.get_quadrant_share_modpack("1234567").await.is_err());
    }

    #[tokio::test]
    async fn a_share_code_is_in_no_error() {
        let _server = Api::start();
        // Nobody listens there.
        unsafe { std::env::set_var("QUADRANT_API_BASE_URL", "http://127.0.0.1:1") };
        let secrets = MemorySecrets::default();
        let client = client(&secrets);
        for error in [
            client.preview_shared_modpack("7654321").await.unwrap_err(),
            client
                .get_quadrant_share_modpack("7654321")
                .await
                .unwrap_err(),
        ] {
            let text = format!("{error:#} {error:?}");
            assert!(!text.contains("7654321"), "{text}");
            assert_eq!(ErrorCode::classify(&error), Some(ErrorCode::Network));
        }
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
            .share_modpack_raw(&sharing_allowed(), &installed_modpack())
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
