//! `UiMsg` handlers for page refreshes, diff-sync edits, todo toggles, and appends.

use crate::models::NotionPageDetail;

use super::super::{
    state::{AppState, UiState},
    views::{all_blocks_have_server_ids, reconcile_server_block_ids, set_todo_in_tree},
};

impl AppState {
    pub(super) fn handle_page_refreshed_msg(
        &mut self,
        ui: &mut UiState,
        detail: Box<NotionPageDetail>,
        seq: u64,
        task_label: &'static str,
    ) {
        ui.tasks.finish(task_label, None);
        if let Some(expected) = self.expected_workspace_id.as_deref() {
            if !detail.page.workspace_id.is_empty() && detail.page.workspace_id != expected {
                return;
            }
        }
        let latest_seq = ui
            .page_refresh_seq
            .get(&detail.page.id)
            .copied()
            .unwrap_or(0);
        if seq < latest_seq {
            return;
        }
        let syncing_own_edit = ui.page_sync_in_flight.contains(&detail.page.id)
            || ui.pending_page_sync.contains_key(&detail.page.id);
        if syncing_own_edit {
            return;
        }
        self.merge_page_summary(&detail.page);
        let editing_this_page = ui
            .inline_editor
            .as_ref()
            .is_some_and(|ed| ed.page_id == detail.page.id)
            || ui
                .block_editor
                .as_ref()
                .is_some_and(|b| b.page_id == detail.page.id);
        if all_blocks_have_server_ids(&detail.blocks) {
            ui.page_confirmed_blocks
                .insert(detail.page.id.clone(), detail.blocks.clone());
        }
        if self.active_page_id.as_deref() == Some(detail.page.id.as_str()) && !editing_this_page {
            self.active_page_detail = Some(*detail);
            self.bump_blocks_gen();
            self.clamp_canvas_selection(ui);
        }
        self.reload_page_parent_hints();
        ui.success("Synced page");
    }

    pub(super) fn handle_todo_toggle_failed_msg(
        &mut self,
        ui: &mut UiState,
        page_id: &str,
        block_id: &str,
        revert_checked: bool,
        error: String,
    ) {
        ui.tasks.finish("todo", Some(error.clone()));
        let editing_this_page = ui
            .inline_editor
            .as_ref()
            .is_some_and(|ed| ed.page_id == page_id);
        if self.active_page_id.as_deref() == Some(page_id) && !editing_this_page {
            if let Some(ref mut detail) = self.active_page_detail {
                set_todo_in_tree(&mut detail.blocks, block_id, revert_checked);
                detail.page.plain_text = crate::parser::blocks_to_plain_text(&detail.blocks);
                detail.markdown = crate::parser::blocks_to_markdown(&detail.blocks);
                self.bump_blocks_gen();
            }
        }
        ui.error(format!("todo failed: {error}"));
    }

