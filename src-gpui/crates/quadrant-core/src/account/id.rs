//! The signed-in account and its notifications.

use reqwest::Method;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;

use super::client::{AccountClient, json};
use crate::{Result, ports::SecretStore};

/// The most notifications the API puts on one page.
const NOTIFICATION_PAGE_SIZE: &str = "500";
const NOTIFICATIONS_FROM_THE_START: &str = "1970-01-01T00:00:00Z";

/// Account profile returned by the Quadrant backend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountInfo {
    /// Stable account identifier.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Email address associated with the account.
    pub email: String,
    /// Maximum synced modpack quota for the account.
    pub quadrant_sync_limit: i32,
    /// Maximum share quota for the account.
    pub quadrant_share_limit: i32,
    /// Login or username.
    pub login: String,
    /// Current notification list. Quadrant ID sends `null` to a token without
    /// a notifications scope.
    #[serde(default, deserialize_with = "deserialize_null_as_empty")]
    pub notifications: Vec<Notification>,
    /// Whether the account may upload mods. Servers from before uploads
    /// don't send it.
    #[serde(default)]
    pub can_upload_mods: bool,
}

fn deserialize_null_as_empty<'de, D, T>(deserializer: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

/// Account notification returned by the Quadrant backend.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Notification {
    /// Stable notification identifier.
    pub notification_id: String,
    /// Owning user identifier.
    pub user_id: String,
    /// Backend notification category when available.
    #[serde(default)]
    pub notification_type: Option<String>,
    /// Stable resource identifier when available.
    #[serde(default)]
    pub resource_id: Option<String>,
    /// Human-readable notification message as a JSON string.
    pub message: String,
    /// RFC3339 creation timestamp for new APIs, or a normalized string from legacy payloads.
    #[serde(deserialize_with = "deserialize_notification_created_at")]
    pub created_at: String,
    /// Creation timestamp in seconds since the Unix epoch.
    #[serde(default, deserialize_with = "deserialize_notification_created_at_unix")]
    pub created_at_unix: i64,
    /// Whether the notification has been marked as read.
    pub read: bool,
}

impl Notification {
    /// Its id and its time, which tell it from all others. The id alone doesn't:
    /// the API keeps one notification per modpack, and each push gives it another
    /// time and message.
    pub fn version(&self) -> (String, String) {
        (self.notification_id.clone(), self.created_at.clone())
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum NotificationCreatedAt {
    String(String),
    Integer(i64),
}

fn deserialize_notification_created_at<'de, D>(
    deserializer: D,
) -> std::result::Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let created_at = NotificationCreatedAt::deserialize(deserializer)?;
    Ok(match created_at {
        NotificationCreatedAt::String(value) => value,
        NotificationCreatedAt::Integer(value) => value.to_string(),
    })
}

fn deserialize_notification_created_at_unix<'de, D>(
    deserializer: D,
) -> std::result::Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        Integer(i64),
        String(String),
        Null,
    }

    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Integer(value) => Ok(value),
        Value::String(value) => Ok(value.parse::<i64>().unwrap_or_default()),
        Value::Null => Ok(0),
    }
}

#[derive(Deserialize)]
struct NotificationPage {
    notifications: Vec<Notification>,
    has_more: bool,
    next_since: Option<String>,
    next_after_id: Option<String>,
}

/// Persisted notification cursor.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct NotificationCursor {
    pub created_at: Option<String>,
    pub notification_id: Option<String>,
}

/// WebSocket frame emitted by the notification backend.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum NotificationWsFrame {
    Connected {
        server_time: String,
    },
    Notification {
        delivery: String,
        notification: Notification,
    },
    ReplayComplete {
        count: usize,
        truncated: bool,
    },
    Error {
        error: String,
    },
    /// Any event type this client does not understand. Callers should ignore
    /// it rather than tearing down the connection.
    #[serde(other)]
    Unknown,
}

impl<S: SecretStore> AccountClient<S> {
    pub async fn get_account_info(&self) -> Result<AccountInfo> {
        json(
            self.send(Method::GET, "account/info/get", |request| request)
                .await?,
        )
        .await
    }

