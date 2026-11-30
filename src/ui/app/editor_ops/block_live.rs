//! Notion Native Block-Live flow: single-block in-place editing, live Markdown prefixes,
//! block splitting, and block-to-block keyboard navigation.

use crate::models::{NotionBlock, NotionBlockKind, NotionColor};

use super::super::{
    editor_state::{
        apply_text_to_block_kind, is_block_inline_editable, BlockCursorInit, InlineBlockEditor,
    },
    state::{AppState, CanvasView, Focus, NarrowPane, UiState},
    views::{
        all_blocks_have_server_ids, find_parent_block_id_in_tree, insert_sibling_after_in_tree,
        update_block_in_tree,
    },
};

impl AppState {
    /// Captures the server-confirmed block tree baseline for `page_id` before the first optimistic
    /// block-live mutation, if not already cached and if all block IDs are real Notion IDs.
    fn ensure_page_confirmed_baseline(&self, ui: &mut UiState, page_id: &str) {
        if ui.page_confirmed_blocks.contains_key(page_id) {
            return;
        }
        if let Some(detail) = self
            .active_page_detail
            .as_ref()
            .filter(|d| d.page.id == page_id)
        {
            if !detail.blocks.is_empty() && all_blocks_have_server_ids(&detail.blocks) {
                ui.page_confirmed_blocks
                    .insert(page_id.to_string(), detail.blocks.clone());
            }
        }
    }

    /// Opens Notion Native Block-Live editing directly IN PLACE on visible block `visible_idx`,
    /// keeping all other blocks on the page 100% rendered.
    pub fn open_block_editor(
        &mut self,
        ui: &mut UiState,
        visible_idx: usize,
        cursor_init: BlockCursorInit,
    ) -> bool {
        if self.active_view != CanvasView::Page || ui.inline_editor.is_some() {
            return false;
        }
        let Some(page_id) = self.active_page_detail.as_ref().map(|d| d.page.id.clone()) else {
            return false;
        };
        let visible = self.visible_blocks(ui);
        let Some(vblk) = visible.get(visible_idx).cloned() else {
            return false;
        };
        if !is_block_inline_editable(&vblk.block.kind) {
            return false;
        }

        // If already editing this exact block, just reposition the cursor without losing undo state.
        if let Some(existing) = ui
            .block_editor
            .as_mut()
            .filter(|b| b.page_id == page_id && b.block_id == vblk.block.id)
        {
            ui.selected_block = visible_idx;
            ui.focus = Focus::Canvas;
            ui.narrow_pane = NarrowPane::Canvas;
            match cursor_init {
                BlockCursorInit::Start => existing.composer.set_cursor(0),
                BlockCursorInit::End => existing.composer.move_doc_end(false),
                BlockCursorInit::ScreenPos { col, row } => {
                    existing.place_cursor_at_screen_pos(col, row);
                }
            }
            return true;
        }

        // Commit any previously active block before switching to a different block.
        if ui.block_editor.is_some() {
            self.commit_and_sync_block_editor(ui, true);
        }

        self.ensure_page_confirmed_baseline(ui, &page_id);

        // Re-fetch visible block in case committing updated the tree.
        let visible = self.visible_blocks(ui);
        let target_idx = visible
            .iter()
            .position(|vb| vb.block.id == vblk.block.id)
            .unwrap_or_else(|| visible_idx.min(visible.len().saturating_sub(1)));
        let Some(target_vblk) = visible.get(target_idx) else {
            return false;
        };
        if !is_block_inline_editable(&target_vblk.block.kind) {
            return false;
        }

        let mut editor = InlineBlockEditor::from_visible(page_id, target_vblk);
        let layout = ui
            .canvas_block_layouts
            .iter()
            .find(|l| l.block_id == target_vblk.block.id || l.visible_idx == target_idx)
            .cloned();
        if let Some(ref lay) = layout {
            editor.last_text_x = lay.first_text_x;
            editor.last_first_screen_row = lay.text_first_screen_row;
            editor.last_wrap_width = lay.text_width.max(1);
        }
        match cursor_init {
            BlockCursorInit::Start => editor.composer.set_cursor(0),
            BlockCursorInit::End => editor.composer.move_doc_end(false),
            BlockCursorInit::ScreenPos { col, row } => {
                if let Some(ref lay) = layout {
                    editor.place_cursor_from_layout(col, row, lay);
                } else {
                    editor.composer.move_doc_end(false);
                }
            }
        }

        ui.selected_block = target_idx;
        ui.canvas_follow_selected = true;
        ui.block_editor = Some(editor);
        ui.focus = Focus::Canvas;
        ui.narrow_pane = NarrowPane::Canvas;
        true
    }

