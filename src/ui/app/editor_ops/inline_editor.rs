//! In-place full-page Markdown editor lifecycle, optimistic updates, and explicit saves.

use std::borrow::Cow;

use crate::{models::NotionPageDetail, parser::apply_optimistic_markdown_to_detail};

use super::super::{
    editor_state::InlinePageEditor,
    state::{AppState, CanvasView, Focus, NarrowPane, UiState},
    views::build_optimistic_append_blocks,
};

impl AppState {
    /// Opens the in-place inline Markdown editor directly inside the Page Canvas pane.
    pub fn open_inline_editor(&mut self, ui: &mut UiState) -> bool {
        if ui.block_editor.is_some() {
            self.commit_and_sync_block_editor(ui, true);
        }
        if self.active_view != CanvasView::Page {
            return false;
        }
        let Some(detail) = self.active_page_detail.as_ref() else {
            return false;
        };
        let page_id = detail.page.id.clone();
        let page_title = detail.page.display_title().to_string();
        let current_gen = ui.page_edit_generations.get(&page_id).copied().unwrap_or(0);
        let synced_gen = ui
            .page_synced_generations
            .get(&page_id)
            .copied()
            .unwrap_or(current_gen);
        let in_flight = ui.page_sync_in_flight.contains_key(&page_id);
        let remote_blocks = if !detail.blocks.is_empty()
            && detail
                .blocks
                .iter()
                .all(|b| !b.id.trim().is_empty() && !b.id.starts_with("__optimistic_"))
        {
            detail.blocks.clone()
        } else {
            Vec::new()
        };

        let last_synced_detail = Some(detail.clone());
        let initial_markdown = crate::page_edit::editor_markdown_for_detail(detail);

        ui.inline_editor = Some(InlinePageEditor::new(
            page_id,
            page_title,
            &initial_markdown,
            ui.canvas_scroll,
            current_gen,
            synced_gen,
            in_flight,
            remote_blocks,
            last_synced_detail,
        ));
        ui.focus = Focus::Canvas;
        ui.narrow_pane = NarrowPane::Canvas;
        true
    }

    pub(crate) fn finish_external_edit(
        &mut self,
        ui: &mut UiState,
        result: std::io::Result<String>,
    ) {
        let edited = match result {
            Ok(edited) => edited,
            Err(err) => {
                ui.error(format!("External editor error: {err}"));
                return;
            }
        };
        if let Some(ed) = ui.inline_editor.as_mut() {
            // An empty external file cancels the edit unless the inline draft was already empty.
            if edited.trim().is_empty() && !ed.composer.text().trim().is_empty() {
                return;
            }
            // Keep the editor, its confirmed baseline and any conflict through the handoff.
            if edited.trim() == ed.last_synced_markdown.trim() && !ed.sync_in_flight {
                ui.canvas_scroll = ed.scroll_y;
                ui.inline_editor = None;
                ui.cursor_pos = None;
                return;
            }
            ed.last_sync_error = None;
            if edited != ed.composer.text() {
                ed.composer.load_text_cursor_start(&edited);
                Self::record_inline_mutation(ui);
            }
            self.close_inline_editor_and_flush(ui);
        } else if !edited.trim().is_empty() && self.submit_page_edit_markdown(ui, edited) {
            ui.info("Syncing edited Markdown to Notion...");
        }
    }

    /// Positions the active `InlinePageEditor` cursor near `block_idx` (preferring an exact
    /// line match on `target_snippet` closest to the proportional block line) and enables
    /// `follow_cursor` so the viewport scrolls straight to that block.
    pub fn position_inline_editor_near_block(
        &self,
        ui: &mut UiState,
        block_idx: usize,
        visible_len: usize,
        target_snippet: &str,
    ) {
        let Some(ed) = ui.inline_editor.as_mut() else {
            return;
        };
        let text = ed.composer.text();
        let mut lines: Vec<(usize, usize)> = Vec::new();
        let mut start = 0usize;
        for (i, ch) in text.char_indices() {
            if ch == '\n' {
                lines.push((start, i));
                start = i + 1;
            }
        }
        lines.push((start, text.len()));
        if lines.is_empty() {
            return;
        }

        let approx_line = if visible_len > 0 {
            block_idx
                .saturating_mul(lines.len())
                .checked_div(visible_len)
                .unwrap_or(0)
                .min(lines.len().saturating_sub(1))
        } else {
            0
        };

        let needle = target_snippet
            .lines()
            .map(str::trim)
            .find(|s| !s.is_empty())
            .unwrap_or("");

        let target_line = if !needle.is_empty() {
            lines
                .iter()
                .enumerate()
                .filter(|(_, &(s, e))| text.get(s..e).is_some_and(|line| line.contains(needle)))
                .min_by_key(|(idx, _)| idx.abs_diff(approx_line))
                .map(|(idx, _)| idx)
                .unwrap_or(approx_line)
        } else {
            approx_line
        };

        let (_, line_end) = lines[target_line];
        ed.composer.set_cursor(line_end);
        ed.follow_cursor = true;
    }

