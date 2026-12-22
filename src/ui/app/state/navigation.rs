//! `AppState` navigation, cached startup hydration, and selection clamping.

use crate::{
    models::{NotionDatabase, NotionPage, NotionPageDetail, NotionPageSummary},
    sync::{FocusTarget, SyncCommand},
};

use super::{AppState, CanvasView, Focus, NavTarget, UiState};

impl AppState {
    pub fn reload_page_parent_hints(&mut self) {
        if let Ok((owners, positions)) = self.storage.load_page_parent_hints(&self.workspace_id) {
            self.block_owner_pages = owners;
            self.child_page_positions = positions;
            self.bump_pages_gen();
        }
    }

    pub fn load_cached_initial(&mut self) {
        if let Ok(pages) = self.storage.list_page_summaries(&self.workspace_id) {
            self.pages = pages;
            self.bump_pages_gen();
        }
        if let Ok(dbs) = self.storage.list_databases(&self.workspace_id) {
            self.databases = dbs;
            self.bump_dbs_gen();
        }
        self.reload_page_parent_hints();
        if self.active_page_id.is_none() && self.active_database_id.is_none() {
            if let Some(first_page) = self.pages.iter().find(|p| !p.archived).cloned() {
                self.active_view = CanvasView::Page;
                self.set_active_page_id(Some(first_page.id.clone()));
                self.active_page_detail = self
                    .storage
                    .load_page_detail(&self.workspace_id, &first_page.id)
                    .ok()
                    .flatten();
                self.bump_blocks_gen();
                self.sync_ctrl.set_focus(FocusTarget {
                    page_id: Some(first_page.id),
                    database_id: None,
                });
            } else if let Some(first_db) = self.databases.first().cloned() {
                self.active_view = CanvasView::Database;
                self.set_active_database_id(Some(first_db.id.clone()));
                self.active_database_rows = self
                    .storage
                    .list_database_rows(&self.workspace_id, &first_db.id)
                    .unwrap_or_default();
                self.sync_ctrl.set_focus(FocusTarget {
                    page_id: None,
                    database_id: Some(first_db.id),
                });
            }
        }
    }

    pub fn active_database(&self) -> Option<&NotionDatabase> {
        let id = self.active_database_id.as_deref()?;
        self.databases.iter().find(|d| d.id == id)
    }

    /// Requests a direct refresh of the currently visible page or database.
    pub fn refresh_active_item(&self) {
        match self.active_view {
            CanvasView::Page => {
                if let Some(page_id) = self.active_page_id.clone() {
                    self.sync_ctrl.request(SyncCommand::RefreshPage { page_id });
                }
            }
            CanvasView::Database => {
                if let Some(database_id) = self.active_database_id.clone() {
                    self.sync_ctrl
                        .request(SyncCommand::RefreshDatabase { database_id });
                }
            }
        }
    }

    pub(in crate::ui::app) fn merge_page_summary(&mut self, page: &NotionPage) -> bool {
        if let Some(existing) = self.pages.iter_mut().find(|p| p.id == page.id) {
            let mut summary = NotionPageSummary::from(page);
            summary.is_favorite |= existing.is_favorite;
            let changed = *existing != summary;
            *existing = summary;
            if changed {
                self.bump_pages_gen();
            }
            changed
        } else {
            false
        }
    }

    pub fn open_page(&mut self, page_id: &str, ui: &mut UiState, push_history: bool) {
        let _ = self.try_open_page(page_id, ui, push_history);
    }

    pub fn try_open_page(&mut self, page_id: &str, ui: &mut UiState, push_history: bool) -> bool {
        if ui.block_editor.is_some() {
            self.commit_and_sync_block_editor(ui, true);
        }
        if ui.inline_editor.is_some() && !self.close_inline_editor_and_flush(ui) {
            ui.focus = Focus::Canvas;
            ui.warning("Resolve or discard inline edits (Esc x2) before switching pages");
            return false;
        }
        if push_history {
            self.push_current_to_nav_stack();
        }
        self.active_view = CanvasView::Page;
        if self.active_page_id.as_deref() != Some(page_id) {
            ui.stash_comment(self.active_page_id.as_ref());
        }
        self.set_active_page_id(Some(page_id.to_string()));
        ui.resume_comment(self.active_page_id.as_ref());
        // Baselines of pages left behind are re-captured on reopen; keep the ones a sync still needs.
        ui.page_confirmed_blocks.retain(|id, _| {
            id == page_id
                || ui.page_sync_in_flight.contains_key(id)
                || ui.pending_page_sync.contains_key(id)
        });
        ui.selected_block = 0;
        ui.canvas_scroll = 0;
        ui.canvas_follow_selected = false;
        ui.drag_selection.clear();

        if let Ok(Some(cached)) = self.storage.load_page_detail(&self.workspace_id, page_id) {
            self.active_page_detail = Some(cached);
        } else if let Some(p) = self.pages.iter().find(|p| p.id == page_id) {
            self.active_page_detail = Some(NotionPageDetail {
                page: NotionPage {
                    id: p.id.clone(),
                    workspace_id: p.workspace_id.clone(),
                    parent_type: p.parent_type.clone(),
                    parent_id: p.parent_id.clone(),
                    title: p.title.clone(),
                    icon: p.icon.clone(),
                    url: p.url.clone(),
                    archived: p.archived,
                    is_favorite: p.is_favorite,
                    last_edited_time: p.last_edited_time.clone(),
                    ..Default::default()
                },
                ..Default::default()
            });
        } else {
            self.active_page_detail = None;
        }
        self.bump_blocks_gen();
        self.clamp_canvas_selection(ui);
        self.sync_ctrl.set_focus(FocusTarget {
            page_id: Some(page_id.to_string()),
            database_id: None,
        });
        true
    }