    /// Immediately reflects the active `InlineBlockEditor`'s text and kind into
    /// `self.active_page_detail` (0ms optimistic local state, never touching SQLite).
    pub fn sync_active_block_to_detail(&mut self, ui: &mut UiState) {
        let Some(bed) = ui.block_editor.as_mut() else {
            return;
        };
        let text = bed.composer.text().to_string();
        apply_text_to_block_kind(&mut bed.kind, &text);
        let page_id = bed.page_id.clone();
        let block_id = bed.block_id.clone();
        let new_type = bed.block_type.clone();
        let new_kind = bed.kind.clone();

        if let Some(ref mut detail) = self.active_page_detail {
            if detail.page.id == page_id
                && update_block_in_tree(&mut detail.blocks, &block_id, &new_type, &new_kind)
            {
                detail.page.plain_text = crate::parser::blocks_to_plain_text(&detail.blocks);
                detail.markdown = crate::parser::blocks_to_markdown(&detail.blocks);
                self.bump_blocks_gen();
            }
        }
    }

    /// While editing a `Paragraph` block, converts live Markdown prefixes typed at the start
    /// (`# `, `## `, `### `, `- `, `* `, `[] `, `[ ] `, `> `) into the corresponding Notion block
    /// kind in 0ms, stripping the prefix and preserving any text after the cursor.
    pub fn try_convert_block_markdown_prefix(&mut self, ui: &mut UiState) -> bool {
        let converted = {
            let Some(bed) = ui.block_editor.as_mut() else {
                return false;
            };
            let NotionBlockKind::Paragraph { color, .. } = bed.kind else {
                return false;
            };
            let text = bed.composer.text();
            let cursor = bed.composer.cursor().min(text.len());
            if !text.is_char_boundary(cursor) {
                return false;
            }
            let prefix = &text[..cursor];
            let next_spec: Option<(&'static str, NotionBlockKind)> = match prefix {
                "# " => Some((
                    "heading_1",
                    NotionBlockKind::Heading1 {
                        rich_text: Vec::new(),
                        is_toggleable: false,
                        color,
                    },
                )),
                "## " => Some((
                    "heading_2",
                    NotionBlockKind::Heading2 {
                        rich_text: Vec::new(),
                        is_toggleable: false,
                        color,
                    },
                )),
                "### " => Some((
                    "heading_3",
                    NotionBlockKind::Heading3 {
                        rich_text: Vec::new(),
                        is_toggleable: false,
                        color,
                    },
                )),
                "- " | "* " => Some((
                    "bulleted_list_item",
                    NotionBlockKind::BulletedListItem {
                        rich_text: Vec::new(),
                        color,
                    },
                )),
                "[] " | "[ ] " => Some((
                    "to_do",
                    NotionBlockKind::ToDo {
                        rich_text: Vec::new(),
                        checked: false,
                        color,
                    },
                )),
                "> " => Some((
                    "quote",
                    NotionBlockKind::Quote {
                        rich_text: Vec::new(),
                        color,
                    },
                )),
                _ => None,
            };
            if let Some((new_type, mut new_kind)) = next_spec {
                let remainder = text[cursor..].to_string();
                apply_text_to_block_kind(&mut new_kind, &remainder);
                bed.block_type = new_type.to_string();
                bed.kind = new_kind;
                bed.composer.load_text_cursor_start(&remainder);
                bed.dirty = true;
                true
            } else {
                false
            }
        };
        if converted {
            self.sync_active_block_to_detail(ui);
        }
        converted
    }

