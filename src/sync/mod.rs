//! Background Notion workspace sync engine (`src/sync/`):
//! - Syncs workspace tree (pages & databases via `POST /v1/search`) into SQLite WAL + FTS5
//! - Polls active page (blocks + comments) or active database rows based on TUI `FocusTarget`
//! - Exposes `SyncController` for on-demand refresh nudges and clean shutdown.

mod active;
mod detail;
mod digest;
mod engine;
mod engine_tasks;
mod prefetch;
mod reconcile;
mod workspace_tree;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};

pub(crate) use crate::models::page_semantically_equal;
pub use detail::{
    sync_database_rows, sync_page_body, sync_page_detail, sync_page_detail_force,
    sync_page_detail_with_mode, EXPLICIT_DATABASE_ROW_LIMIT, TUI_DATABASE_ROW_LIMIT,
};
#[cfg(test)]
use digest::compute_next_active_delay;
pub(crate) use digest::{database_semantically_equal, page_detail_semantically_equal};
pub use engine::spawn_sync_engine;
pub(crate) use workspace_tree::sync_workspace_tree_summaries;
pub use workspace_tree::{
    sync_workspace_tree, sync_workspace_tree_with_options,
    sync_workspace_tree_with_options_for_workspace, workspace_cache_complete,
};

/// Controls whether `sync_page_detail` may reuse cached blocks/comments when
/// `detail_synced_edited_time` matches the server's `last_edited_time`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailSyncMode {
    /// Reuse cached body when `detail_synced_edited_time == page.last_edited_time`.
    Conditional,
    /// Fetch blocks and comments directly regardless of parent `last_edited_time`.
    Force,
}

/// Active TUI target used to prioritize background sync polling.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusTarget {
    pub page_id: Option<String>,
    pub database_id: Option<String>,
}

/// On-demand sync commands accepted by the sync engine and IPC daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncCommand {
    RefreshAll,
    RefreshTree,
    RefreshPage { page_id: String },
    RefreshDatabase { database_id: String },
    NotifyUserActivity,
    Shutdown,
}

#[derive(Clone)]
pub struct SyncController {
    focus_tx: watch::Sender<FocusTarget>,
    cmd_tx: mpsc::UnboundedSender<SyncCommand>,
}

impl SyncController {
    pub fn from_channels(
        focus_tx: watch::Sender<FocusTarget>,
        cmd_tx: mpsc::UnboundedSender<SyncCommand>,
    ) -> Self {
        Self { focus_tx, cmd_tx }
    }

    pub fn set_focus(&self, target: FocusTarget) {
        let _ = self.focus_tx.send(target);
    }

    pub fn request(&self, cmd: SyncCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn notify_activity(&self) {
        self.request(SyncCommand::NotifyUserActivity);
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SyncOutcome {
    /// Objects received from Notion Search and upserted in this run.
    pub fetched: usize,
}
