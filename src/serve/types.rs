//! Query and JSON request body types for the local HTTP API (`notion serve`).

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Default, Deserialize)]
pub(super) struct SearchParams {
    pub q: String,
    #[serde(default)]
    pub remote: bool,
    #[serde(default)]
    pub offline: bool,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct PagesListParams {
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub refresh: bool,
    #[serde(default)]
    pub offline: bool,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct OfflineParams {
    #[serde(default)]
    pub offline: bool,
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct PageGetParams {
    #[serde(default)]
    pub offline: bool,
    #[serde(default)]
    pub refresh: bool,
    #[serde(default)]
    pub fields: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct CreatePageBody {
    pub parent_id: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub markdown: Option<String>,
    #[serde(default)]
    pub parent_is_database: bool,
    #[serde(default)]
    pub properties: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct PatchPageBody {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub archived: Option<bool>,
    #[serde(default)]
    pub properties: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct AppendBlocksBody {
    pub markdown: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct ReplaceMarkdownBody {
    pub markdown: String,
    /// Page `last_edited_time` the caller read; a different remote time answers 409.
    #[serde(default)]
    pub if_last_edited_time: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct DeleteBlockParams {
    /// Block `last_edited_time` the caller read; a different remote time answers 409.
    #[serde(default)]
    pub if_last_edited_time: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct PatchBlockBody {
    #[serde(default)]
    pub block_type: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub checked: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct QueryDbBody {
    #[serde(default)]
    pub filter: Option<Value>,
    #[serde(default)]
    pub sorts: Option<Value>,
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// `next_cursor` from the previous response.
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub offline: bool,
}

#[derive(Debug, Deserialize)]
pub(super) struct CreateDbItemBody {
    pub title: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub properties: Option<Value>,
    #[serde(default)]
    pub body: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct AddCommentBody {
    pub text: String,
    #[serde(default)]
    pub discussion_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct SyncParams {
    /// `?full=true` rescans the whole workspace instead of stopping at the last sync point.
    #[serde(default)]
    pub full: bool,
}

fn default_limit() -> usize {
    50
}
