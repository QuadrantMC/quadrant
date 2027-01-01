use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Whose favorites and notes this computer syncs, which outlasts signing out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LibraryOf {
    /// The account that was synced last. Empty if none was.
    pub account: String,
    /// The sign-in during which the user turned syncing on. What is here may go
    /// to that account, whoever it is.
    pub asked: Option<String>,
    pub why_off: Option<WhyOff>,
}

/// Why Quadrant turned syncing off by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WhyOff {
    /// Another account was synced here before.
    OtherAccount,
    /// The user deleted everything from the account.
    Cleared,
}

impl From<LibraryOf> for Value {
    fn from(of: LibraryOf) -> Self {
        json!(of)
    }
}