    /// Every notification after `cursor`, oldest first, and the cursor to ask
    /// for the next ones with.
    pub async fn get_notifications_since(
        &self,
        mut cursor: NotificationCursor,
    ) -> Result<(Vec<Notification>, NotificationCursor)> {
        let mut notifications = Vec::new();
        loop {
            let page = self.get_notification_page(&cursor).await?;
            if let Some(last) = page.notifications.last() {
                cursor = NotificationCursor {
                    created_at: Some(last.created_at.clone()),
                    notification_id: Some(last.notification_id.clone()),
                };
            }
            notifications.extend(page.notifications);
            if !page.has_more {
                return Ok((notifications, cursor));
            }
            cursor.created_at = page.next_since.or(cursor.created_at);
            cursor.notification_id = page.next_after_id.or(cursor.notification_id);
        }
    }

    async fn get_notification_page(&self, cursor: &NotificationCursor) -> Result<NotificationPage> {
        let since = cursor.created_at.as_deref();
        let mut query = vec![
            ("since", since.unwrap_or(NOTIFICATIONS_FROM_THE_START)),
            ("limit", NOTIFICATION_PAGE_SIZE),
            ("modpack_sync", "true"),
        ];
        query.extend(cursor.notification_id.as_deref().map(|id| ("after_id", id)));
        json(
            self.send(Method::GET, "account/notifications/get", |request| {
                request.query(&query)
            })
            .await?,
        )
        .await
    }

