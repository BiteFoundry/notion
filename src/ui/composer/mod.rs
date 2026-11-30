//! Reusable multiline soft-wrapped Markdown editor: UTF-8 char-boundary
//! cursor/selection/undo/redo, clipboard image staging (`cid:` inline images),
//! and external `$EDITOR` editing.

mod editing;
mod layout;
mod media;
mod selection;

use std::collections::VecDeque;

pub use crate::editor::external_edit;

use crate::{img_preview::RenderedTerminalImage, models::InlineImageUpload};

pub use self::{
    layout::{normalize, slice_display_window, text_layout, truncate_display},
    media::{encode_rgba_to_png, save_clipboard_rgba_to_temp_png},
};

const MAX_UNDO: usize = 200;

#[derive(Debug, Clone, Default)]
struct EditDelta {
    start: usize,
    removed: String,
    inserted: String,
    cursor_before: usize,
    cursor_after: usize,
}

/// Alias used by in-terminal Markdown editors (e.g. `InlinePageEditor`).
pub type MultiLineComposer = ComposerState;

#[derive(Debug, Clone)]
pub struct ComposerState {
    text: String,
    cursor: usize,
    pub pending_images: Vec<InlineImageUpload>,
    pub pending_preview: Option<RenderedTerminalImage>,
    pub last_inner_width: u16,
    anchor: Option<usize>,
    undo: VecDeque<EditDelta>,
    redo: Vec<EditDelta>,
}

impl PartialEq for ComposerState {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
            && self.cursor == other.cursor
            && self.pending_images.len() == other.pending_images.len()
    }
}

impl Eq for ComposerState {}

impl Default for ComposerState {
    fn default() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            pending_images: Vec::new(),
            pending_preview: None,
            last_inner_width: 72,
            anchor: None,
            undo: VecDeque::new(),
            redo: Vec::new(),
        }
    }
}

