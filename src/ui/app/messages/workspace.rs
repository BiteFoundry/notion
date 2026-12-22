//! `UiMsg` handlers for workspace changes, page lifecycle, Kanban moves, and previews.

use crate::{
    models::{NotionDatabase, NotionPage, NotionPageDetail, NotionPageSummary},
    storage::Storage,
    sync::{FocusTarget, SyncCommand},
    ui::overlays::Overlay,
};

use super::super::{
    state::{AppState, UiState},
    views::update_block_media_url_in_tree,
};

impl AppState {
    pub(super) fn handle_media_url_refreshed_msg(
        &mut self,
        ui: &mut UiState,
        page_id: &str,
        block_id: &str,
        url: &str,
    ) {
        let page_id = page_id.to_string();
        let block_id = block_id.to_string();
        let url = url.to_string();
        if !block_id.trim().is_empty() && !url.trim().is_empty() {
            if let Some(ref mut detail) = self.active_page_detail {
                if page_id.is_empty() || detail.page.id == page_id {
                    for m in &mut detail.media {
                        if m.block_id == block_id {
                            m.url = url.clone();
                        }
                    }
                    update_block_media_url_in_tree(&mut detail.blocks, &block_id, &url);
                    self.bump_blocks_gen();
                }
            }
            for ov in &mut ui.overlays {
                if let Overlay::ImagePreview(ref mut preview) = ov {
                    for item in &mut preview.items {
                        if item.block_id == block_id
                            && (page_id.is_empty() || item.page_id == page_id)
                        {
                            item.url = url.clone();
                        }
                    }
                }
            }
        }
    }

    pub(super) fn handle_page_created_msg(
        &mut self,
        ui: &mut UiState,
        page: NotionPage,
        preview_detail: Option<Box<NotionPageDetail>>,
    ) {
        ui.tasks.finish("create", None);
        if let Some(expected) = self.expected_workspace_id.as_deref() {
            if !page.workspace_id.is_empty() && page.workspace_id != expected {
                return;
            }
        }
        let id = page.id.clone();
        let title = page.title.clone();
        let summary = NotionPageSummary::from(&page);
        if let Some(existing) = self.pages.iter_mut().find(|p| p.id == id) {
            *existing = summary;
        } else {
            self.pages.insert(0, summary);
        }
        self.bump_pages_gen();
        if page.parent_type == "database_id" {
            let target_db_id = page
                .parent_id
                .clone()
                .or_else(|| self.active_database_id.clone());
            if let Some(db_id) = target_db_id {
                if self.active_database_id.as_deref() == Some(db_id.as_str()) {
                    if let Some(existing) =
                        self.active_database_rows.iter_mut().find(|r| r.id == id)
                    {
                        *existing = page;
                    } else {
                        self.active_database_rows.insert(0, page);
                    }
                    self.clamp_db_selection(ui);
                }
                self.sync_ctrl
                    .request(SyncCommand::RefreshDatabase { database_id: db_id });
            }
        } else {
            let _ = self.try_open_page(&id, ui, true);
            if let Some(preview) = preview_detail {
                if self.active_page_id.as_deref() == Some(id.as_str()) {
                    self.active_page_detail = Some(*preview);
                    self.bump_blocks_gen();
                    self.clamp_canvas_selection(ui);
                }
            }
        }
        self.snap_sidebar_selection(ui);
        ui.success(format!("Created '{title}'"));
    }

    pub(super) fn handle_workspace_tree_refreshed_msg(
        &mut self,
        ui: &mut UiState,
        workspace_id: String,
        pages: Vec<NotionPageSummary>,
        databases: Vec<NotionDatabase>,
        task_label: &'static str,
        toast: String,
    ) {
        ui.tasks.finish(task_label, None);
        if self
            .expected_workspace_id
            .as_ref()
            .is_some_and(|e| *e != workspace_id)
        {
            return;
        }
        self.workspace_id = workspace_id;
        self.pages = pages;
        self.databases = databases;
        self.bump_pages_gen();
        self.bump_dbs_gen();
        self.reload_page_parent_hints();
        self.snap_sidebar_selection(ui);
        ui.success(toast);
    }

    pub(super) fn handle_page_archived_msg(&mut self, ui: &mut UiState, id: &str) {
        ui.tasks.finish("archive", None);
        if let Some(p) = self.pages.iter_mut().find(|p| p.id == id) {
            p.archived = true;
            self.bump_pages_gen();
        }
        for row in &mut self.active_database_rows {
            if row.id == id {
                row.archived = true;
            }
        }
        if let Some(ref mut detail) = self.active_page_detail {
            if detail.page.id == id {
                detail.page.archived = true;
                self.bump_blocks_gen();
            }
        }
        if ui.inline_editor.as_ref().is_some_and(|ed| ed.page_id == id) {
            ui.inline_editor = None;
            ui.cursor_pos = None;
        }
        if ui.block_editor.as_ref().is_some_and(|b| b.page_id == id) {
            ui.block_editor = None;
            ui.cursor_pos = None;
        }
        self.snap_sidebar_selection(ui);
        self.clamp_db_selection(ui);
        self.clamp_canvas_selection(ui);
        ui.success("Archived page");
    }

