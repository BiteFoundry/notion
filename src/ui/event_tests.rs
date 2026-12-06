use super::*;
use ratatui::layout::Rect;

fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

#[test]
fn comma_opens_settings_in_browse_scopes_and_types_in_comments() {
    for (focus, database) in [
        (Focus::Sidebar, false),
        (Focus::Canvas, false),
        (Focus::Canvas, true),
    ] {
        for modifiers in [KeyModifiers::NONE, KeyModifiers::CONTROL] {
            assert_eq!(
                key_to_action(
                    press(KeyCode::Char(','), modifiers),
                    focus,
                    &KeyMap,
                    false,
                    database,
                    DatabaseViewMode::Table
                ),
                Some(Action::OpenOverlay(OverlayKind::Settings)),
            );
        }
    }
    assert_eq!(
        key_to_action(
            press(KeyCode::Char(','), KeyModifiers::NONE),
            Focus::Comments,
            &KeyMap,
            true,
            false,
            DatabaseViewMode::Table
        ),
        Some(Action::Input(',')),
    );
}

#[test]
fn test_overlay_focus_preserves_single_char_inputs_without_global_hijack() {
    let keymap = KeyMap;

    // Non-text overlays (`text_input == false`) must receive all single-char overlay shortcuts
    // as `Action::Input(ch)` instead of being hijacked by global shortcuts.
    for ch in [
        'v', '[', ']', 'o', 'y', '?', '+', '-', '0', 'p', 'd', 'j', 'k', 'g', 'G', 'h', 'l', '1',
        '9', 'z', 'n', 'u', '/', '.', 'w', 'C', 'a', 'e', 'D', 'A',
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

    // Allowed overlay globals: Ctrl+Q always, Ctrl+C on non-text overlays (it cancels a text
    // modal instead), and Ctrl+D / Ctrl+U when `!text_input`.
    for (code, in_text_modal) in [
        (KeyCode::Char('q'), Action::QuitConfirm),
        (KeyCode::Char('c'), Action::CloseOverlay),
    ] {
        assert_eq!(
            key_to_action(
                press(code, KeyModifiers::CONTROL),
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
                press(code, KeyModifiers::CONTROL),
                Focus::Overlay,
                &keymap,
                true,
                false,
                DatabaseViewMode::Table,
            ),
            Some(in_text_modal)
        );
    }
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
            KeyEvent::new_with_kind(KeyCode::Char('j'), KeyModifiers::NONE, KeyEventKind::Repeat),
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

#[test]
fn ctrl_c_and_alt_mouse_click_resolve_cleanly() {
    let keymap = KeyMap;
    for (focus, text_input) in [
        (Focus::Sidebar, false),
        (Focus::Canvas, false),
        (Focus::Canvas, true),
        (Focus::Comments, true),
        (Focus::Overlay, false),
    ] {
        assert_eq!(
            key_to_action(
                press(KeyCode::Char('c'), KeyModifiers::CONTROL),
                focus,
                &keymap,
                text_input,
                false,
                DatabaseViewMode::Table,
            ),
            Some(Action::QuitConfirm),
            "Ctrl+C must resolve to QuitConfirm in {focus:?} (text_input={text_input})"
        );
    }
    // A text-input modal is cancelled instead of quitting the app.
    assert_eq!(
        key_to_action(
            press(KeyCode::Char('c'), KeyModifiers::CONTROL),
            Focus::Overlay,
            &keymap,
            true,
            false,
            DatabaseViewMode::Table,
        ),
        Some(Action::CloseOverlay)
    );

    let mut hitmap = HitMap::new();
    hitmap.add(Rect::new(0, 0, 20, 1), HitTarget::SidebarRow(1));
    let plain = mouse_to_action(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 2,
            row: 0,
            modifiers: KeyModifiers::NONE,
        },
        &hitmap,
    );
    assert_eq!(
        plain,
        Some(Action::MouseClick {
            target: HitTarget::SidebarRow(1),
            col: 2,
            row: 0,
        })
    );
    let with_alt = mouse_to_action(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 2,
            row: 0,
            modifiers: KeyModifiers::ALT,
        },
        &hitmap,
    );
    assert_eq!(
        with_alt,
        Some(Action::AltMouseClick {
            target: HitTarget::SidebarRow(1),
            col: 2,
            row: 0,
        })
    );
}