impl ComposerState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.pending_images.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn composer_with(text: &str) -> ComposerState {
        let mut composer = ComposerState::new();
        composer.insert_str(text);
        composer
    }

    #[test]
    fn insert_and_backspace_utf8() {
        let mut composer = ComposerState::new();
        composer.insert_char('é');
        composer.insert_char('a');
        assert_eq!(composer.text(), "éa");
        composer.backspace();
        assert_eq!(composer.text(), "é");
        composer.backspace();
        assert_eq!(composer.text(), "");
        composer.backspace();
    }

    #[test]
    fn cursor_moves_across_utf8_lines() {
        let mut composer = composer_with("ab\néα");
        assert_eq!(composer.cursor(), 7);
        composer.move_left(false);
        assert_eq!(composer.cursor(), 5);
        composer.move_home(false);
        assert_eq!(composer.cursor(), 3);
        composer.move_up(false);
        assert_eq!(composer.cursor(), 0);
        composer.move_end(false);
        assert_eq!(composer.cursor(), 2);
        composer.move_down(false);
        assert_eq!(composer.cursor(), 7);
    }

    #[test]
    fn undo_redo_and_selection_work() {
        let mut composer = composer_with("hello");
        composer.select_all();
        assert_eq!(composer.selected_text(), Some("hello"));
        composer.insert_char('X');
        assert_eq!(composer.text(), "X");
        assert!(composer.undo());
        assert_eq!(composer.text(), "hello");
        assert!(composer.redo());
        assert_eq!(composer.text(), "X");
    }

    #[test]
    fn stage_inline_image_makes_composer_non_empty() {
        let mut composer = ComposerState::new();
        assert!(composer.is_empty());
        let png = encode_rgba_to_png(2, 2, vec![255; 16]).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let cid = composer.stage_inline_image(png, "image/png", Some("clip.png".into()));
        assert!(!composer.is_empty());
        assert_eq!(composer.pending_images.len(), 1);
        assert!(cid.contains("notion-cli"));
        assert_eq!(
            encode_rgba_to_png(0, 2, vec![]),
            Err("Clipboard has 0x0 image data".to_string())
        );

        let dir = tempfile::tempdir().unwrap();
        let (path, saved_bytes) =
            save_clipboard_rgba_to_temp_png(dir.path(), 1_732_000_000_123, 2, 2, vec![255; 16])
                .unwrap();
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some("notion-pasted-1732000000123.png")
        );
        assert!(path.is_file());
        assert_eq!(std::fs::read(&path).unwrap(), saved_bytes);
        assert!(saved_bytes.starts_with(b"\x89PNG"));
    }

    #[test]
    fn text_layout_wrap_boundary_places_cursor_on_next_row() {
        let (lines, row, col) = text_layout("abcdeX", 5, 5);
        assert_eq!(lines, vec![(0, 5), (5, 6)]);
        assert_eq!((row, col), (1, 0));

        let (_, tab_row, tab_col) = text_layout("\ta", 10, 1);
        assert_eq!((tab_row, tab_col), (0, 4));

        let (win, ccol) = slice_display_window("0123456789ABCDEF", 16, 8);
        assert_eq!(win.len(), 7);
        assert!(ccol < 8);
    }

    fn history_bytes<'a>(deltas: impl IntoIterator<Item = &'a EditDelta>) -> usize {
        deltas
            .into_iter()
            .map(|d| d.removed.len() + d.inserted.len())
            .sum()
    }

    fn assert_state(composer: &ComposerState, text: &str, cursor: usize) {
        assert_eq!((composer.text(), composer.cursor()), (text, cursor));
    }

    fn insert_ascii_chars(composer: &mut ComposerState, count: usize, base: u8) {
        for i in 0..count {
            composer.insert_char((base + (i % 26) as u8) as char);
        }
    }

    #[test]
    fn edit_delta_history_is_proportional_to_changes_on_large_doc() {
        let initial = format!("{}\n", vec!["a".repeat(512); 1000].join("\n\n"));
        assert_eq!(initial.len(), 513_999);

        let mut composer = ComposerState::new();
        composer.load_text_cursor_start(&initial);
        assert_eq!(
            (history_bytes(&composer.undo), history_bytes(&composer.redo)),
            (0, 0)
        );

        insert_ascii_chars(&mut composer, MAX_UNDO, b'A');
        let after_200 = composer.text().to_string();
        assert_eq!(after_200.len(), initial.len() + MAX_UNDO);
        assert_eq!((composer.undo.len(), composer.redo.len()), (MAX_UNDO, 0));
        assert_eq!(history_bytes(&composer.undo), MAX_UNDO);

        for _ in 0..MAX_UNDO {
            assert!(composer.undo());
        }
        assert!(!composer.undo());
        assert_state(&composer, &initial, 0);
        assert_eq!(
            (composer.undo.len(), history_bytes(&composer.redo)),
            (0, MAX_UNDO)
        );

        for _ in 0..MAX_UNDO {
            assert!(composer.redo());
        }
        assert!(!composer.redo());
        assert_state(&composer, &after_200, MAX_UNDO);
        assert_eq!(history_bytes(&composer.undo), MAX_UNDO);

        composer.move_doc_end(false);
        let end_before = composer.cursor();
        composer.insert_str("!?");
        assert_eq!(
            (composer.undo.len(), history_bytes(&composer.undo)),
            (MAX_UNDO, MAX_UNDO + 1)
        );
        assert!(composer.text().ends_with("!?") && composer.cursor() == end_before + 2);
        assert!(composer.undo());
        assert_state(&composer, &after_200, end_before);
        assert!(composer.redo());
        assert!(composer.text().ends_with("!?") && composer.cursor() == end_before + 2);
    }

    #[test]
    fn undo_history_caps_at_200_steps_and_evicts_oldest() {
        let mut composer = ComposerState::new();
        insert_ascii_chars(&mut composer, 250, b'a');
        let full = composer.text().to_string();
        assert_eq!(
            (composer.undo.len(), history_bytes(&composer.undo)),
            (MAX_UNDO, MAX_UNDO)
        );

        let undone = std::iter::from_fn(|| composer.undo().then_some(())).count();
        assert_eq!(undone, MAX_UNDO);
        assert_state(&composer, &full[..50], 50);

        let redone = std::iter::from_fn(|| composer.redo().then_some(())).count();
        assert_eq!(redone, MAX_UNDO);
        assert_state(&composer, &full, 250);
    }

    #[test]
    fn undo_followed_by_new_edit_clears_redo_stack() {
        let mut composer = ComposerState::new();
        insert_ascii_chars(&mut composer, 3, b'a');
        assert!(composer.undo() && composer.undo());
        assert_state(&composer, "a", 1);

        composer.insert_char('Z');
        assert_state(&composer, "aZ", 2);
        assert_eq!((composer.redo.len(), history_bytes(&composer.redo)), (0, 0));
        assert!(!composer.redo());

        assert!(composer.undo());
        assert_state(&composer, "a", 1);
        assert!(composer.redo());
        assert_state(&composer, "aZ", 2);
    }

    #[test]
    fn utf8_korean_emoji_selection_replace_delete_and_normalization() {
        let mut composer = composer_with("안녕 🚀 세계\r\n다음줄\r끝");
        assert_eq!(
            (composer.text(), composer.undo.len()),
            ("안녕 🚀 세계\n다음줄\n끝", 1)
        );

        let (sel_start, sel_end) = ("안녕 ".len(), "안녕 🚀 세계".len());
        composer.set_cursor(sel_start);
        for _ in 0..4 {
            composer.move_right(true);
        }
        assert_eq!(composer.selected_text(), Some("🚀 세계"));
        composer.insert_str("🎉변경");
        assert_state(
            &composer,
            "안녕 🎉변경\n다음줄\n끝",
            sel_start + "🎉변경".len(),
        );
        assert!(!composer.has_selection() && composer.undo.len() == 2);
        assert!(composer.undo());
        assert_state(&composer, "안녕 🚀 세계\n다음줄\n끝", sel_end);
        assert!(composer.redo());
        assert_state(
            &composer,
            "안녕 🎉변경\n다음줄\n끝",
            sel_start + "🎉변경".len(),
        );

        // Backward selection over "🎉변경"
        for _ in 0..3 {
            composer.move_left(true);
        }
        assert_eq!(composer.selected_text(), Some("🎉변경"));
        composer.insert_str("한글");
        assert_state(&composer, "안녕 한글\n다음줄\n끝", sel_start + "한글".len());
        assert!(composer.undo());
        assert_state(&composer, "안녕 🎉변경\n다음줄\n끝", sel_start);
        assert!(composer.redo());
        assert_state(&composer, "안녕 한글\n다음줄\n끝", sel_start + "한글".len());

        composer.delete_forward();
        composer.backspace();
        composer.delete_word_backward();
        assert_eq!(composer.text(), "안녕 다음줄\n끝");
        for expected in [
            "안녕 한다음줄\n끝",
            "안녕 한글다음줄\n끝",
            "안녕 한글\n다음줄\n끝",
        ] {
            assert!(composer.undo());
            assert_eq!(composer.text(), expected);
        }
        assert!(composer.redo() && composer.redo() && composer.redo());
        assert_eq!(composer.text(), "안녕 다음줄\n끝");
    }

    #[test]
    fn undo_redo_after_cursor_move_preserves_cursor_restoration_semantics() {
        let mut composer = composer_with("hello");
        composer.insert_char('!');

        // Move cursor before undo -> redo must later restore this moved position (0)
        composer.set_cursor(0);
        assert!(composer.undo());
        assert_state(&composer, "hello", 5);

        // Move cursor before redo -> subsequent undo must restore this moved position (2)
        composer.set_cursor(2);
        assert!(composer.redo());
        assert_state(&composer, "hello!", 0);

        assert!(composer.undo());
        assert_state(&composer, "hello", 2);
    }

    #[test]
    fn clear_and_load_text_reset_semantics() {
        let mut composer = ComposerState::new();
        composer.load_text("alpha\r\nbeta");
        assert_state(&composer, "alpha\nbeta", "alpha\nbeta".len());
        assert_eq!((composer.undo.len(), composer.redo.len()), (0, 0));

        composer.insert_char('!');
        assert!(composer.undo());
        composer.set_cursor(5);
        composer.stage_inline_image_with_preview(vec![1, 2, 3], "image/png", None, None);

        composer.clear();
        assert_state(&composer, "", 0);
        assert!(composer.pending_images.is_empty());
        assert_eq!((composer.undo.len(), composer.redo.len()), (1, 0));
        assert!(composer.undo());
        assert_state(&composer, "alpha\nbeta", 5);
        assert!(composer.redo());
        assert_state(&composer, "", 0);

        // Empty clear without pending images is a no-op; with pending images records 1 undo step
        composer.clear();
        assert_eq!(composer.undo.len(), 1);
        composer.load_text_cursor_start("x\ry");
        assert_state(&composer, "x\ny", 0);
        assert_eq!((composer.undo.len(), composer.redo.len()), (0, 0));

        composer.load_text_cursor_start("");
        composer.stage_inline_image_with_preview(vec![9], "image/png", None, None);
        composer.clear();
        assert!(composer.pending_images.is_empty() && composer.undo.len() == 1 && composer.undo());
    }
}