    pub(super) fn handle_board_card_moved_msg(
        &mut self,
        ui: &mut UiState,
        database_id: String,
        updated: NotionPage,
        column_label: String,
    ) {
        ui.tasks.finish("move card", None);
        if let Some(row) = self
            .active_database_rows
            .iter_mut()
            .find(|r| r.id == updated.id)
        {
            *row = updated;
        }
        self.clamp_db_selection(ui);
        if !database_id.is_empty() {
            self.sync_ctrl
                .request(SyncCommand::RefreshDatabase { database_id });
        }
        ui.success(format!("Moved card -> {column_label}"));
    }

    pub(super) fn handle_board_card_move_failed_msg(
        &mut self,
        ui: &mut UiState,
        database_id: &str,
        prev_col: usize,
        prev_row: usize,
        error: String,
    ) {
        ui.tasks.finish("move card", Some(error.clone()));
        if self.active_database_id.as_deref() == Some(database_id) {
            ui.db_board_col = prev_col;
            ui.db_board_row = prev_row;
            self.clamp_db_selection(ui);
        }
        ui.error(format!("move card: {error}"));
    }

    pub(super) fn handle_page_moved_msg(
        &mut self,
        ui: &mut UiState,
        _page_id: &str,
        page_title: &str,
        target_label: &str,
    ) {
        ui.tasks.finish("move page", None);
        self.sync_ctrl.request(SyncCommand::RefreshTree);
        ui.success(format!("Moved '{page_title}' -> {target_label}"));
    }

    pub(super) fn handle_page_move_failed_msg(
        &mut self,
        ui: &mut UiState,
        page_id: &str,
        prev_parent_type: String,
        prev_parent_id: Option<String>,
        error: String,
    ) {
        ui.tasks.finish("move page", Some(error.clone()));
        if let Some(p) = self.pages.iter_mut().find(|p| p.id == page_id) {
            p.parent_type = prev_parent_type.clone();
            p.parent_id = prev_parent_id.clone();
        }
        if let Some(ref mut detail) = self.active_page_detail {
            if detail.page.id == page_id {
                detail.page.parent_type = prev_parent_type.clone();
                detail.page.parent_id = prev_parent_id.clone();
                self.bump_blocks_gen();
            }
        }
        let _ = self.storage.update_page_parent(
            &self.workspace_id,
            page_id,
            &prev_parent_type,
            prev_parent_id.as_deref(),
        );
        self.bump_pages_gen();
        self.snap_sidebar_selection(ui);
        ui.error(format!("Move page failed: {error}"));
    }

    pub(super) fn handle_workspace_switched_msg(
        &mut self,
        ui: &mut UiState,
        name: String,
        workspace_id: String,
    ) {
        ui.tasks.finish("workspace", None);
        self.workspace_name = name.clone();
        self.workspace_id = workspace_id.clone();
        self.expected_workspace_id = Some(workspace_id.clone());
        self.config.set_active_workspace(name.clone());
        if let Ok(new_storage) = Storage::open(&crate::config::db_path(Some(&workspace_id))) {
            self.storage = new_storage;
        }
        ui.stash_comment(self.active_page_id.as_ref());
        self.set_active_page_id(None);
        self.active_page_detail = None;
        ui.inline_editor = None;
        ui.block_editor = None;
        ui.canvas_block_layouts.clear();
        ui.canvas_link_hits.clear();
        ui.page_confirmed_blocks.clear();
        ui.cursor_pos = None;
        ui.page_refresh_seq.clear();
        ui.bump_preview_request_seq();
        self.set_active_database_id(None);
        self.active_database_rows.clear();
        self.active_database_rows_truncated = false;
        self.active_database_rows_fetched = 0;
        self.block_owner_pages.clear();
        self.child_page_positions.clear();
        self.nav_stack.clear();
        // The sync engine must not keep polling a page of the workspace just left.
        self.sync_ctrl.set_focus(FocusTarget::default());
        self.load_cached_initial();
        self.snap_sidebar_selection(ui);
        let rebinding = self
            .workspace_switch_tx
            .as_ref()
            .is_some_and(|tx| tx.send(workspace_id.clone()).is_ok());
        if !rebinding {
            self.sync_ctrl.request(SyncCommand::RefreshAll);
        }
        ui.success(format!("Switched workspace -> {name}"));
    }

    pub(super) fn handle_html_preview_loaded_msg(
        &mut self,
        ui: &mut UiState,
        seq: u64,
        title: String,
        html: String,
        mime: Option<String>,
    ) {
        ui.tasks.finish("html", None);
        if seq != ui.preview_request_seq {
            return;
        }
        if matches!(
            ui.overlays.last(),
            Some(Overlay::ImagePreview(_) | Overlay::HtmlPreview(_))
        ) {
            ui.overlays.pop();
            ui.active_pixel_graphic = None;
            ui.pending_pixel_graphics.clear();
        }
        let kind = bitefoundry_html::sniff_content_kind(
            mime.as_deref(),
            Some(&title),
            Some(html.as_bytes()),
        );
        if kind == bitefoundry_html::ContentKind::Markdown {
            ui.overlays.push(Overlay::markdown_preview(title, html));
            ui.info("Opened Markdown viewer");
        } else {
            ui.overlays.push(Overlay::html_preview(title, html));
            ui.info("Opened interactive HTML viewer");
        }
    }
}