    pub async fn read_notification(&self, notification_id: &str) -> Result<()> {
        log::info!("Marking notification {notification_id} as read");
        self.send_json(
            Method::POST,
            "account/notifications/read",
            &json!({ "notification_id": notification_id }),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::client::testing::{Api, MemorySecrets, client};
    use httpmock::Method::{GET, POST};

    #[test]
    fn account_info_without_a_notifications_scope_parses() {
        let info: AccountInfo = serde_json::from_value(serde_json::json!({
            "id": "user-1",
            "name": "Me",
            "login": "me",
            "email": "",
            "quadrant_sync_limit": 3,
            "quadrant_share_limit": 5,
            "otp_enabled": null,
            "email_notifications_enabled": true,
            "notifications": null,
            "groups": []
        }))
        .unwrap();
        assert!(info.notifications.is_empty());
        assert_eq!(info.email, "");
        assert!(!info.can_upload_mods);
    }

    #[test]
    fn account_info_reads_the_upload_privilege() {
        let info: AccountInfo = serde_json::from_value(serde_json::json!({
            "id": "user-1",
            "name": "Me",
            "login": "me",
            "email": "",
            "quadrant_sync_limit": 3,
            "quadrant_share_limit": 5,
            "can_upload_mods": true
        }))
        .unwrap();
        assert!(info.can_upload_mods);
    }

    #[tokio::test]
    async fn reading_a_notification_refreshes_an_expired_token() {
        let server = Api::start();
        let expired = server.mock(|when, then| {
            when.method(POST)
                .path("/account/notifications/read")
                .header("authorization", "Bearer access");
            then.status(401).body("Invalid or expired session");
        });
        let refresh = server.mock(|when, then| {
            when.method(POST)
                .path("/oauth2/token")
                .body_includes("refresh_token=refresh");
            then.status(200).json_body(serde_json::json!({
                "access_token": "new-access",
                "token_type": "Bearer",
                "expires_in": 3600,
                "scope": "profile:read sync:read notifications:read"
            }));
        });
        let read = server.mock(|when, then| {
            when.method(POST)
                .path("/account/notifications/read")
                .header("authorization", "Bearer new-access")
                .json_body(serde_json::json!({ "notification_id": "n1" }));
            then.status(200).body("READ.");
        });
        client(&MemorySecrets::signed_in())
            .read_notification("n1")
            .await
            .unwrap();

        expired.assert();
        refresh.assert();
        read.assert();
    }

    fn notification(id: &str, ts: &str, unix: i64) -> Notification {
        Notification {
            notification_id: id.to_string(),
            user_id: "user-1".to_string(),
            notification_type: Some("invite_to_sync".to_string()),
            resource_id: None,
            message: "{\"simple_message\":\"hi\"}".to_string(),
            created_at: ts.to_string(),
            created_at_unix: unix,
            read: false,
        }
    }

    #[tokio::test]
    async fn notifications_are_asked_for_from_the_cursor() {
        let server = Api::start();

        let _mock = server.mock(|when, then| {
            when.method(GET)
                .path("/account/notifications/get")
                .header("authorization", "Bearer access")
                .query_param("since", "2026-03-20T00:00:00Z")
                .query_param("after_id", "cursor-1")
                .query_param("limit", "500")
                .query_param("modpack_sync", "true");
            then.status(200).json_body_obj(&serde_json::json!({
                "notifications": [],
                "has_more": false,
                "next_since": null,
                "next_after_id": null
            }));
        });

        let cursor = NotificationCursor {
            created_at: Some("2026-03-20T00:00:00Z".to_string()),
            notification_id: Some("cursor-1".to_string()),
        };
        let (notifications, next) = client(&MemorySecrets::signed_in())
            .get_notifications_since(cursor.clone())
            .await
            .unwrap();

        assert!(notifications.is_empty());
        assert_eq!(next, cursor);
    }

    #[tokio::test]
    async fn notifications_are_read_to_the_last_page() {
        let server = Api::start();

        let _page_one = server.mock(|when, then| {
            when.method(GET)
                .path("/account/notifications/get")
                .query_param("since", "2026-03-20T00:00:00Z")
                .query_param("limit", "500")
                .query_param("modpack_sync", "true");
            then.status(200).json_body_obj(&serde_json::json!({
                "notifications": [notification("n1", "2026-03-20T10:00:00Z", 1)],
                "has_more": true,
                "next_since": "2026-03-20T10:00:00Z",
                "next_after_id": "n1"
            }));
        });

        let _page_two = server.mock(|when, then| {
            when.method(GET)
                .path("/account/notifications/get")
                .query_param("since", "2026-03-20T10:00:00Z")
                .query_param("after_id", "n1")
                .query_param("limit", "500")
                .query_param("modpack_sync", "true");
            then.status(200).json_body_obj(&serde_json::json!({
                "notifications": [notification("n2", "2026-03-20T10:15:30.123Z", 2)],
                "has_more": false,
                "next_since": "2026-03-20T10:15:30.123Z",
                "next_after_id": "n2"
            }));
        });

        let (notifications, cursor) = client(&MemorySecrets::signed_in())
            .get_notifications_since(NotificationCursor {
                created_at: Some("2026-03-20T00:00:00Z".to_string()),
                notification_id: None,
            })
            .await
            .unwrap();

        assert_eq!(notifications.len(), 2);
        assert_eq!(
            cursor.created_at.as_deref(),
            Some("2026-03-20T10:15:30.123Z")
        );
        assert_eq!(cursor.notification_id.as_deref(), Some("n2"));
    }

    #[test]
    fn websocket_frames_deserialize() {
        let connected: NotificationWsFrame = serde_json::from_str(
            r#"{"event":"connected","server_time":"2026-03-20T10:20:00.000Z"}"#,
        )
        .unwrap();
        assert!(matches!(connected, NotificationWsFrame::Connected { .. }));

        let replay: NotificationWsFrame = serde_json::from_str(
            r#"{"event":"notification","delivery":"replay","notification":{"notification_id":"n1","user_id":"u1","message":"{\"simple_message\":\"x\"}","created_at":"2026-03-20T10:15:30.123Z","created_at_unix":1774001730,"read":false}}"#,
        )
        .unwrap();
        assert!(matches!(replay, NotificationWsFrame::Notification { .. }));

        let replay_complete: NotificationWsFrame =
            serde_json::from_str(r#"{"event":"replay_complete","count":100,"truncated":true}"#)
                .unwrap();
        assert!(matches!(
            replay_complete,
            NotificationWsFrame::ReplayComplete {
                truncated: true,
                ..
            }
        ));

        let error: NotificationWsFrame =
            serde_json::from_str(r#"{"event":"error","error":"lagged"}"#).unwrap();
        assert!(matches!(error, NotificationWsFrame::Error { .. }));
    }

    #[test]
    fn unknown_notification_frames_deserialize_without_error() {
        let frame: NotificationWsFrame =
            serde_json::from_str(r#"{"event":"heartbeat","server_time":"now"}"#).unwrap();
        assert_eq!(frame, NotificationWsFrame::Unknown);
        let known: NotificationWsFrame =
            serde_json::from_str(r#"{"event":"connected","server_time":"now"}"#).unwrap();
        assert_eq!(
            known,
            NotificationWsFrame::Connected {
                server_time: "now".to_string()
            }
        );
    }
}