    pub(super) fn handle_page_edited_msg(
        &mut self,
        ui: &mut UiState,
        page_id: String,
        generation: u64,
        synced_markdown: String,
        detail: Box<NotionPageDetail>,
    ) {
        ui.tasks.finish("edit", None);
        ui.page_sync_in_flight.remove(&page_id);
        let prev_synced = ui
            .page_synced_generations
            .get(&page_id)
            .copied()
            .unwrap_or(0);
        ui.page_synced_generations
            .insert(page_id.clone(), prev_synced.max(generation));

        let current_gen = ui.page_edit_generations.get(&page_id).copied().unwrap_or(0);

        if generation >= current_gen {
            self.merge_page_summary(&detail.page);
        }

        let mut synced_detail = *detail;
        if !crate::parser::has_column_blocks(&synced_detail.blocks)
            && !crate::page_edit::contains_column_marker(&synced_markdown)
        {
            synced_detail.markdown = synced_markdown.clone();
        }

        if all_blocks_have_server_ids(&synced_detail.blocks) {
            ui.page_confirmed_blocks
                .insert(page_id.clone(), synced_detail.blocks.clone());
        }

        let active_inline_matches = ui
            .inline_editor
            .as_ref()
            .is_some_and(|ed| ed.page_id == page_id);
        let active_block_matches = ui
            .block_editor
            .as_ref()
            .is_some_and(|b| b.page_id == page_id);

        if active_inline_matches {
            let mut still_dirty = false;
            if let Some(ed) = ui.inline_editor.as_mut() {
                ed.sync_in_flight = false;
                ed.last_sync_error = None;
                if generation >= ed.synced_generation {
                    ed.synced_generation = generation;
                    ed.remote_blocks = synced_detail.blocks.clone();
                    ed.last_synced_markdown = synced_markdown.clone();
                    ed.last_synced_detail = Some(synced_detail.clone());
                }
                still_dirty = ed.is_dirty();
            }

            // Only launch a follow-up sync if an explicit save was queued while in flight.
            if let Some((pending_gen, pending_md, _)) = ui.pending_page_sync.remove(&page_id) {
                if pending_gen > generation {
                    let known = (!synced_detail.blocks.is_empty()).then_some(synced_detail.blocks);
                    if let Some(ed) = ui.inline_editor.as_mut() {
                        ed.sync_in_flight = true;
                    }
                    ui.page_sync_in_flight.insert(page_id.clone());
                    self.spawn_page_diff_sync(ui, page_id, pending_gen, pending_md, known);
                }
            } else if !still_dirty {
                if self.active_page_id.as_deref() == Some(page_id.as_str()) {
                    self.active_page_detail = Some(synced_detail);
                    self.bump_blocks_gen();
                }
                ui.success("Saved to Notion");
            } else {
                // User typed newer unsaved edits while explicit save was in flight:
                // DO NOT overwrite local editor or optimistic detail, and do NOT auto-sync!
                ui.success("Saved to Notion");
            }
        } else if active_block_matches {
            if let Some((pending_gen, pending_md, _)) = ui.pending_page_sync.remove(&page_id) {
                if pending_gen > generation {
                    let known =
                        (!synced_detail.blocks.is_empty()).then_some(synced_detail.blocks.clone());
                    ui.page_sync_in_flight.insert(page_id.clone());
                    self.spawn_page_diff_sync(ui, page_id.clone(), pending_gen, pending_md, known);
                }
            }
            // Reconcile newly minted server IDs into the live optimistic tree without
            // losing any unsaved text or freshly created empty sibling block under the cursor.
            if let Some(ref mut local_detail) = self.active_page_detail {
                if local_detail.page.id == page_id {
                    reconcile_server_block_ids(
                        &mut local_detail.blocks,
                        &synced_detail.blocks,
                        ui.block_editor.as_mut(),
                    );
                    self.bump_blocks_gen();
                }
            }
            ui.success("Saved to Notion");
        } else if generation < current_gen {
            if let Some((pending_gen, pending_md, _)) = ui.pending_page_sync.remove(&page_id) {
                if pending_gen > generation {
                    let known = (!synced_detail.blocks.is_empty()).then_some(synced_detail.blocks);
                    ui.page_sync_in_flight.insert(page_id.clone());
                    self.spawn_page_diff_sync(ui, page_id, pending_gen, pending_md, known);
                }
            }
        } else {
            ui.pending_page_sync.remove(&page_id);
            if self.active_page_id.as_deref() == Some(page_id.as_str()) {
                self.active_page_detail = Some(synced_detail);
                self.bump_blocks_gen();
            }
            ui.success("Saved to Notion");
        }
    }

    pub(super) fn handle_page_edit_failed_msg(
        &mut self,
        ui: &mut UiState,
        page_id: String,
        error: String,
        edited_markdown: String,
    ) {
        ui.tasks.finish("edit", Some(error.clone()));
        ui.page_sync_in_flight.remove(&page_id);
        let cached = self
            .storage
            .load_page_detail(&self.workspace_id, &page_id)
            .ok()
            .flatten();
        if let Some(ref actual) = cached {
            if self.active_page_id.as_deref() == Some(page_id.as_str()) {
                self.active_page_detail = Some(actual.clone());
                self.bump_blocks_gen();
            }
        }
        if let Some(ed) = ui.inline_editor.as_mut().filter(|ed| ed.page_id == page_id) {
            ed.sync_in_flight = false;
            ed.last_sync_error = Some(error.clone());
            if let Some(actual) = cached {
                ed.remote_blocks = actual.blocks.clone();
                ed.last_synced_detail = Some(actual);
            } else {
                ed.remote_blocks.clear();
            }
            ui.error(format!("Sync failed: {error}"));
        } else if ui
            .block_editor
            .as_ref()
            .is_some_and(|b| b.page_id == page_id)
        {
            ui.error(format!("Sync failed: {error}"));
        } else {
            self.preserve_failed_page_edit(ui, &page_id, &edited_markdown, &error);
        }
    }

    pub(super) fn handle_append_failed_msg(
        &mut self,
        ui: &mut UiState,
        page_id: &str,
        error: String,
    ) {
        ui.tasks.finish("append", Some(error.clone()));
        if self.active_page_id.as_deref() == Some(page_id) {
            if let Ok(Some(cached)) = self.storage.load_page_detail(&self.workspace_id, page_id) {
                self.active_page_detail = Some(cached);
                self.bump_blocks_gen();
                self.clamp_canvas_selection(ui);
            }
        }
        ui.error(format!("append: {error}"));
    }
}