    pub fn open_database(&mut self, database_id: &str, ui: &mut UiState, push_history: bool) {
        let _ = self.try_open_database(database_id, ui, push_history);
    }

    pub fn try_open_database(
        &mut self,
        database_id: &str,
        ui: &mut UiState,
        push_history: bool,
    ) -> bool {
        if ui.block_editor.is_some() {
            self.commit_and_sync_block_editor(ui, true);
        }
        if ui.inline_editor.is_some() && !self.close_inline_editor_and_flush(ui) {
            ui.focus = Focus::Canvas;
            ui.warning("Resolve or discard inline edits (Esc x2) before switching databases");
            return false;
        }
        if push_history {
            self.push_current_to_nav_stack();
        }
        if self.active_database_id.as_deref() != Some(database_id) {
            ui.db_filter.clear();
        }
        self.active_view = CanvasView::Database;
        ui.stash_comment(self.active_page_id.as_ref());
        self.set_active_page_id(None);
        self.active_page_detail = None;
        ui.comments_drawer_open = false;
        if ui.focus == Focus::Comments {
            ui.focus = Focus::Canvas;
        }
        self.set_active_database_id(Some(database_id.to_string()));
        ui.db_selected_row = 0;
        ui.drag_selection.clear();
        ui.db_board_col = 0;
        ui.db_board_row = 0;
        ui.canvas_scroll = 0;

        self.active_database_rows = self
            .storage
            .list_database_rows(&self.workspace_id, database_id)
            .unwrap_or_default();
        self.active_database_rows_truncated = false;
        self.active_database_rows_fetched = 0;
        self.clamp_db_selection(ui);
        self.sync_ctrl.set_focus(FocusTarget {
            page_id: None,
            database_id: Some(database_id.to_string()),
        });
        true
    }

    pub fn snap_sidebar_selection(&self, ui: &mut UiState) {
        let items = self.sidebar_items_cached(ui);
        if items.is_empty() {
            ui.sidebar_selected = 0;
            return;
        }
        let clamped = ui.sidebar_selected.min(items.len() - 1);
        if !items[clamped].is_section_header {
            ui.sidebar_selected = clamped;
            return;
        }
        if let Some(next) = ((clamped + 1)..items.len()).find(|&i| !items[i].is_section_header) {
            ui.sidebar_selected = next;
        } else if let Some(prev) = (0..clamped).rev().find(|&i| !items[i].is_section_header) {
            ui.sidebar_selected = prev;
        } else {
            ui.sidebar_selected = 0;
        }
    }

    pub fn clamp_db_selection(&self, ui: &mut UiState) {
        let rows_len = self.filtered_sorted_db_row_refs(ui).len();
        ui.db_selected_row = ui.db_selected_row.min(rows_len.saturating_sub(1));
        let cols = self.build_board_columns(ui);
        ui.db_board_col = ui.db_board_col.min(cols.len().saturating_sub(1));
        let cards_len = cols
            .get(ui.db_board_col)
            .map(|c| c.cards.len())
            .unwrap_or(0);
        ui.db_board_row = ui.db_board_row.min(cards_len.saturating_sub(1));
    }

    pub fn clamp_canvas_selection(&self, ui: &mut UiState) {
        let count = self.visible_blocks(ui).len();
        ui.selected_block = ui.selected_block.min(count.saturating_sub(1));
    }

    pub(in crate::ui::app) fn push_current_to_nav_stack(&mut self) {
        let current = match self.active_view {
            CanvasView::Page => self.active_page_id.clone().map(NavTarget::Page),
            CanvasView::Database => self.active_database_id.clone().map(NavTarget::Database),
        };
        if let Some(t) = current {
            if self.nav_stack.last() != Some(&t) {
                self.nav_stack.push(t);
                if self.nav_stack.len() > 20 {
                    self.nav_stack.remove(0);
                }
            }
        }
    }
}
