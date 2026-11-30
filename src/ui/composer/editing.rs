//! Buffer editing, inline image staging, and delta-based undo/redo for `ComposerState`.

use std::ops::Range;

use crate::{
    img_preview::{self, RenderedTerminalImage},
    models::InlineImageUpload,
};

use super::{
    layout::{next_boundary, normalize, prev_boundary},
    ComposerState, EditDelta, MAX_UNDO,
};

impl ComposerState {
    // ------------------------------------------------------------------
    // Editing
    // ------------------------------------------------------------------

    pub fn insert_char(&mut self, ch: char) -> bool {
        if ch == '\r' {
            return false;
        }
        let mut buf = [0u8; 4];
        self.insert_replacing_selection(ch.encode_utf8(&mut buf))
    }

    pub fn insert_str(&mut self, value: &str) -> bool {
        let value = normalize(value);
        if value.is_empty() {
            return false;
        }
        self.insert_replacing_selection(&value)
    }

    fn insert_replacing_selection(&mut self, value: &str) -> bool {
        if let Some((start, end)) = self.selection_range() {
            let changed = &self.text[start..end] != value;
            self.apply_edit(start..end, value);
            changed
        } else {
            self.insert_at(self.cursor, value);
            true
        }
    }

    pub fn newline(&mut self) {
        self.insert_char('\n');
    }

    pub fn backspace(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let Some(prev) = prev_boundary(&self.text, self.cursor) else {
            return;
        };
        self.delete_range(prev..self.cursor);
    }

    pub fn delete_forward(&mut self) {
        if self.delete_selection() {
            return;
        }
        if let Some(next) = next_boundary(&self.text, self.cursor) {
            self.delete_range(self.cursor..next);
        }
    }

    pub fn delete_word_backward(&mut self) {
        if self.delete_selection() {
            return;
        }
        let pos = self.cursor.min(self.text.len());
        if pos == 0 {
            return;
        }
        let head = &self.text[..pos];
        let mut idx = head.len();
        while let Some((p, ch)) = head[..idx].char_indices().next_back() {
            if ch.is_whitespace() && ch != '\n' {
                idx = p;
            } else {
                break;
            }
        }
        if idx == head.len() {
            if let Some((p, '\n')) = head.char_indices().next_back() {
                self.delete_range(p..pos);
                return;
            }
        }
        while let Some((p, ch)) = head[..idx].char_indices().next_back() {
            if !ch.is_whitespace() {
                idx = p;
            } else {
                break;
            }
        }
        if idx < pos {
            self.delete_range(idx..pos);
        }
    }

    pub fn clear(&mut self) {
        if self.text.is_empty() && self.pending_images.is_empty() {
            return;
        }
        let cursor_before = self.cursor;
        let removed = if self.text.is_empty() {
            String::new()
        } else {
            std::mem::take(&mut self.text)
        };
        self.cursor = 0;
        self.anchor = None;
        self.pending_images.clear();
        self.pending_preview = None;
        self.push_undo(EditDelta {
            start: 0,
            removed,
            inserted: String::new(),
            cursor_before,
            cursor_after: 0,
        });
        self.redo.clear();
    }

    pub fn stage_inline_image(
        &mut self,
        bytes: Vec<u8>,
        mime_type: &str,
        file_name: Option<String>,
    ) -> String {
        let preview = img_preview::decode_and_render_halfblocks(&bytes, 24, 5, (20, 22, 26)).ok();
        self.stage_inline_image_with_preview(bytes, mime_type, file_name, preview)
    }

    pub fn stage_inline_image_with_preview(
        &mut self,
        bytes: Vec<u8>,
        mime_type: &str,
        file_name: Option<String>,
        preview: Option<RenderedTerminalImage>,
    ) -> String {
        self.pending_preview = preview;
        let idx = self.pending_images.len() + 1;
        let temp_id = idx.to_string();
        let content_id = format!("inline-img-{idx}@notion-cli");
        let name = file_name.unwrap_or_else(|| format!("screenshot-{idx}.png"));
        self.pending_images.push(InlineImageUpload {
            temp_id,
            mime_type: mime_type.to_string(),
            bytes,
            file_name: Some(name),
        });
        content_id
    }

    pub fn load_text(&mut self, value: &str) {
        self.text = normalize(value);
        self.cursor = self.text.len();
        self.anchor = None;
        self.undo.clear();
        self.redo.clear();
    }

    pub fn load_text_cursor_start(&mut self, value: &str) {
        self.text = normalize(value);
        self.cursor = 0;
        self.anchor = None;
        self.undo.clear();
        self.redo.clear();
    }

    fn insert_at(&mut self, pos: usize, value: &str) {
        if value.is_empty() || pos > self.text.len() || !self.text.is_char_boundary(pos) {
            return;
        }
        self.apply_edit(pos..pos, value);
    }

    pub(super) fn delete_range(&mut self, range: Range<usize>) {
        if range.start >= range.end
            || range.end > self.text.len()
            || !self.text.is_char_boundary(range.start)
            || !self.text.is_char_boundary(range.end)
        {
            return;
        }
        self.apply_edit(range, "");
    }

    fn apply_edit(&mut self, range: Range<usize>, inserted: &str) {
        if range.start > range.end
            || range.end > self.text.len()
            || !self.text.is_char_boundary(range.start)
            || !self.text.is_char_boundary(range.end)
        {
            return;
        }
        let cursor_before = self.cursor;
        let removed = self.text[range.start..range.end].to_string();
        let inserted_owned = inserted.to_string();
        let cursor_after = range.start + inserted_owned.len();
        self.text.replace_range(range.clone(), inserted);
        self.cursor = cursor_after;
        self.anchor = None;
        self.push_undo(EditDelta {
            start: range.start,
            removed,
            inserted: inserted_owned,
            cursor_before,
            cursor_after,
        });
        self.redo.clear();
    }

    // ------------------------------------------------------------------
    // Undo / Redo
    // ------------------------------------------------------------------

    fn push_undo(&mut self, delta: EditDelta) {
        self.undo.push_back(delta);
        while self.undo.len() > MAX_UNDO {
            self.undo.pop_front();
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(mut delta) = self.undo.pop_back() else {
            return false;
        };
        let end = delta.start.saturating_add(delta.inserted.len());
        debug_assert!(
            end <= self.text.len()
                && self.text.is_char_boundary(delta.start)
                && self.text.is_char_boundary(end)
                && self.text[delta.start..end] == delta.inserted
        );
        delta.cursor_after = self.cursor;
        self.text.replace_range(delta.start..end, &delta.removed);
        self.restore_cursor(delta.cursor_before);
        self.redo.push(delta);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(mut delta) = self.redo.pop() else {
            return false;
        };
        let end = delta.start.saturating_add(delta.removed.len());
        debug_assert!(
            end <= self.text.len()
                && self.text.is_char_boundary(delta.start)
                && self.text.is_char_boundary(end)
                && self.text[delta.start..end] == delta.removed
        );
        delta.cursor_before = self.cursor;
        self.text.replace_range(delta.start..end, &delta.inserted);
        self.restore_cursor(delta.cursor_after);
        self.push_undo(delta);
        true
    }

    fn restore_cursor(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.text.len());
        while !self.text.is_char_boundary(self.cursor) {
            self.cursor = self.cursor.saturating_sub(1);
        }
        self.anchor = None;
    }
}
