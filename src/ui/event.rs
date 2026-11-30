//! Terminal keyboard & mouse event -> `Action` translation.

use std::time::Instant;

use bitefoundry_tui_chrome::{
    is_actionable_key, normalize_ime_key, printable_text_char, WHICH_KEY_TIMEOUT,
};
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use crate::{
    models::DatabaseViewMode,
    ui::{
        action::Action,
        app::{Focus, UiState},
        hitmap::{HitMap, HitTarget},
        keymap::{KeyCommand, KeyMap},
        overlays::OverlayKind,
    },
};

/// Leader-aware key event resolver that handles active `which-key` leader states
/// (including expiry, `Esc` cancel, and Korean 2-beolsik IME chord normalization)
/// before falling back to [`key_to_action`].
pub fn resolve_key_with_leader(
    key: KeyEvent,
    ui: &mut UiState,
    is_database_active: bool,
) -> Option<Action> {
    if !is_actionable_key(key) {
        return None;
    }

    let now = Instant::now();
    if let Some(leader) = ui.leader {
        if leader.is_expired(now, WHICH_KEY_TIMEOUT)
            || !ui.overlays.is_empty()
            || ui.accepts_text_input()
        {
            ui.leader = None;
        } else {
            let norm = normalize_ime_key(key);
            if norm.code == KeyCode::Esc {
                return Some(Action::CancelLeader);
            }
            if matches!(norm.code, KeyCode::Char('c' | 'C'))
                && norm.modifiers.contains(KeyModifiers::CONTROL)
            {
                ui.leader = None;
                return Some(Action::Quit);
            }
            let has_ctrl_or_alt = norm
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
            if !has_ctrl_or_alt {
                if let KeyCode::Char(ch) = norm.code {
                    return Some(Action::LeaderChord(ch));
                }
            }
            // Any non-chord key cancels the pending leader and falls through normally.
            ui.leader = None;
        }
    }

    key_to_action(
        key,
        ui.focus(),
        &ui.keymap,
        ui.accepts_text_input(),
        is_database_active,
        ui.db_view_mode,
    )
    .or_else(|| (key.code == KeyCode::BackTab).then_some(Action::PrevFocus))
}