    /// Pressing Backspace at cursor 0 of a Heading/List/To-Do/Quote converts it cleanly back to Paragraph.
    pub fn try_revert_block_to_paragraph_on_backspace(&mut self, ui: &mut UiState) -> bool {
        let reverted = {
            let Some(bed) = ui.block_editor.as_mut() else {
                return false;
            };
            if bed.composer.cursor() != 0 || bed.composer.has_selection() {
                return false;
            }
            let color = match bed.kind {
                NotionBlockKind::Heading1 { color, .. }
                | NotionBlockKind::Heading2 { color, .. }
                | NotionBlockKind::Heading3 { color, .. }
                | NotionBlockKind::BulletedListItem { color, .. }
                | NotionBlockKind::NumberedListItem { color, .. }
                | NotionBlockKind::ToDo { color, .. }
                | NotionBlockKind::Quote { color, .. } => color,
                _ => return false,
            };
            let text = bed.composer.text().to_string();
            let mut kind = NotionBlockKind::Paragraph {
                rich_text: Vec::new(),
                color,
            };
            apply_text_to_block_kind(&mut kind, &text);
            bed.block_type = "paragraph".to_string();
            bed.kind = kind;
            bed.dirty = true;
            true
        };
        if reverted {
            self.sync_active_block_to_detail(ui);
        }
        reverted
    }

    /// Commits the current non-Code block on `Enter`, splitting text after cursor (or inserting an
    /// empty sibling block below when at end) in 0ms, triggers coalesced background Notion sync,
    /// and moves inline editing focus directly into the newly created sibling block.
    pub fn split_active_block_on_enter(&mut self, ui: &mut UiState) -> bool {
        let Some(bed) = ui.block_editor.as_ref() else {
            return false;
        };
        if bed.is_code() {
            return false;
        }
        let page_id = bed.page_id.clone();
        let current_block_id = bed.block_id.clone();
        let current_kind = bed.kind.clone();
        let current_type = bed.block_type.clone();
        let text = bed.composer.text().to_string();
        let split_pos = bed.composer.cursor().min(text.len());
        let split_pos = if text.is_char_boundary(split_pos) {
            split_pos
        } else {
            text.len()
        };
        let before = text[..split_pos].to_string();
        let after = text[split_pos..].to_string();

        self.ensure_page_confirmed_baseline(ui, &page_id);

        let mut updated_current_kind = current_kind.clone();
        apply_text_to_block_kind(&mut updated_current_kind, &before);

        // Determine sibling block kind (Notion-native: headings/quotes/callouts continue as paragraph;
        // lists and to-dos continue with the same list/to-do kind).
        let (next_type, mut next_kind) = match &current_kind {
            NotionBlockKind::BulletedListItem { color, .. }
                if !before.is_empty() || !after.is_empty() =>
            {
                (
                    "bulleted_list_item".to_string(),
                    NotionBlockKind::BulletedListItem {
                        rich_text: Vec::new(),
                        color: *color,
                    },
                )
            }
            NotionBlockKind::NumberedListItem { color, .. }
                if !before.is_empty() || !after.is_empty() =>
            {
                (
                    "numbered_list_item".to_string(),
                    NotionBlockKind::NumberedListItem {
                        rich_text: Vec::new(),
                        color: *color,
                    },
                )
            }
            NotionBlockKind::ToDo { color, .. } if !before.is_empty() || !after.is_empty() => (
                "to_do".to_string(),
                NotionBlockKind::ToDo {
                    rich_text: Vec::new(),
                    checked: false,
                    color: *color,
                },
            ),
            _ => (
                "paragraph".to_string(),
                NotionBlockKind::Paragraph {
                    rich_text: Vec::new(),
                    color: NotionColor::Default,
                },
            ),
        };
        apply_text_to_block_kind(&mut next_kind, &after);

        ui.optimistic_block_seq = ui.optimistic_block_seq.saturating_add(1);
        let new_block_id = format!("__optimistic_live_{}_{}", page_id, ui.optimistic_block_seq);
        let parent_block_id = self
            .active_page_detail
            .as_ref()
            .and_then(|d| find_parent_block_id_in_tree(&d.blocks, &current_block_id));

        let new_block = NotionBlock {
            id: new_block_id.clone(),
            page_id: page_id.clone(),
            parent_block_id,
            block_type: next_type.clone(),
            has_children: false,
            archived: false,
            kind: next_kind.clone(),
            children: Vec::new(),
        };

        if let Some(ref mut detail) = self.active_page_detail {
            if detail.page.id == page_id {
                update_block_in_tree(
                    &mut detail.blocks,
                    &current_block_id,
                    &current_type,
                    &updated_current_kind,
                );
                if !insert_sibling_after_in_tree(&mut detail.blocks, &current_block_id, new_block) {
                    return false;
                }
                detail.page.plain_text = crate::parser::blocks_to_plain_text(&detail.blocks);
                detail.markdown = crate::parser::blocks_to_markdown(&detail.blocks);
                self.bump_blocks_gen();
            }
        } else {
            return false;
        }

        // Sync the committed edit + split to Notion in background (safely coalesced).
        self.sync_block_live_page(ui, &page_id);

        // Move inline editing focus directly into the newly inserted sibling block at cursor 0.
        let visible = self.visible_blocks(ui);
        if let Some(new_vis_idx) = visible.iter().position(|vb| vb.block.id == new_block_id) {
            let mut next_ed = InlineBlockEditor::from_visible(page_id, &visible[new_vis_idx]);
            next_ed.composer.set_cursor(0);
            next_ed.dirty = !after.is_empty();
            if let Some(prev_ed) = ui.block_editor.as_ref() {
                next_ed.last_wrap_width = prev_ed.last_wrap_width;
                next_ed.last_text_x = prev_ed.last_text_x;
            }
            ui.block_editor = Some(next_ed);
            ui.selected_block = new_vis_idx;
            ui.canvas_follow_selected = true;
            true
        } else {
            false
        }
    }

