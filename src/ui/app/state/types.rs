//! Shared TUI state enums, view models, and asynchronous UI messages.

use std::sync::Arc;

use ratatui::layout::Rect;

use crate::{
    img_preview::{RenderedTerminalImage, TerminalImageProtocol},
    models::{
        NotionBlock, NotionColor, NotionComment, NotionDatabase, NotionPage, NotionPageDetail,
        NotionPageSummary,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    Sidebar,
    Canvas,
    Comments,
    Overlay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NarrowPane {
    Sidebar,
    #[default]
    Canvas,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CanvasView {
    #[default]
    Page,
    Database,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavTarget {
    Page(String),
    Database(String),
}

#[derive(Debug, Clone)]
pub struct PendingPixelGraphic {
    pub cache_key: String,
    pub rect: Rect,
    pub protocol: TerminalImageProtocol,
    /// Optional pre-encoded escape sequence payload (used by `HtmlPreviewOverlay` inline graphics
    /// whose rendered images live in the overlay's own cache rather than `app.image_cache`).
    pub payload: Option<Arc<str>>,
}

/// Deepest WORKSPACE tree level the sidebar lists. The visited set already breaks parent cycles;
/// this only bounds pathological nesting, so real page trees are never silently cut off.
pub const SIDEBAR_MAX_TREE_DEPTH: usize = 20;

#[derive(Debug, Clone)]
pub struct SidebarItem {
    pub id: String,
    pub label: String,
    pub icon: String,
    pub depth: usize,
    pub is_database: bool,
    pub is_section_header: bool,
    pub collapsible: bool,
    pub collapsed: bool,
    pub is_favorite: bool,
    pub archived: bool,
}

#[derive(Debug, Clone)]
pub struct VisibleBlock {
    pub block: NotionBlock,
    pub depth: usize,
    pub is_toggle_open: bool,
    pub numbered_index: usize,
}

#[derive(Debug, Clone)]
pub struct BoardColumn {
    pub property_name: String,
    pub property_type: String,
    pub label: String,
    pub color: NotionColor,
    pub cards: Vec<NotionPage>,
    pub is_synthetic: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotionDragPayload {
    SidebarPage {
        page_id: String,
        title: String,
        current_parent_id: Option<String>,
    },
    BoardCard {
        col: usize,
        row: usize,
        page_id: String,
        title: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotionDropTarget {
    SidebarParentPage { page_id: String, title: String },
    WorkspaceRoot,
    BoardColumn { col: usize, title: String },
}

pub enum UiMsg {
    StartLocalBootstrap,
    DaemonAttached {
        pid: Option<u32>,
        sync_busy: bool,
    },
    DaemonDetached,
    PageRefreshed {
        detail: Box<NotionPageDetail>,
        seq: u64,
        task_label: &'static str,
    },
    TodoToggleFailed {
        page_id: String,
        block_id: String,
        revert_checked: bool,
        error: String,
    },
    PageEdited {
        page_id: String,
        generation: u64,
        synced_markdown: String,
        detail: Box<NotionPageDetail>,
    },
    PageEditFailed {
        page_id: String,
        generation: u64,
        error: String,
        edited_markdown: String,
    },
    CreatePageFailed {
        draft_key: (String, crate::ui::overlays::notion_form::NotionFormMode),
        title: String,
        body: String,
        error: String,
    },
    CommentSendFailed {
        page_id: String,
        text: String,
        error: String,
    },
    AppendFailed {
        text: String,
        page_id: String,
        error: String,
    },
    PageCreated {
        page: NotionPage,
        preview_detail: Option<Box<NotionPageDetail>>,
    },
    WorkspaceTreeRefreshed {
        workspace_id: String,
        pages: Vec<NotionPageSummary>,
        databases: Vec<NotionDatabase>,
        task_label: &'static str,
        toast: String,
    },
    PageArchived(String),
    MediaUrlRefreshed {
        page_id: String,
        block_id: String,
        url: String,
    },
    CommentAdded {
        page_id: String,
        comment: NotionComment,
    },
    BoardCardMoved {
        database_id: String,
        updated: NotionPage,
        column_label: String,
    },
    BoardCardMoveFailed {
        database_id: String,
        prev_col: usize,
        prev_row: usize,
        error: String,
    },
    PageMoved {
        page_id: String,
        page_title: String,
        target_label: String,
    },
    PageMoveFailed {
        page_id: String,
        prev_parent_type: String,
        prev_parent_id: Option<String>,
        error: String,
    },
    WorkspaceSwitched {
        name: String,
        workspace_id: String,
    },
    ImageRendered {
        cache_key: String,
        rendered: Box<RenderedTerminalImage>,
    },
    ImagePreviewFailed {
        seq: u64,
        error: String,
    },
    HtmlPreviewLoaded {
        seq: u64,
        title: String,
        html: String,
        mime: Option<String>,
    },
    HtmlServed {
        url: String,
    },
    TaskDone {
        label: String,
        toast: String,
    },
    TaskFailed {
        label: String,
        error: String,
    },
    BlockChildrenHydrated {
        page_id: String,
        block_id: String,
        children: Vec<NotionBlock>,
    },
    BlockChildrenHydrationFailed {
        block_id: String,
        error: String,
    },
}
