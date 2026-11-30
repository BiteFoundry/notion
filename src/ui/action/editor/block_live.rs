//! Notion Native Block-Live editor action handlers.

use crate::ui::app::{AppState, UiState};

use super::super::Action;

pub(in crate::ui::action) fn handle_block_editor_action(
    action: &Action,
    app: &mut AppState,
    ui: &mut UiState,
) -> bool {
    handle_block_edit_action(action, app, ui) || handle_block_nav_action(action, app, ui)
}

fn handle_block_edit_action(action: &Action, app: &mut AppState, ui: &mut UiState) -> bool {
    match action {
        Action::Input(ch) => {
            let changed = if let Some(bed) = ui.block_editor.as_mut() {
                let ok = bed.composer.insert_char(*ch);
                if ok {
                    bed.dirty = true;
                }
                ok
            } else {
                false
            };
            if changed {
                let converted = if *ch == ' ' {
                    app.try_convert_block_markdown_prefix(ui)
                } else {
                    false
                };
                if !converted {
                    app.sync_active_block_to_detail(ui);
                }
                ui.canvas_follow_selected = true;
            }
            true
        }
        Action::SoftNewline => {
            if let Some(bed) = ui.block_editor.as_mut() {
                bed.composer.newline();
                bed.dirty = true;
            }
            app.sync_active_block_to_detail(ui);
            ui.canvas_follow_selected = true;
            true
        }
        Action::Newline | Action::Activate => {
            let is_code = ui.block_editor.as_ref().is_some_and(|b| b.is_code());
            if is_code {
                if let Some(bed) = ui.block_editor.as_mut() {
                    bed.composer.newline();
                    bed.dirty = true;
                }
                app.sync_active_block_to_detail(ui);
                ui.canvas_follow_selected = true;
            } else {
                let _ = app.split_active_block_on_enter(ui);
            }
            true
        }
        Action::Tab => {
            if let Some(bed) = ui.block_editor.as_mut() {
                bed.composer.insert_str("  ");
                bed.dirty = true;
            }
            app.sync_active_block_to_detail(ui);
            ui.canvas_follow_selected = true;
            true
        }
        Action::Backspace => {
            if app.try_revert_block_to_paragraph_on_backspace(ui) {
                ui.canvas_follow_selected = true;
                return true;
            }
            let changed = if let Some(bed) = ui.block_editor.as_mut() {
                let before = bed.composer.text().len();
                bed.composer.backspace();
                let diff = bed.composer.text().len() != before;
                if diff {
                    bed.dirty = true;
                }
                diff
            } else {
                false
            };
            if changed {
                app.sync_active_block_to_detail(ui);
                ui.canvas_follow_selected = true;
            }
            true
        }
        Action::Delete => {
            let changed = if let Some(bed) = ui.block_editor.as_mut() {
                let before = bed.composer.text().len();
                bed.composer.delete_forward();
                let diff = bed.composer.text().len() != before;
                if diff {
                    bed.dirty = true;
                }
                diff
            } else {
                false
            };
            if changed {
                app.sync_active_block_to_detail(ui);
                ui.canvas_follow_selected = true;
            }
            true
        }
        Action::Paste(text) => {
            paste_into_block_editor(text, app, ui);
            true
        }
        Action::PasteClipboard => {
            if let Ok(mut cb) = arboard::Clipboard::new() {
                if let Ok(text) = cb.get_text() {
                    if !text.is_empty() {
                        paste_into_block_editor(&text, app, ui);
                    }
                }
            }
            true
        }
        Action::Undo => {
            let changed = if let Some(bed) = ui.block_editor.as_mut() {
                let ok = bed.composer.undo();
                if ok {
                    bed.dirty = true;
                }
                ok
            } else {
                false
            };
            if changed {
                app.sync_active_block_to_detail(ui);
                ui.canvas_follow_selected = true;
            }
            true
        }
        Action::Redo => {
            let changed = if let Some(bed) = ui.block_editor.as_mut() {
                let ok = bed.composer.redo();
                if ok {
                    bed.dirty = true;
                }
                ok
            } else {
                false
            };
            if changed {
                app.sync_active_block_to_detail(ui);
                ui.canvas_follow_selected = true;
            }
            true
        }
        _ => false,
    }
}

fn paste_into_block_editor(text: &str, app: &mut AppState, ui: &mut UiState) {
    let changed = if let Some(bed) = ui.block_editor.as_mut() {
        let ok = bed.composer.insert_str(text);
        if ok {
            bed.dirty = true;
        }
        ok
    } else {
        false
    };
    if changed {
        app.sync_active_block_to_detail(ui);
        ui.canvas_follow_selected = true;
    }
}

fn handle_block_nav_action(action: &Action, app: &mut AppState, ui: &mut UiState) -> bool {
    match action {
        Action::CursorLeft => {
            if let Some(bed) = ui.block_editor.as_mut() {
                bed.composer.move_left(false);
            }
            ui.canvas_follow_selected = true;
            true
        }
        Action::CursorRight => {
            if let Some(bed) = ui.block_editor.as_mut() {
                bed.composer.move_right(false);
            }
            ui.canvas_follow_selected = true;
            true
        }
        Action::CursorUp | Action::MoveUp => {
            let moved_within = ui
                .block_editor
                .as_mut()
                .is_some_and(|bed| bed.move_visual_up());
            if moved_within {
                ui.canvas_follow_selected = true;
            } else {
                let _ = app.navigate_block_editor(ui, -1);
            }
            true
        }
        Action::CursorDown | Action::MoveDown => {
            let moved_within = ui
                .block_editor
                .as_mut()
                .is_some_and(|bed| bed.move_visual_down());
            if moved_within {
                ui.canvas_follow_selected = true;
            } else {
                let _ = app.navigate_block_editor(ui, 1);
            }
            true
        }
        Action::CursorHome => {
            if let Some(bed) = ui.block_editor.as_mut() {
                bed.composer.move_home(false);
            }
            ui.canvas_follow_selected = true;
            true
        }
        Action::CursorEnd => {
            if let Some(bed) = ui.block_editor.as_mut() {
                bed.composer.move_end(false);
            }
            ui.canvas_follow_selected = true;
            true
        }
        Action::PageUp => {
            let _ = app.navigate_block_editor(ui, -1);
            true
        }
        Action::PageDown => {
            let _ = app.navigate_block_editor(ui, 1);
            true
        }
        Action::CloseOverlay | Action::CancelInlineEdit => {
            app.commit_and_sync_block_editor(ui, true);
            true
        }
        _ => false,
    }
}