    /// Tracks a buffer mutation while the composer owns the draft and its undo history.
    pub fn record_inline_mutation(ui: &mut UiState) {
        let Some(ed) = ui.inline_editor.as_mut() else {
            return;
        };
        ed.edit_generation = ed.edit_generation.saturating_add(1);
        ed.last_sync_error = None;
        ed.confirm_discard = false;
        ed.confirm_overwrite = false;
        ui.page_edit_generations
            .insert(ed.page_id.clone(), ed.edit_generation);
    }

    /// Builds the optimistic canvas detail for a save or external editor handoff.
    pub fn apply_optimistic_local(&mut self, page_id: &str, edited_markdown: &str) {
        if let Some(ref mut detail) = self.active_page_detail {
            if detail.page.id == page_id
                && detail.markdown != edited_markdown
                && !crate::parser::has_column_blocks(&detail.blocks)
                && !crate::page_edit::contains_column_marker(edited_markdown)
            {
                apply_optimistic_markdown_to_detail(detail, edited_markdown);
                self.bump_blocks_gen();
            }
        }
    }

    /// Immediately appends optimistic blocks to the active in-memory page detail so quick-append
    /// renders in 0ms while the API request runs. Never writes `__optimistic_*` IDs to SQLite.
    pub fn apply_optimistic_append_local(
        &mut self,
        page_id: &str,
        markdown_or_slash: &str,
        ui: &mut UiState,
    ) -> bool {
        let optimistic = build_optimistic_append_blocks(page_id, markdown_or_slash);
        if optimistic.is_empty() {
            return false;
        }
        if let Some(ref mut detail) = self.active_page_detail {
            if detail.page.id == page_id {
                detail.blocks.extend(optimistic);
                detail.page.plain_text = crate::parser::blocks_to_plain_text(&detail.blocks);
                detail.markdown = crate::parser::blocks_to_markdown(&detail.blocks);
                detail.media = crate::parser::collect_media_refs(&detail.blocks);
                self.bump_blocks_gen();
                self.clamp_canvas_selection(ui);
                return true;
            }
        }
        false
    }

