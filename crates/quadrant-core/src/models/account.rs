//! What the account's features and the rest of the crate both name.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};

/// Another Quadrant ID, as its owner lets others see it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Person {
    /// What they are found by.
    pub username: String,
    pub display_name: String,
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
    /// What it says, as text or JSON, which
    /// [`Notice`](crate::account::notice::Notice) reads.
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

/// Response returned after sharing a modpack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuadrantShareSubmissionResponse {
    /// Share code returned by the backend.
    pub code: i32,
    /// Remaining number of allowed uses for the share submission.
    pub uses_left: i64,
}

/// Which cloud modpack a local one is a copy of, and as of when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudLink {
    pub modpack_id: String,
    pub synced_at: DateTime<Utc>,
}
