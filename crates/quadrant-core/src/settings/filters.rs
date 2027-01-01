use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The filters Search was left with, for this app and the Tauri app. A word
/// a reader doesn't know counts as no choice.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedFilters {
    /// `Mod`, `ResourcePack` or `ShaderPack`, which older versions saved as
    /// `Shader`.
    pub content_type: String,
    /// A [`SortBy::value`](crate::providers::SortBy::value).
    pub sort_by: String,
    /// `any` for every version.
    pub version: String,
    /// Empty for every loader.
    pub loader: String,
    /// The [keys](crate::search::MergedCategory::key) of the picked categories.
    pub selected: Vec<String>,
    pub open_source: bool,
    /// The modpack results install into, empty for none.
    pub target_modpack: String,
    pub filters_collapsed: bool,
}

impl From<SavedFilters> for Value {
    fn from(filters: SavedFilters) -> Self {
        json!(filters)
    }
}
