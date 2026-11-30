//! Core TUI application state (`AppState`), presentation state (`UiState`), and navigation.

mod navigation;
mod types;
mod ui_state;

use std::{collections::HashMap, sync::Mutex};

use bitefoundry_html::NativeHtmlServer;
use tokio::sync::mpsc;

use crate::{
    auth::AuthManager,
    config::AppConfig,
    img_preview::RenderedTerminalImage,
    models::{NotionDatabase, NotionPage, NotionPageDetail, NotionPageSummary, NotionUser},
    notion::NotionClient,
    storage::Storage,
    sync::SyncController,
};

pub use self::{
    types::{
        BoardColumn, CanvasView, Focus, NarrowPane, NavTarget, NotionDragPayload, NotionDropTarget,
        PendingPixelGraphic, SidebarItem, UiMsg, VisibleBlock, SIDEBAR_MAX_TREE_DEPTH,
    },
    ui_state::UiState,
};

pub struct AppState {
    pub config: AppConfig,
    pub auth: AuthManager,
    pub client: NotionClient,
    pub storage: Storage,
    pub sync_ctrl: SyncController,
    pub ui_tx: mpsc::UnboundedSender<UiMsg>,
    /// Tells the sync supervisor to rebind to another workspace's cache. Unset when the app
    /// runs without a supervisor.
    pub workspace_switch_tx: Option<mpsc::UnboundedSender<String>>,
    /// The workspace switched to in this session. Tree updates of any other workspace are
    /// late results of the previous one and are dropped.
    pub expected_workspace_id: Option<String>,
    pub workspace_id: String,
    pub workspace_name: String,
    pub current_user: Option<NotionUser>,
    pub pages: Vec<NotionPageSummary>,
    pub pages_gen: u64,
    pub databases: Vec<NotionDatabase>,
    pub dbs_gen: u64,
    pub blocks_gen: u64,
    pub(super) sidebar_cache: Mutex<Option<super::views::CachedSidebarItems>>,
    pub block_owner_pages: HashMap<String, String>,
    pub child_page_positions: HashMap<String, i64>,
    pub active_view: CanvasView,
    pub active_page_id: Option<String>,
    pub active_page_detail: Option<NotionPageDetail>,
    pub active_database_id: Option<String>,
    /// Monotonic epoch bumped whenever `active_page_id` or `active_database_id` changes,
    /// allowing `LayoutSnapshot` in `src/tui.rs` to remain `Copy` without cloning IDs.
    pub active_item_epoch: u64,
    pub active_database_rows: Vec<NotionPage>,
    /// The last sync read only the first rows of the active database.
    pub active_database_rows_truncated: bool,
    /// Rows the latest read of the active database returned (its row limit when truncated).
    pub active_database_rows_fetched: usize,
    pub nav_stack: Vec<NavTarget>,
    pub syncing: bool,
    pub sync_summary: String,
    pub image_cache: HashMap<String, RenderedTerminalImage>,
    pub(super) image_cache_bytes: usize,
    pub html_server: NativeHtmlServer,
}

impl AppState {
    pub fn new(
        config: AppConfig,
        auth: AuthManager,
        client: NotionClient,
        storage: Storage,
        sync_ctrl: SyncController,
        ui_tx: mpsc::UnboundedSender<UiMsg>,
    ) -> Self {
        let workspace_name = config
            .active_profile()
            .map(|p| p.display_name().to_string())
            .unwrap_or_else(|| config.effective_workspace_name(None));
        let workspace_id = config
            .active_profile()
            .map(|p| p.effective_workspace_id().to_string())
            .unwrap_or_else(|| config.effective_workspace_name(None));
        Self {
            config,
            auth,
            client,
            storage,
            sync_ctrl,
            ui_tx,
            workspace_switch_tx: None,
            expected_workspace_id: None,
            workspace_id,
            workspace_name,
            current_user: None,
            pages: Vec::new(),
            pages_gen: 0,
            databases: Vec::new(),
            dbs_gen: 0,
            blocks_gen: 0,
            sidebar_cache: Mutex::new(None),
            block_owner_pages: HashMap::new(),
            child_page_positions: HashMap::new(),
            active_view: CanvasView::Page,
            active_page_id: None,
            active_page_detail: None,
            active_database_id: None,
            active_item_epoch: 0,
            active_database_rows: Vec::new(),
            active_database_rows_truncated: false,
            active_database_rows_fetched: 0,
            nav_stack: Vec::new(),
            syncing: false,
            sync_summary: "Ready".to_string(),
            image_cache: HashMap::new(),
            image_cache_bytes: 0,
            html_server: NativeHtmlServer::new(),
        }
    }

    pub fn clear_image_cache(&mut self) {
        self.image_cache.clear();
        self.image_cache_bytes = 0;
    }

    pub fn bump_pages_gen(&mut self) {
        self.pages_gen = self.pages_gen.wrapping_add(1);
    }

    pub fn bump_dbs_gen(&mut self) {
        self.dbs_gen = self.dbs_gen.wrapping_add(1);
    }

    pub fn bump_blocks_gen(&mut self) {
        self.blocks_gen = self.blocks_gen.wrapping_add(1);
    }

    pub fn set_active_page_id(&mut self, page_id: Option<String>) {
        if self.active_page_id != page_id {
            self.active_page_id = page_id;
            self.active_item_epoch = self.active_item_epoch.wrapping_add(1);
        }
    }

    pub fn set_active_database_id(&mut self, database_id: Option<String>) {
        if self.active_database_id != database_id {
            self.active_database_id = database_id;
            self.active_item_epoch = self.active_item_epoch.wrapping_add(1);
        }
    }
}