    /// Seamlessly moves inline block editing to the previous (`direction < 0`, cursor at end)
    /// or next (`direction > 0`, cursor at start) editable block, flushing/optimistically saving
    /// the current block first.
    pub fn navigate_block_editor(&mut self, ui: &mut UiState, direction: isize) -> bool {
        let Some((page_id, current_id, was_dirty)) = ui
            .block_editor
            .as_ref()
            .map(|b| (b.page_id.clone(), b.block_id.clone(), b.dirty))
        else {
            return false;
        };

        self.sync_active_block_to_detail(ui);
        let visible = self.visible_blocks(ui);
        let Some(cur_idx) = visible.iter().position(|vb| vb.block.id == current_id) else {
            return false;
        };

        let target_idx = if direction < 0 {
            (0..cur_idx)
                .rev()
                .find(|&i| is_block_inline_editable(&visible[i].block.kind))
        } else {
            ((cur_idx + 1)..visible.len())
                .find(|&i| is_block_inline_editable(&visible[i].block.kind))
        };

        let Some(next_idx) = target_idx else {
            if let Some(bed) = ui.block_editor.as_mut() {
                if direction < 0 {
                    bed.composer.set_cursor(0);
                } else {
                    bed.composer.move_doc_end(false);
                }
            }
            return false;
        };

        if was_dirty {
            self.sync_block_live_page(ui, &page_id);
        }

        let target_vblk = visible[next_idx].clone();
        let mut next_ed = InlineBlockEditor::from_visible(page_id, &target_vblk);
        if direction < 0 {
            next_ed.composer.move_doc_end(false);
        } else {
            next_ed.composer.set_cursor(0);
        }
        if let Some(lay) = ui
            .canvas_block_layouts
            .iter()
            .find(|l| l.block_id == target_vblk.block.id)
        {
            next_ed.last_text_x = lay.first_text_x;
            next_ed.last_first_screen_row = lay.text_first_screen_row;
            next_ed.last_wrap_width = lay.text_width.max(1);
        }
        ui.block_editor = Some(next_ed);
        ui.selected_block = next_idx;
        ui.canvas_follow_selected = true;
        true
    }

    /// Commits the active block editor's changes into `active_page_detail`, dispatches background
    /// sync if dirty, and optionally closes `ui.block_editor`.
    pub fn commit_and_sync_block_editor(&mut self, ui: &mut UiState, close_after: bool) -> bool {
        let Some((page_id, dirty)) = ui
            .block_editor
            .as_ref()
            .map(|b| (b.page_id.clone(), b.dirty))
        else {
            return false;
        };
        self.sync_active_block_to_detail(ui);
        let synced = if dirty {
            self.sync_block_live_page(ui, &page_id)
        } else {
            false
        };
        if close_after {
            ui.block_editor = None;
            ui.cursor_pos = None;
            ui.canvas_follow_selected = true;
        } else if let Some(bed) = ui.block_editor.as_mut() {
            bed.dirty = false;
        }
        synced
    }
}