    /// Materializes the draft on demand for actions that read the page's blocks.
    pub fn detail_for_block_action(&self, ui: &UiState) -> Option<Cow<'_, NotionPageDetail>> {
        if self.active_view != CanvasView::Page {
            return None;
        }
        let detail = self.active_page_detail.as_ref()?;
        if let Some(ed) = ui
            .inline_editor
            .as_ref()
            .filter(|ed| ed.page_id == detail.page.id)
        {
            let markdown = ed.composer.text();
            if markdown != detail.markdown
                && !crate::parser::has_column_blocks(&detail.blocks)
                && !crate::page_edit::contains_column_marker(markdown)
            {
                let mut draft = detail.clone();
                apply_optimistic_markdown_to_detail(&mut draft, markdown);
                return Some(Cow::Owned(draft));
            }
        }
        Some(Cow::Borrowed(detail))
    }

    /// Reflects the draft in the canvas and dispatches a background diff-sync, coalescing
    /// explicit saves while a previous save is in flight.
    pub fn flush_inline_editor_sync(&mut self, ui: &mut UiState, queue_if_in_flight: bool) -> bool {
        let Some(ed) = ui.inline_editor.as_mut() else {
            return false;
        };
        ed.confirm_discard = false;
        let page_id = ed.page_id.clone();
        let saving_different_text = ui
            .pending_page_sync
            .get(&page_id)
            .map(|(_, md, _)| md)
            .or_else(|| ui.page_sync_in_flight.get(&page_id))
            .is_some_and(|md| md != ed.composer.text());
        if !ed.is_dirty() && !saving_different_text {
            return false;
        }

        if ed.remote_conflict.is_some() && !ed.confirm_overwrite {
            ed.confirm_overwrite = true;
            ui.warning(
                "Remote page changed — press Ctrl+S again to save your draft, or Esc x2 to reload",
            );
            return false;
        }

        let snapshot = ed.composer.text().to_string();
        let baseline_blocks = if ed.remote_conflict.is_some() {
            ed.remote_conflict
                .as_ref()
                .map(|d| d.blocks.clone())
                .unwrap_or_default()
        } else {
            ed.remote_blocks.clone()
        };
        if !baseline_blocks.is_empty() {
            if let Err(err) =
                crate::page_edit::PageEdit::plan(&page_id, &baseline_blocks, &snapshot)
            {
                ed.last_sync_error = Some(err.to_string());
                ui.error(format!("Cannot save: {err}"));
                return false;
            }
        }

        let overwrite_after_conflict = ed.remote_conflict.take().is_some();
        ed.confirm_overwrite = false;

        let next_gen = ed
            .edit_generation
            .max(ed.synced_generation)
            .max(ui.page_edit_generations.get(&page_id).copied().unwrap_or(0))
            .saturating_add(1);
        ed.edit_generation = next_gen;
        ui.page_edit_generations.insert(page_id.clone(), next_gen);

        let in_flight = ed.sync_in_flight || ui.page_sync_in_flight.contains_key(&page_id);
        let remote_blocks = if overwrite_after_conflict {
            Vec::new()
        } else {
            ed.remote_blocks.clone()
        };

        // Update in-memory detail immediately on explicit save, but persist SQLite only after
        // server confirmation so failed saves never leave `__optimistic_*` IDs in SQLite.
        self.apply_optimistic_local(&page_id, &snapshot);

        if in_flight {
            if queue_if_in_flight {
                ui.pending_page_sync
                    .insert(page_id, (next_gen, snapshot, remote_blocks));
            }
            return false;
        }

        if let Some(ed) = ui.inline_editor.as_mut() {
            ed.sync_in_flight = true;
            ed.last_sync_error = None;
        }
        ui.pending_page_sync.remove(&page_id);

        let known = (!remote_blocks.is_empty()).then_some(remote_blocks);
        self.spawn_page_diff_sync(ui, page_id, next_gen, snapshot, known);
        true
    }

    /// Handles `Esc` inside the inline editor without firing unwanted Notion API syncs:
    /// - Clean buffer: exits immediately to rendered Canvas at `ed.scroll_y`.
    /// - Dirty buffer (1st `Esc`): arms `confirm_discard` and warns user (`Ctrl+S Save · Esc again Discard`).
    /// - Dirty buffer (2nd `Esc`): discards unsaved edits, restores `active_page_detail` from
    ///   `last_synced_detail`, and exits cleanly with 0 API calls.
    pub fn handle_inline_editor_escape(&mut self, ui: &mut UiState) {
        let Some(ed) = ui.inline_editor.as_mut() else {
            return;
        };
        if !ed.is_dirty() {
            let scroll = ed.scroll_y;
            ui.inline_editor = None;
            ui.canvas_scroll = scroll;
            ui.canvas_follow_selected = false;
            ui.cursor_pos = None;
            return;
        }
        if !ed.confirm_discard {
            ed.confirm_discard = true;
            ui.warning("Unsaved changes — Ctrl+S Save · Esc again Discard");
            return;
        }
        self.discard_inline_editor(ui);
    }

    /// Discards unsaved inline edits, restores `active_page_detail` to `last_synced_detail`,
    /// and exits inline edit mode without calling Notion API.
    pub fn discard_inline_editor(&mut self, ui: &mut UiState) {
        let Some(ed) = ui.inline_editor.take() else {
            return;
        };
        if let Some(saved_detail) = ed.last_synced_detail {
            if self.active_page_id.as_deref() == Some(ed.page_id.as_str()) {
                self.active_page_detail = Some(saved_detail);
                self.bump_blocks_gen();
            }
        }
        ui.canvas_scroll = ed.scroll_y;
        ui.canvas_follow_selected = false;
        ui.cursor_pos = None;
        ui.info("Discarded unsaved changes");
    }

    /// Exits inline edit mode cleanly, saving any unsynced edits immediately while
    /// preserving the user's current Canvas scroll position. Returns `false` if the editor
    /// refused to close due to a save error or unresolved remote conflict.
    pub fn close_inline_editor_and_flush(&mut self, ui: &mut UiState) -> bool {
        if ui.inline_editor.is_none() {
            return true;
        }
        if ui
            .inline_editor
            .as_ref()
            .is_some_and(|ed| ed.last_sync_error.is_some())
        {
            return false;
        }
        let _ = self.flush_inline_editor_sync(ui, true);
        if ui
            .inline_editor
            .as_ref()
            .is_some_and(|ed| ed.last_sync_error.is_some() || ed.confirm_overwrite)
        {
            return false;
        }
        if let Some(ed) = ui.inline_editor.take() {
            ui.canvas_scroll = ed.scroll_y;
            let visible_len = self.visible_blocks(ui).len();
            if visible_len > 0 {
                let total_lines = ed.composer.text().lines().count().max(1);
                let cursor_line = ed.composer.cursor_line_col().0.saturating_sub(1);
                let target_blk = (cursor_line.saturating_mul(visible_len) / total_lines)
                    .min(visible_len.saturating_sub(1));
                ui.selected_block = target_blk;
                ui.canvas_follow_selected = true;
            } else {
                ui.canvas_follow_selected = false;
            }
        }
        ui.cursor_pos = None;
        true
    }
}