pub fn key_to_action(
    key: KeyEvent,
    focus: Focus,
    keymap: &KeyMap,
    text_input: bool,
    is_database_active: bool,
    db_view_mode: DatabaseViewMode,
) -> Option<Action> {
    if !is_actionable_key(key) {
        return None;
    }

    let cmd_key = normalize_ime_key(key);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    if alt && !ctrl && matches!(cmd_key.code, KeyCode::Char('m') | KeyCode::Char('M')) {
        return Some(Action::ToggleMouseCapture);
    }

    if focus == Focus::Overlay {
        if let Some(cmd) = keymap.resolve_overlay_global(&cmd_key, text_input) {
            return match cmd {
                KeyCommand::Quit => Some(Action::QuitConfirm),
                KeyCommand::SmoothScrollDown => Some(Action::PageDown),
                KeyCommand::SmoothScrollUp => Some(Action::PageUp),
                _ => None,
            };
        }
        if ctrl && key.code == KeyCode::Enter
            || alt && key.code == KeyCode::Enter
            || (ctrl && !alt && matches!(cmd_key.code, KeyCode::Char('s') | KeyCode::Char('S')))
        {
            return Some(Action::OverlaySubmit);
        }
        if ctrl && !alt {
            match cmd_key.code {
                KeyCode::Char('z') | KeyCode::Char('Z') => return Some(Action::Undo),
                KeyCode::Char('y') | KeyCode::Char('Y') => return Some(Action::Redo),
                KeyCode::Char('e') | KeyCode::Char('E') => {
                    return Some(Action::RequestExternalEditor);
                }
                _ => {}
            }
        }
        return match key.code {
            KeyCode::Esc => Some(Action::CloseOverlay),
            KeyCode::Enter if shift => Some(Action::Newline),
            KeyCode::Enter => Some(Action::Activate),
            KeyCode::Tab => Some(Action::Tab),
            KeyCode::BackTab => Some(Action::PrevFocus),
            KeyCode::Backspace => Some(Action::Backspace),
            KeyCode::Delete => Some(Action::Delete),
            KeyCode::Up => Some(Action::MoveUp),
            KeyCode::Down => Some(Action::MoveDown),
            KeyCode::Left => Some(Action::CursorLeft),
            KeyCode::Right => Some(Action::CursorRight),
            KeyCode::Home => Some(Action::CursorHome),
            KeyCode::End => Some(Action::CursorEnd),
            KeyCode::PageUp => Some(Action::PageUp),
            KeyCode::PageDown => Some(Action::PageDown),
            _ => printable_text_char(if text_input { key } else { cmd_key }).map(Action::Input),
        };
    }

    // In-place inline Canvas Markdown editor: route all typing, editing, and navigation keys
    // directly to the inline editor so `q`, `j`, `k`, `e`, space, etc. insert text normally.
    if focus == Focus::Canvas && text_input {
        if ctrl && !alt {
            match cmd_key.code {
                KeyCode::Char('q') | KeyCode::Char('Q') => return Some(Action::QuitConfirm),
                KeyCode::Char('s') | KeyCode::Char('S') => return Some(Action::SaveInlineEdit),
                KeyCode::Char('z') | KeyCode::Char('Z') => return Some(Action::Undo),
                KeyCode::Char('y') | KeyCode::Char('Y') => return Some(Action::Redo),
                KeyCode::Char('e') | KeyCode::Char('E') => {
                    return Some(Action::RequestExternalEditor);
                }
                KeyCode::Char('m') | KeyCode::Char('M') => return Some(Action::ToggleEditorMode),
                KeyCode::Char('v') | KeyCode::Char('V') => return Some(Action::PasteClipboard),
                KeyCode::Char('b') | KeyCode::Char('B') => return Some(Action::ToggleSidebar),
                KeyCode::Char('k')
                | KeyCode::Char('K')
                | KeyCode::Char('p')
                | KeyCode::Char('P') => {
                    return Some(Action::OpenOverlay(OverlayKind::CommandPalette));
                }
                _ => return None,
            }
        }
        if let Some(ch) = printable_text_char(key) {
            return Some(Action::Input(ch));
        }
        if alt {
            return None;
        }
        return match key.code {
            KeyCode::Esc => Some(Action::CancelInlineEdit),
            KeyCode::Enter if shift => Some(Action::SoftNewline),
            KeyCode::Enter => Some(Action::Newline),
            KeyCode::Tab => Some(Action::Tab),
            KeyCode::Backspace => Some(Action::Backspace),
            KeyCode::Delete => Some(Action::Delete),
            KeyCode::Up => Some(Action::CursorUp),
            KeyCode::Down => Some(Action::CursorDown),
            KeyCode::Left => Some(Action::CursorLeft),
            KeyCode::Right => Some(Action::CursorRight),
            KeyCode::Home => Some(Action::CursorHome),
            KeyCode::End => Some(Action::CursorEnd),
            KeyCode::PageUp => Some(Action::PageUp),
            KeyCode::PageDown => Some(Action::PageDown),
            _ => None,
        };
    }

    if let Some(cmd) = keymap.resolve_global(&cmd_key, text_input) {
        return Some(match cmd {
            KeyCommand::Quit => Action::QuitConfirm,
            KeyCommand::CommandPalette => Action::OpenOverlay(OverlayKind::CommandPalette),
            KeyCommand::WorkspaceSwitcher => Action::OpenOverlay(OverlayKind::WorkspaceSwitcher),
            KeyCommand::Settings => Action::OpenOverlay(OverlayKind::Settings),
            KeyCommand::ThemePicker => Action::OpenOverlay(OverlayKind::ThemePicker),
            KeyCommand::Help => Action::OpenOverlay(OverlayKind::Help),
            KeyCommand::Search => Action::OpenSearch,
            KeyCommand::Refresh => Action::RefreshAll,
            KeyCommand::ToggleSidebar => Action::ToggleSidebar,
            KeyCommand::ToggleWidth => Action::TogglePageWidth,
            KeyCommand::ToggleFavorite => Action::ToggleFavorite,
            KeyCommand::ToggleComments => Action::ToggleCommentsDrawer,
            KeyCommand::QuickAppend => Action::OpenQuickAppend,
            KeyCommand::EditPage => Action::OpenPageEditor,
            KeyCommand::EditExternal => Action::RequestExternalEditor,
            KeyCommand::NewPage => Action::OpenNewPageModal,
            KeyCommand::ArchivePage => Action::ConfirmArchivePage,
            KeyCommand::OpenFilePicker => Action::OpenFilePicker,
            KeyCommand::OpenContextMenu => Action::OpenContextMenu { col: 14, row: 4 },
            KeyCommand::OpenLinkExtractor => Action::OpenLinkExtractor,
            KeyCommand::ToggleShowLinkUrls => Action::ToggleShowLinkUrls,
            KeyCommand::OpenImagePreview => Action::OpenImagePreview,
            KeyCommand::OpenAttachments => Action::OpenOverlay(OverlayKind::Attachments),
            KeyCommand::OpenWeb => Action::OpenActiveInBrowser,
            KeyCommand::ToggleZoom => Action::ToggleZoom,
            KeyCommand::BeginLeader(ch) => Action::BeginLeader(ch),
            KeyCommand::PasteClipboard => Action::PasteClipboard,
            KeyCommand::NavigateBack => Action::NavigateBack,
            KeyCommand::SmoothScrollDown if focus == Focus::Sidebar => {
                Action::PreviewScrollHalfPageDown
            }
            KeyCommand::SmoothScrollUp if focus == Focus::Sidebar => {
                Action::PreviewScrollHalfPageUp
            }
            KeyCommand::SmoothScrollDown => Action::PageDown,
            KeyCommand::SmoothScrollUp => Action::PageUp,
            KeyCommand::ToggleMouseCapture => Action::ToggleMouseCapture,
        });
    }

    // Inline comment composer inside Comments Drawer
    if focus == Focus::Comments {
        return match key.code {
            KeyCode::Esc => Some(Action::ToggleCommentsDrawer),
            KeyCode::Tab => Some(Action::NextFocus),
            KeyCode::BackTab => Some(Action::PrevFocus),
            KeyCode::Enter => Some(Action::SubmitCommentReply),
            KeyCode::Backspace => Some(Action::Backspace),
            KeyCode::Up => Some(Action::MoveUp),
            KeyCode::Down => Some(Action::MoveDown),
            _ => printable_text_char(key).map(Action::Input),
        };
    }

    // Database-specific view keys when viewing a Database in the main Canvas
    if is_database_active && focus == Focus::Canvas {
        match cmd_key.code {
            KeyCode::Char('1') => return Some(Action::SetDbViewMode(DatabaseViewMode::Table)),
            KeyCode::Char('2') => return Some(Action::SetDbViewMode(DatabaseViewMode::Board)),
            KeyCode::Char('3') => return Some(Action::SetDbViewMode(DatabaseViewMode::List)),
            KeyCode::Char('f') => return Some(Action::OpenDbFilter),
            KeyCode::Char('s') => return Some(Action::CycleDbSort),
            KeyCode::Char('m') if db_view_mode == DatabaseViewMode::Board => {
                return Some(Action::BoardMoveCardNextColumn);
            }
            KeyCode::Char('h') | KeyCode::Left if db_view_mode == DatabaseViewMode::Board => {
                return Some(Action::BoardPrevColumn);
            }
            KeyCode::Char('l') | KeyCode::Right if db_view_mode == DatabaseViewMode::Board => {
                return Some(Action::BoardNextColumn);
            }
            _ => {}
        }
    }

    // Page-canvas-specific keys
    if !is_database_active && focus == Focus::Canvas {
        if ctrl && !alt && matches!(cmd_key.code, KeyCode::Char('m') | KeyCode::Char('M')) {
            return Some(Action::ToggleEditorMode);
        }
        match cmd_key.code {
            KeyCode::Char(' ') | KeyCode::Char('x') => return Some(Action::ToggleActiveBlock),
            KeyCode::Char('i') => return Some(Action::OpenBlockEditor),
            KeyCode::Char('h') => return Some(Action::ToggleShowLinkUrls),
            KeyCode::Char('f') => return Some(Action::ToggleFavorite),
            _ => {}
        }
    }

    // Sidebar list-focus preview scrolling (`J`/`K` scroll the right-hand page/database preview
    // directly without moving focus; `Ctrl+D`/`Ctrl+U` are handled above in `resolve_global`).
    if focus == Focus::Sidebar && !ctrl && !alt {
        match cmd_key.code {
            KeyCode::Char('J') => return Some(Action::PreviewScrollDown),
            KeyCode::Char('K') => return Some(Action::PreviewScrollUp),
            _ => {}
        }
    }

    match cmd_key.code {
        KeyCode::Esc => Some(Action::CloseOverlay),
        KeyCode::Tab => Some(Action::NextFocus),
        KeyCode::BackTab => Some(Action::PrevFocus),
        KeyCode::Enter => Some(Action::Activate),
        KeyCode::Up | KeyCode::Char('k') => Some(Action::MoveUp),
        KeyCode::Down | KeyCode::Char('j') => Some(Action::MoveDown),
        KeyCode::Left => Some(Action::SidebarCollapseOrPrevFocus),
        KeyCode::Right => Some(Action::SidebarExpandOrNextFocus),
        KeyCode::Char(' ') if focus == Focus::Sidebar => Some(Action::Activate),
        KeyCode::Char('f') => Some(Action::ToggleFavorite),
        KeyCode::PageUp => Some(Action::PageUp),
        KeyCode::PageDown => Some(Action::PageDown),
        KeyCode::Home => Some(Action::ScrollTop),
        KeyCode::End | KeyCode::Char('G') => Some(Action::ScrollBottom),
        KeyCode::Char('q') => Some(Action::QuitConfirm),
        _ => None,
    }
}

