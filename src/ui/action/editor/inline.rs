//! Full-page in-place Markdown inline editor action handlers.

use crate::ui::app::{AppState, UiState};

use super::super::Action;

pub(in crate::ui::action) fn handle_inline_editor_action(
    action: &Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    handle_inline_edit_action(action, ui) || handle_inline_nav_action(action, app, ui)
}

fn handle_inline_edit_action(action: &Action, ui: &mut UiState) -> bool {
    match action {
        Action::Input(ch) => {
            let changed = if let Some(ed) = ui.inline_editor.as_mut() {
                ed.follow_cursor = true;
                ed.composer.insert_char(*ch)
            } else {
                false
            };
            if changed {
                AppState::record_inline_mutation(ui);
            }
            true
        }
        Action::Newline | Action::SoftNewline | Action::Activate => {
            if let Some(ed) = ui.inline_editor.as_mut() {
                ed.composer.newline();
                ed.follow_cursor = true;
            }
            AppState::record_inline_mutation(ui);
            true
        }
        Action::Tab => {
            if let Some(ed) = ui.inline_editor.as_mut() {
                ed.composer.insert_str("  ");
                ed.follow_cursor = true;
            }
            AppState::record_inline_mutation(ui);
            true
        }
        Action::Backspace => {
            let changed = if let Some(ed) = ui.inline_editor.as_mut() {
                let before = ed.composer.text().len();
                ed.composer.backspace();
                ed.follow_cursor = true;
                ed.composer.text().len() != before
            } else {
                false
            };
            if changed {
                AppState::record_inline_mutation(ui);
            }
            true
        }
        Action::Delete => {
            let changed = if let Some(ed) = ui.inline_editor.as_mut() {
                let before = ed.composer.text().len();
                ed.composer.delete_forward();
                ed.follow_cursor = true;
                ed.composer.text().len() != before
            } else {
                false
            };
            if changed {
                AppState::record_inline_mutation(ui);
            }
            true
        }
        Action::Paste(text) => {
            let changed = if let Some(ed) = ui.inline_editor.as_mut() {
                ed.follow_cursor = true;
                ed.composer.insert_str(text)
            } else {
                false
            };
            if changed {
                AppState::record_inline_mutation(ui);
            }
            true
        }
        Action::PasteClipboard => {
            if let Ok(mut cb) = arboard::Clipboard::new() {
                if let Ok(text) = cb.get_text() {
                    if !text.is_empty() {
                        let changed = if let Some(ed) = ui.inline_editor.as_mut() {
                            ed.follow_cursor = true;
                            ed.composer.insert_str(&text)
                        } else {
                            false
                        };
                        if changed {
                            AppState::record_inline_mutation(ui);
                        }
                    }
                }
            }
            true
        }
        Action::Undo => {
            let changed = if let Some(ed) = ui.inline_editor.as_mut() {
                let ok = ed.composer.undo();
                ed.follow_cursor = true;
                ok
            } else {
                false
            };
            if changed {
                AppState::record_inline_mutation(ui);
            }
            true
        }
        Action::Redo => {
            let changed = if let Some(ed) = ui.inline_editor.as_mut() {
                let ok = ed.composer.redo();
                ed.follow_cursor = true;
                ok
            } else {
                false
            };
            if changed {
                AppState::record_inline_mutation(ui);
            }
            true
        }
        _ => false,
    }
}

fn handle_inline_nav_action(action: &Action, app: &mut AppState, ui: &mut UiState) -> bool {
    match action {
        Action::CursorLeft => {
            if let Some(ed) = ui.inline_editor.as_mut() {
                ed.composer.move_left(false);
                ed.follow_cursor = true;
            }
            true
        }
        Action::CursorRight => {
            if let Some(ed) = ui.inline_editor.as_mut() {
                ed.composer.move_right(false);
                ed.follow_cursor = true;
            }
            true
        }
        Action::CursorUp | Action::MoveUp => {
            if let Some(ed) = ui.inline_editor.as_mut() {
                ed.composer.move_up(false);
                ed.follow_cursor = true;
            }
            true
        }
        Action::CursorDown | Action::MoveDown => {
            if let Some(ed) = ui.inline_editor.as_mut() {
                ed.composer.move_down(false);
                ed.follow_cursor = true;
            }
            true
        }
        Action::CursorHome => {
            if let Some(ed) = ui.inline_editor.as_mut() {
                ed.composer.move_home(false);
                ed.follow_cursor = true;
            }
            true
        }
        Action::CursorEnd => {
            if let Some(ed) = ui.inline_editor.as_mut() {
                ed.composer.move_end(false);
                ed.follow_cursor = true;
            }
            true
        }
        Action::PageUp => {
            if let Some(ed) = ui.inline_editor.as_mut() {
                let steps = ed.last_viewport_height.saturating_sub(2).max(5);
                for _ in 0..steps {
                    ed.composer.move_up(false);
                }
                ed.follow_cursor = true;
            }
            true
        }
        Action::PageDown => {
            if let Some(ed) = ui.inline_editor.as_mut() {
                let steps = ed.last_viewport_height.saturating_sub(2).max(5);
                for _ in 0..steps {
                    ed.composer.move_down(false);
                }
                ed.follow_cursor = true;
            }
            true
        }
        Action::CloseOverlay | Action::CancelInlineEdit => {
            app.handle_inline_editor_escape(ui);
            true
        }
        _ => false,
    }
}
