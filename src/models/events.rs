use serde::{Deserialize, Serialize};

use super::{
    NotionComment, NotionDatabase, NotionPage, NotionPageDetail, NotionPageSummary, NotionUser,
};

/// Search hit returned by SQLite FTS5 / LIKE fallback or remote Notion search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotionSearchHit {
    pub id: String,
    pub workspace_id: String,
    /// `"page"` or `"database"`.
    pub item_type: String,
    pub title: String,
    pub icon: Option<String>,
    pub snippet: String,
    pub url: String,
    pub last_edited_time: Option<String>,
}

/// Result returned by `notion download` CLI and `download_media` MCP tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadedMedia {
    pub ok: bool,
    pub path: String,
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub is_image: bool,
}

/// Inline image staging metadata (used by composer clipboard paste).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineImageUpload {
    pub temp_id: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub file_name: Option<String>,
}

/// Database view mode in the Notion TUI (`1 Table`, `2 Board`, `3 List`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseViewMode {
    #[default]
    Table,
    Board,
    List,
}

impl DatabaseViewMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Table => "Table",
            Self::Board => "Board",
            Self::List => "List",
        }
    }
}

/// Database sort mode in TUI (`s` cycles).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseSortMode {
    #[default]
    LastEditedDesc,
    LastEditedAsc,
    TitleAsc,
    TitleDesc,
    StatusAsc,
}

impl DatabaseSortMode {
    pub fn next(self) -> Self {
        match self {
            Self::LastEditedDesc => Self::LastEditedAsc,
            Self::LastEditedAsc => Self::TitleAsc,
            Self::TitleAsc => Self::TitleDesc,
            Self::TitleDesc => Self::StatusAsc,
            Self::StatusAsc => Self::LastEditedDesc,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LastEditedDesc => "Edited ↓",
            Self::LastEditedAsc => "Edited ↑",
            Self::TitleAsc => "Title A-Z",
            Self::TitleDesc => "Title Z-A",
            Self::StatusAsc => "Status",
        }
    }
}

/// Events published by the background sync engine / IPC daemon to the TUI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum CoreEvent {
    ProfileLoaded(NotionUser),
    WorkspaceTreeUpdated {
        workspace_id: String,
        pages: Vec<NotionPageSummary>,
        databases: Vec<NotionDatabase>,
    },
    PageDetailUpdated(Box<NotionPageDetail>),
    DatabaseRowsUpdated {
        database_id: String,
        database: Option<NotionDatabase>,
        rows: Vec<NotionPage>,
        /// The database has more rows than `rows` holds. Absent in events from older daemons.
        #[serde(default)]
        rows_truncated: bool,
    },
    CommentsUpdated {
        page_id: String,
        comments: Vec<NotionComment>,
    },
    SyncStateChanged {
        busy: bool,
        summary: String,
    },
    SyncError(String),
}