pub fn mouse_to_action(mouse: MouseEvent, hitmap: &HitMap) -> Option<Action> {
    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            let target = hitmap.hit(mouse.row, mouse.column)?;
            Some(Action::MouseClick {
                target,
                col: mouse.column,
                row: mouse.row,
            })
        }
        MouseEventKind::Drag(MouseButton::Left) => Some(Action::MouseDrag {
            col: mouse.column,
            row: mouse.row,
        }),
        MouseEventKind::Up(MouseButton::Left) => Some(Action::MouseUp {
            col: mouse.column,
            row: mouse.row,
        }),
        MouseEventKind::Moved => Some(Action::MouseMove {
            col: mouse.column,
            row: mouse.row,
        }),
        MouseEventKind::Down(MouseButton::Right) => {
            let target = hitmap.hit(mouse.row, mouse.column);
            if matches!(
                target,
                Some(
                    HitTarget::OverlayBackdrop
                        | HitTarget::OverlayBody
                        | HitTarget::OverlayItem { .. }
                        | HitTarget::ThemePickerFilter
                        | HitTarget::ThemePickerRow(_)
                )
            ) {
                return None;
            }
            Some(Action::RightClick {
                col: mouse.column,
                row: mouse.row,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn test_overlay_focus_preserves_single_char_inputs_without_global_hijack() {
        let keymap = KeyMap;

        // Non-text overlays (`text_input == false`) must receive all single-char overlay shortcuts
        // as `Action::Input(ch)` instead of being hijacked by global shortcuts.
        for ch in [
            'v', '[', ']', 'o', 'y', '?', '+', '-', '0', 'p', 'd', 'j', 'k', 'g', 'G', 'h', 'l',
            '1', '9', 'z', 'n', 'u', '/', '.', 'w', 'C', 'a', 'e', 'D', 'A',
        ] {
            let act = key_to_action(
                press(KeyCode::Char(ch), KeyModifiers::NONE),
                Focus::Overlay,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            );
            assert_eq!(
                act,
                Some(Action::Input(ch)),
                "overlay focus should deliver '{ch}' as Action::Input('{ch}')"
            );
        }

        // Navigation & editing keys route directly to the overlay instead of global Backspace/Delete.
        assert_eq!(
            key_to_action(
                press(KeyCode::Backspace, KeyModifiers::NONE),
                Focus::Overlay,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::Backspace)
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Delete, KeyModifiers::NONE),
                Focus::Overlay,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::Delete)
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Left, KeyModifiers::NONE),
                Focus::Overlay,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::CursorLeft)
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::End, KeyModifiers::NONE),
                Focus::Overlay,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::CursorEnd)
        );

        // Allowed overlay globals: Ctrl+Q always, and Ctrl+D / Ctrl+U when `!text_input`.
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('q'), KeyModifiers::CONTROL),
                Focus::Overlay,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::QuitConfirm)
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('q'), KeyModifiers::CONTROL),
                Focus::Overlay,
                &keymap,
                true,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::QuitConfirm)
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('d'), KeyModifiers::CONTROL),
                Focus::Overlay,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::PageDown)
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('u'), KeyModifiers::CONTROL),
                Focus::Overlay,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::PageUp)
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('d'), KeyModifiers::CONTROL),
                Focus::Overlay,
                &keymap,
                true,
                false,
                DatabaseViewMode::Table,
            ),
            None
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('u'), KeyModifiers::CONTROL),
                Focus::Overlay,
                &keymap,
                true,
                false,
                DatabaseViewMode::Table,
            ),
            None
        );

        // Other global shortcuts (e.g. Ctrl+K, Ctrl+B, F5, Alt+V) must not hijack an active overlay.
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('k'), KeyModifiers::CONTROL),
                Focus::Overlay,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            None
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('v'), KeyModifiers::ALT),
                Focus::Overlay,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            None
        );

        // Non-overlay focus still resolves global shortcuts normally.
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('v'), KeyModifiers::NONE),
                Focus::Canvas,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::OpenImagePreview)
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('['), KeyModifiers::NONE),
                Focus::Canvas,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::ToggleSidebar)
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('?'), KeyModifiers::NONE),
                Focus::Canvas,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::OpenOverlay(OverlayKind::Help))
        );
    }

    #[test]
    fn test_p0_actionable_key_altgr_and_korean_ime_handling() {
        use ratatui::crossterm::event::KeyEventKind;

        let keymap = KeyMap;
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;

        // 1. KeyEventKind::Release is always ignored; Repeat is actionable.
        assert_eq!(
            key_to_action(
                KeyEvent::new_with_kind(
                    KeyCode::Char('q'),
                    KeyModifiers::NONE,
                    KeyEventKind::Release
                ),
                Focus::Canvas,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            None
        );
        assert_eq!(
            key_to_action(
                KeyEvent::new_with_kind(
                    KeyCode::Char('j'),
                    KeyModifiers::NONE,
                    KeyEventKind::Repeat
                ),
                Focus::Canvas,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::MoveDown)
        );

        // 2. Windows European AltGr symbols work in inline editor, overlay text input, and comments.
        for ch in ['@', '€', '{', '}', '[', ']', '\\'] {
            for (focus, text_input) in [
                (Focus::Canvas, true),
                (Focus::Overlay, true),
                (Focus::Comments, true),
            ] {
                assert_eq!(
                    key_to_action(
                        press(KeyCode::Char(ch), altgr),
                        focus,
                        &keymap,
                        text_input,
                        false,
                        DatabaseViewMode::Table,
                    ),
                    Some(Action::Input(ch)),
                    "AltGr `{ch}` must insert in {focus:?}"
                );
            }
        }

        // 3. Korean 2-beolsik IME normalizes in command mode (and Ctrl/Alt shortcuts),
        //    but NEVER normalizes during text typing!
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('ㅂ'), KeyModifiers::NONE),
                Focus::Canvas,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::QuitConfirm)
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('ㅓ'), KeyModifiers::NONE),
                Focus::Canvas,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::MoveDown)
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('ㅡ'), KeyModifiers::ALT),
                Focus::Canvas,
                &keymap,
                false,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::ToggleMouseCapture)
        );
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('ㅂ'), KeyModifiers::CONTROL),
                Focus::Canvas,
                &keymap,
                true,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::QuitConfirm)
        );
        for (focus, text_input) in [
            (Focus::Canvas, true),
            (Focus::Overlay, true),
            (Focus::Comments, true),
        ] {
            assert_eq!(
                key_to_action(
                    press(KeyCode::Char('ㅂ'), KeyModifiers::NONE),
                    focus,
                    &keymap,
                    text_input,
                    false,
                    DatabaseViewMode::Table,
                ),
                Some(Action::Input('ㅂ')),
                "Korean typing must NOT be normalized in {focus:?}"
            );
        }
    }
}
